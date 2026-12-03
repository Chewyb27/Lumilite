//! The approval system: every tool call passes here before it runs, whichever engine asked.
//!
//! Order of checks for one call:
//!   1. hard refusal  -- things the companion may never do (git beyond the user's level, paths outside the workspace)
//!   2. danger        -- destructive patterns (force push, hard reset, rm -rf, history rewrites ...) ALWAYS ask,
//!                       every time, with no "always allow" offered, whatever the policy says
//!   3. policy        -- the user's per-tool setting: allow | ask | deny (DEFAULT_POLICY when unset)
//!   4. always-allow  -- an "ask" the user previously answered "always" for, scoped to the exact key
//!
//! An "ask" blocks the calling thread until the user answers in the UI (or ASK_TIMEOUT passes, which denies).

use crate::{events, settings, sys};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

pub const ASK_TIMEOUT: Duration = Duration::from_secs(600);

pub fn default_policy(tool: &str) -> &'static str {
    match tool {
        "read_file" | "read_upload" | "list_dir" | "glob" | "search" | "recall" | "git_status" | "git_diff" | "git_log" | "remember"
        | "git_commit" | "git_branch" | "web_search" | "read_page" => "allow",
        t if crate::mcp::is_mcp(t) => crate::mcp::default_policy(t),
        _ => "ask",
    }
}

const DANGER_PATTERNS: &[&str] = &[
    r"\bgit\s+push\b.*(--force\b|-f\b|--force-with-lease\b|--mirror\b|--delete\b|\s:\S)",
    r"\bgit\s+reset\b.*--hard\b",
    r"\bgit\s+clean\b",
    r"\bgit\s+rebase\b",
    r"\bgit\s+filter-(branch|repo)\b",
    r"\bgit\s+branch\b.*\s-D\b",
    r"\bgit\s+checkout\b\s+(--\s|\.\s*$|-f\b)",
    r"\bgit\s+restore\b",
    r"\bgit\s+stash\s+(drop|clear)\b",
    r"\bgit\s+reflog\s+(delete|expire)\b",
    r"\bgit\s+update-ref\b.*-d\b",
    r"\bgit\s+commit\b.*--amend\b",
    r"\bgit\s+gc\b.*--prune",
    r"\brm\s+(-\w*r\w*|-\w*f\w*)",
    r"\brmdir\b",
    r"\bdel\b\s",
    r"\berase\b\s",
    r"\brd\b\s",
    r"remove-item\b",
    r"\bformat\b\s+[a-z]:",
    r"\bdiskpart\b",
    r"\bmkfs\b",
    r"\bdd\s+if=",
    r"\bshutdown\b",
    r"\brestart-computer\b",
    r"\breg(\.exe)?\s+(add|delete)\b",
    r"\bset-itemproperty\b.*hk",
    r"\bsetx\b",
    r"\bnetsh\b",
    r"\bicacls\b",
    r"\btakeown\b",
    r"\bchmod\s+-R\b",
    r"\bchown\s+-R\b",
    r"(curl|wget|iwr|invoke-webrequest|irm|invoke-restmethod)\b.*\|\s*(sh|bash|iex|invoke-expression|python|pwsh|powershell)",
    r"\b(iex|invoke-expression)\b",
    r"-enc(odedcommand)?\b",
    r"\bsudo\b",
    r"\brunas\b",
    r"\bnpm\s+publish\b",
    r"\btwine\s+upload\b",
    r"\bdocker\s+(system\s+prune|rm|rmi)\b",
    r">\s*/dev/sd",
    r"\bmv\b.*\s/\s*$",
];

static DANGER: LazyLock<Vec<Regex>> =
    LazyLock::new(|| DANGER_PATTERNS.iter().map(|p| RegexBuilder::new(p).case_insensitive(true).build().unwrap()).collect());

static GIT_CMD: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"\bgit(?:\.exe)?((?:\s+-[cC]\s+\S+|\s+--?[\w-]+(?:=\S+)?)*)\s+([a-z][\w-]*)(\s+--?[\w-]+)?")
        .case_insensitive(true)
        .build()
        .unwrap()
});

pub fn git_level_of(sub: &str) -> &'static str {
    match sub {
        "status" | "diff" | "log" | "show" | "blame" | "rev-parse" | "ls-files" | "fetch" | "remote" | "clone" => "none",
        "add" | "commit" | "rm" | "mv" | "stash" | "restore" | "init" | "revert" | "clean" => "commit",
        "tag" | "branch" | "checkout" | "switch" | "merge" | "cherry-pick" | "rebase" | "reset" | "pull" => "branch",
        "push" => "full",
        _ => "full",
    }
}

pub fn level_rank(level: &str) -> u8 {
    match level {
        "none" => 0,
        "commit" => 1,
        "branch" => 2,
        "full" => 3,
        _ => 0,
    }
}

pub fn is_dangerous(command: &str) -> bool {
    DANGER.iter().any(|r| r.is_match(command))
}

/// For every `git <sub>` in a shell command, the level it needs (unknown subcommands need "full").
pub fn git_needs(command: &str) -> Vec<&'static str> {
    GIT_CMD
        .captures_iter(command)
        .map(|c| {
            let sub = c[2].to_lowercase();
            let flag = c.get(3).map(|m| m.as_str().trim().to_lowercase()).unwrap_or_default();
            if sub == "branch" && ["--list", "-l", "-a", "-r", "--show-current", "-v", "-vv"].contains(&flag.as_str()) {
                "none"
            } else if sub == "config" && ["--get", "--list", "-l"].contains(&flag.as_str()) {
                "none"
            } else {
                git_level_of(&sub)
            }
        })
        .collect()
}

pub fn git_allowed(command: &str, level: &str) -> Result<(), String> {
    let have = level_rank(level);
    for need in git_needs(command) {
        if level_rank(need) > have {
            return Err(format!("git level is '{level}', and this needs '{need}'"));
        }
    }
    Ok(())
}

/// The call was refused (by rule, policy or the user). The message is what the companion is told.
#[derive(Debug)]
pub struct Refused(pub String);

struct Pending {
    req: Value,
    answer: mpsc::Sender<String>,
    dangerous: bool,
}

type Listener = Arc<dyn Fn(Value) + Send + Sync>;

pub struct Manager {
    pending: Mutex<HashMap<String, Pending>>,
    on_request: Mutex<Option<Listener>>,
}

pub static MANAGER: LazyLock<Manager> = LazyLock::new(|| Manager { pending: Mutex::new(HashMap::new()), on_request: Mutex::new(None) });

pub struct Gate<'a> {
    pub tool: &'a str,
    pub summary: String,
    pub detail: String,
    pub key: String,
    pub dangerous: bool,
    pub refuse: String,
}

impl Manager {
    pub fn set_listener(&self, f: Option<Listener>) {
        *self.on_request.lock().unwrap() = f;
    }

    /// Ok(()) when allowed, Err(Refused) otherwise. Blocks while asking.
    pub fn check(&self, g: &Gate) -> Result<(), Refused> {
        if !g.refuse.is_empty() {
            return Err(Refused(g.refuse.clone()));
        }
        let st = settings::load();
        let policy = st["approvals"][g.tool].as_str().unwrap_or_else(|| default_policy(g.tool)).to_string();
        let scoped = if g.key.is_empty() { g.tool.to_string() } else { format!("{}:{}", g.tool, g.key) };
        if g.dangerous {
            return self.ask(g, &scoped, true);
        }
        if policy == "deny" {
            return Err(Refused(format!("{} is switched off in the approval settings.", g.tool)));
        }
        let always = st["always_allow"].as_array().is_some_and(|a| a.iter().any(|k| k.as_str() == Some(scoped.as_str())));
        if policy == "allow" || always {
            return Ok(());
        }
        self.ask(g, &scoped, false)
    }

    fn ask(&self, g: &Gate, scoped: &str, dangerous: bool) -> Result<(), Refused> {
        let rid = sys::hex_id(12);
        let req = json!({"id": rid, "tool": g.tool, "summary": g.summary.chars().take(300).collect::<String>(),
                         "detail": g.detail.chars().take(4000).collect::<String>(), "dangerous": dangerous,
                         "can_always": !dangerous, "at": sys::now()});
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().insert(rid.clone(), Pending { req: req.clone(), answer: tx, dangerous });
        events::emit("step", json!({"proc": "approvals"}));
        let listener = self.on_request.lock().unwrap().clone();
        if let Some(f) = listener {
            f(req);
        }
        let answer = rx.recv_timeout(ASK_TIMEOUT);
        self.pending.lock().unwrap().remove(&rid);
        match answer.as_deref() {
            Ok("always") if !dangerous => {
                let st = settings::load();
                let mut allow: Vec<Value> = st["always_allow"].as_array().cloned().unwrap_or_default();
                if !allow.iter().any(|k| k.as_str() == Some(scoped)) {
                    allow.push(json!(scoped));
                }
                let _ = settings::update(&json!({"always_allow": allow}));
                Ok(())
            }
            Ok("once") | Ok("always") => Ok(()),
            Ok(_) => Err(Refused("Your user said no to this.".into())),
            Err(_) => Err(Refused("Nobody answered the approval, so it was skipped.".into())),
        }
    }

    /// From the UI. Dangerous actions are never remembered: "always" becomes "once".
    pub fn answer(&self, rid: &str, choice: &str) -> Result<bool, String> {
        if !matches!(choice, "once" | "always" | "deny") {
            return Err("choice must be once, always or deny".into());
        }
        let p = self.pending.lock().unwrap();
        let Some(entry) = p.get(rid) else { return Ok(false) };
        let choice = if choice == "always" && entry.dangerous { "once" } else { choice };
        let _ = entry.answer.send(choice.to_string());
        Ok(true)
    }

    pub fn pending(&self) -> Vec<Value> {
        self.pending.lock().unwrap().values().map(|p| p.req.clone()).collect()
    }

    pub fn cancel_all(&self) {
        for p in self.pending.lock().unwrap().values() {
            let _ = p.answer.send("deny".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn danger() {
        assert!(is_dangerous("git push --force origin main"));
        assert!(is_dangerous("rm -rf build"));
        assert!(is_dangerous("Remove-Item -Recurse x"));
        assert!(is_dangerous("git reset --hard HEAD~1"));
        assert!(!is_dangerous("git status"));
        assert!(!is_dangerous("cargo test"));
    }

    #[test]
    fn git_levels_apply_to_shell_commands() {
        assert!(git_allowed("git status && git log", "none").is_ok());
        assert!(git_allowed("git commit -m x", "none").is_err());
        assert!(git_allowed("git commit -m x", "commit").is_ok());
        assert!(git_allowed("git -C repo push", "branch").is_err());
        assert!(git_allowed("git branch --list", "none").is_ok());
        assert!(git_allowed("git branch new", "commit").is_err());
        assert!(git_allowed("git frobnicate", "branch").is_err());
    }
}
