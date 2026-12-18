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
//!
//! Each ask is also reviewed by the companion's model (`review`): it writes, in plain words, what the action would
//! actually do (`approval_explain`, on by default; the card shows at once and the words follow). In auto mode
//! (`approval_mode: "auto"`) that review comes first and decides: an action that is routine, within what the user
//! asked for, inside the workspace and easy to undo goes ahead without a card (the chat notes it); anything else, or a
//! review that fails, asks as usual. Destructive commands (step 2) are never auto-approved.

use crate::{events, settings, sys};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

pub const ASK_TIMEOUT: Duration = Duration::from_secs(600);

pub fn default_policy(tool: &str) -> &'static str {
    match tool {
        "read_file" | "read_upload" | "list_dir" | "glob" | "search" | "recall" | "git_status" | "git_diff" | "git_log" | "remember"
        | "todo" | "project_notes" | "git_commit" | "git_branch" | "web_search" | "read_page" | "job" => "allow",
        t if crate::mcp::is_mcp(t) => crate::mcp::default_policy(t),
        _ => "ask",
    }
}

/// What a delegated task may do with a tool, by its level: read (look, never change), edit (change files; commands
/// and git still ask) or all (everything without asking; destructive actions still always ask). None keeps the
/// Why a call that only looks at something this agent started itself needs no question, or None. A screenshot of a
/// file in the workspace or of a localhost page served by a program one of its background jobs started; a Unity play,
/// check or test in the background Unity it started (not the user's own editor).
pub fn own_view(g: &Gate) -> Option<&'static str> {
    match g.tool {
        "screenshot" if crate::jobs::owns_screenshot_target(&g.key) => Some(if g.key.to_lowercase().starts_with("http") {
            "a page served by a program Lumilite started"
        } else {
            "a file in the workspace"
        }),
        "unity" if crate::unity::ours_running() && ["unity play", "unity check", "unity test"].iter().any(|p| g.key.starts_with(p)) => {
            Some("the game in the Unity Lumilite started")
        }
        _ => None,
    }
}

/// usual policy.
pub fn delegated_policy(level: &str, tool: &str) -> Option<&'static str> {
    const CHANGES: &[&str] = &["write_file", "edit_file", "delete_file", "run_command", "git_commit", "git_branch", "git_merge", "git_push", "screenshot"];
    match level {
        "read" if CHANGES.contains(&tool) => Some("deny"),
        "edit" if matches!(tool, "write_file" | "edit_file") => Some("allow"),
        "edit" if CHANGES.contains(&tool) => Some("ask"),
        "all" if CHANGES.contains(&tool) => Some("allow"),
        _ => None,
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
    /// The turn that asked (turns.rs), "" for none.
    turn: String,
}

pub struct Manager {
    pending: Mutex<HashMap<String, Pending>>,
}

pub static MANAGER: LazyLock<Manager> = LazyLock::new(|| Manager { pending: Mutex::new(HashMap::new()) });

pub struct Gate<'a> {
    pub tool: &'a str,
    pub summary: String,
    pub detail: String,
    pub key: String,
    pub dangerous: bool,
    pub refuse: String,
}

impl Manager {
    /// Ok(()) when allowed, Err(Refused) otherwise. Blocks while asking.
    pub fn check(&self, g: &Gate) -> Result<(), Refused> {
        if !g.refuse.is_empty() {
            return Err(Refused(g.refuse.clone()));
        }
        let st = settings::load();
        let policy = st["approvals"][g.tool]
            .as_str()
            .unwrap_or_else(|| if crate::mcp::is_mcp(g.tool) { crate::mcp::default_policy_for(g.tool, &g.key) } else { default_policy(g.tool) })
            .to_string();
        // a task Lumi handed over (lumi_link/delegate.rs) carries its own level, set on the Lumi page
        let policy = crate::turns::current()
            .and_then(|t| t.delegated.lock().unwrap().clone())
            .and_then(|level| delegated_policy(&level, g.tool).map(str::to_string))
            .unwrap_or(policy);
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
        // looking at what this agent is itself working on (a page its own server serves, a file in the workspace, the
        // game in the Unity it started) needs no question; "deny" above still wins
        if let Some(why) = own_view(g) {
            sys::log(&format!("approvals: allowed {} ({}): {why}", g.tool, g.summary.chars().take(120).collect::<String>()));
            if let Some(t) = crate::turns::current() {
                t.emit(json!({"type": "auto_approved", "tool": g.tool, "summary": g.summary.chars().take(300).collect::<String>(), "explain": why, "why": why}));
            }
            return Ok(());
        }
        self.ask(g, &scoped, false)
    }

    fn ask(&self, g: &Gate, scoped: &str, dangerous: bool) -> Result<(), Refused> {
        let rid = sys::hex_id(12);
        // the turn asking (it may not be the one the window shows): the question goes into that turn's log
        let turn = crate::turns::current();
        let (tid, character, conversation) = turn.as_ref().map(|t| (t.id.clone(), t.character.clone(), t.conversation.clone())).unwrap_or_default();
        let mut req = json!({"id": rid, "tool": g.tool, "summary": g.summary.chars().take(300).collect::<String>(),
                         "detail": g.detail.chars().take(4000).collect::<String>(), "dangerous": dangerous,
                         "can_always": !dangerous, "at": sys::now(), "turn": tid, "character": character, "conversation": conversation});
        let (tx, rx) = mpsc::channel();
        let st = settings::load();
        let auto = turn.is_some() && st["approval_mode"] == "auto";
        let explain = settings::b(&st, &["approval_explain"], true);
        // auto mode: the review decides first (never for destructive actions, which always ask)
        let mut reviewed = false;
        if let (true, false, Some(t)) = (auto, dangerous, &turn) {
            if let Some(r) = review(g, &st, &t.conversation) {
                if r.allow {
                    sys::log(&format!("approvals: auto-approved {} ({}): {}", g.tool, g.summary.chars().take(120).collect::<String>(), r.why));
                    t.emit(json!({"type": "auto_approved", "tool": g.tool, "summary": req["summary"], "explain": r.explain, "why": r.why}));
                    return Ok(());
                }
                req["explain"] = json!(r.explain);
                req["risk"] = json!(r.risk);
                req["auto_why"] = json!(r.why);
                reviewed = true;
            }
        }
        // A task Lumi handed over (lumi_link/delegate.rs): she decides low-risk ones herself and passes the rest to the
        // user, so the question goes to her already rated, with what it would do in plain words
        let delegated = turn.as_ref().is_some_and(|t| t.delegated.lock().unwrap().is_some());
        if let (true, false, Some(t)) = (delegated, reviewed, &turn) {
            if let Some(r) = review(g, &st, &t.conversation) {
                req["explain"] = json!(r.explain);
                req["risk"] = json!(r.risk);
                req["auto_why"] = json!(r.why);
            }
            reviewed = true; // no second review after the card shows
        }
        if delegated && (dangerous || req["risk"].as_str().is_none()) {
            // destructive is always high; one the review couldn't rate isn't low
            req["risk"] = json!(if dangerous { "high" } else { "medium" });
        }
        // otherwise the card shows now, and the plain-words explanation follows when the model has written it
        let later = !reviewed && explain && turn.is_some();
        if later {
            req["explaining"] = json!(true);
        }
        self.pending.lock().unwrap().insert(rid.clone(), Pending { req: req.clone(), answer: tx, dangerous, turn: tid });
        events::emit("step", json!({"proc": "approvals"}));
        if let Some(t) = &turn {
            let mut ev = req.clone();
            ev["type"] = json!("approval");
            t.emit(ev);
        }
        if later {
            let (g2, st2, rid2) = (OwnedGate::from(g), st.clone(), rid.clone());
            let conv = turn.as_ref().map(|t| t.conversation.clone()).unwrap_or_default();
            crate::turns::spawn(move || {
                let r = review(&g2.as_gate(), &st2, &conv);
                let mut p = MANAGER.pending.lock().unwrap();
                let Some(entry) = p.get_mut(&rid2) else { return }; // answered already
                entry.req.as_object_mut().map(|o| o.remove("explaining"));
                let mut ev = json!({"type": "approval_info", "id": rid2});
                if let Some(r) = r {
                    entry.req["explain"] = json!(r.explain);
                    entry.req["risk"] = json!(r.risk);
                    ev["explain"] = json!(r.explain);
                    ev["risk"] = json!(r.risk);
                }
                drop(p);
                if let Some(t) = crate::turns::current() {
                    t.emit(ev);
                }
            });
        }
        let asked = std::time::Instant::now();
        let answer = rx.recv_timeout(ASK_TIMEOUT);
        self.pending.lock().unwrap().remove(&rid);
        // time spent waiting on you isn't time the step took: the step's clock starts again from here
        let waited = asked.elapsed().as_millis() as u64;
        WAITED_MS.with(|w| w.set(w.get() + waited));
        if let Some(t) = &turn {
            t.emit(json!({"type": "approval_answered", "id": rid, "waited_ms": waited, "allowed": matches!(answer.as_deref(), Ok("once") | Ok("always"))}));
        }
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

    /// How many questions this turn has open.
    pub fn waiting(&self, turn: &str) -> usize {
        self.pending.lock().unwrap().values().filter(|p| p.turn == turn).count()
    }

    /// Deny what this turn is asking (it was stopped).
    pub fn cancel_turn(&self, turn: &str) {
        for p in self.pending.lock().unwrap().values().filter(|p| p.turn == turn) {
            let _ = p.answer.send("deny".into());
        }
    }
}

// ---------------------------------------------------------------- the review: what it does, and may it just go ahead
pub struct Review {
    pub explain: String,
    pub risk: String,
    pub allow: bool,
    pub why: String,
}

/// A Gate that can go to another thread.
struct OwnedGate {
    tool: String,
    summary: String,
    detail: String,
}
impl OwnedGate {
    fn from(g: &Gate) -> Self {
        OwnedGate { tool: g.tool.into(), summary: g.summary.clone(), detail: g.detail.clone() }
    }
    fn as_gate(&self) -> Gate<'_> {
        Gate { tool: &self.tool, summary: self.summary.clone(), detail: self.detail.clone(), key: String::new(), dangerous: false, refuse: String::new() }
    }
}

const REVIEW_RULES: &str = "\
Approve (verdict \"allow\") only when ALL of these hold:
- it is plainly part of what the user asked for in their latest message (or a normal step towards it);
- it stays inside the workspace folder;
- it is routine coding work: reading, editing or creating project files, running the project's own build, tests, \
linters or formatters, installing the dependencies the project already declares, local git commits;
- it is easy to undo.
Ask the user (verdict \"ask\") for anything else, including: deleting files or data; anything outside the workspace; \
pushing, publishing, deploying, sending messages or uploading anything off this PC; downloading and running scripts \
or installers; changing system settings, the registry, services, environment variables or permissions; anything \
touching passwords, keys or tokens; commands whose effect you can't tell from the text; anything the user's message \
does not cover. When unsure, ask.";

fn review_prompt(g: &Gate, workspace: &str, request: &str) -> String {
    format!(
        "You are the safety reviewer for an AI coding assistant on the user's Windows PC. It wants to use a tool. \
Explain to the user, in plain words a non-programmer can follow, what this would actually do, and decide whether it \
can go ahead without asking.\n\n{REVIEW_RULES}\n\n\
Workspace folder: {workspace}\n\
The user's latest message:\n<<<\n{request}\n>>>\n\
Tool: {tool}\nWhat it wants: {summary}\nDetails (command, or diff of the file change):\n<<<\n{detail}\n>>>\n\n\
Answer with only this JSON, no other text:\n\
{{\"explain\": \"1-3 short sentences: what this does, what it changes, and whether it can be undone\", \
\"risk\": \"low|medium|high\", \"verdict\": \"allow|ask\", \"why\": \"one short sentence on the verdict\"}}",
        tool = g.tool,
        summary = g.summary.chars().take(300).collect::<String>(),
        detail = g.detail.chars().take(3000).collect::<String>(),
        request = request.chars().take(1500).collect::<String>(),
    )
}

/// The model's answer, read leniently (thinking first, code fences, extra words around the JSON). None if unusable.
fn parse_review(text: &str) -> Option<Review> {
    let text = match text.rfind("</think>") {
        Some(i) => &text[i + 8..],
        None => text,
    };
    let (a, b) = (text.find('{')?, text.rfind('}')?);
    let v: Value = serde_json::from_str(text.get(a..=b)?).ok()?;
    let explain = v["explain"].as_str()?.trim().to_string();
    if explain.is_empty() {
        return None;
    }
    let risk = match v["risk"].as_str().unwrap_or("") {
        r @ ("low" | "medium" | "high") => r.to_string(),
        _ => "medium".into(),
    };
    // high risk always asks, whatever the verdict says
    let allow = v["verdict"].as_str() == Some("allow") && risk != "high";
    Some(Review { explain: explain.chars().take(600).collect(), risk, allow, why: v["why"].as_str().unwrap_or("").chars().take(300).collect() })
}

/// Ask the companion's model about one action (on the turn's thread, so it reads the turn's character).
pub fn review(g: &Gate, st: &Value, conversation: &str) -> Option<Review> {
    let request = crate::conversations::messages(conversation)
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .and_then(|m| m["content"].as_str().map(String::from))
        .unwrap_or_default();
    let ws = crate::turns::current().map(|t| t.workspace.clone()).unwrap_or_else(|| settings::s(st, &["workspace"]).to_string());
    let mut st = st.clone();
    st["provider"]["reasoning"] = json!("off"); // a short, quick answer
    let client = crate::llm::from_settings(&st);
    match client.complete(&review_prompt(g, &ws, &request), 600, 0.0) {
        Ok(t) => {
            let r = parse_review(&t);
            if r.is_none() {
                sys::log(&format!("approvals: the review answer couldn't be read: {}", t.chars().take(200).collect::<String>()));
            }
            r
        }
        Err(e) => {
            sys::log(&format!("approvals: the review failed: {}", e.message));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_review() {
        let r = parse_review("<think>hmm</think>```json\n{\"explain\": \"Runs the tests.\", \"risk\": \"low\", \"verdict\": \"allow\", \"why\": \"asked for\"}\n```").unwrap();
        assert!(r.allow && r.explain == "Runs the tests." && r.risk == "low");
        // high risk never goes ahead on its own; an odd risk word counts as medium
        assert!(!parse_review(r#"{"explain": "x", "risk": "high", "verdict": "allow"}"#).unwrap().allow);
        assert_eq!(parse_review(r#"{"explain": "x", "risk": "?", "verdict": "ask"}"#).unwrap().risk, "medium");
        assert!(parse_review("no json here").is_none());
        assert!(parse_review(r#"{"explain": "", "verdict": "allow"}"#).is_none());
    }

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

thread_local! {
    static WAITED_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Milliseconds this thread has spent waiting for approvals since the last call (and starts counting again), so a
/// step's measured time can leave out the time it sat waiting on you.
pub fn take_waited_ms() -> u64 {
    WAITED_MS.with(|w| w.replace(0))
}

pub fn peek_waited_ms() -> u64 {
    WAITED_MS.with(|w| w.get())
}
