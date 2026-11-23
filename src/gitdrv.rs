//! Git, with the user's chosen freedom level.
//!
//!   none    look only: status, diff, log
//!   commit  + stage and commit
//!   branch  + create / switch branches, merge
//!   full    + push
//!
//! The level decides what the companion may do at all; the approval policy (approvals.rs) still applies on top, and
//! anything destructive is never offered as a tool and is always asked if it comes through run_command. Git runs as a
//! plain subprocess of the system's git, in the workspace.

use crate::approvals::level_rank;
use crate::sys;
use std::time::Duration;

pub fn available() -> bool {
    sys::which("git").is_some()
}

pub fn run(workspace: &str, args: &[&str], timeout_s: u64) -> Result<String, String> {
    if !available() {
        return Err("git isn't installed (or isn't on PATH).".into());
    }
    let mut c = sys::command("git");
    c.arg("-c").arg("core.quotepath=off").args(args).current_dir(workspace);
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true");
    let o = sys::run_capture(c, Duration::from_secs(timeout_s)).map_err(|e| format!("git couldn't start: {e}"))?;
    if o.timed_out {
        return Err(format!("git {} took longer than {timeout_s}s and was stopped.", args.first().unwrap_or(&"")));
    }
    let mut out = o.stdout.clone();
    if !o.stderr.trim().is_empty() {
        out.push('\n');
        out.push_str(&o.stderr);
    }
    let out = out.trim().to_string();
    if o.code != Some(0) {
        return Err(if out.is_empty() { format!("git {} failed ({:?})", args.first().unwrap_or(&""), o.code) } else { out });
    }
    Ok(out)
}

pub fn need(level: &str, required: &str) -> Result<(), String> {
    if level_rank(level) < level_rank(required) {
        return Err(format!("That needs git level '{required}'; it's set to '{level}'. Your user can raise it in Settings -> Git, or do it themselves."));
    }
    Ok(())
}

/// A branch or remote name the companion may pass to git.
pub fn safe_ref(name: &str) -> Result<&str, String> {
    let ok = !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('-')
        && !name.contains("..")
        && !name.ends_with(".lock")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c));
    if ok { Ok(name) } else { Err(format!("'{name}' isn't a branch name I'll use.")) }
}

pub fn is_repo(ws: &str) -> bool {
    !ws.is_empty() && std::path::Path::new(ws).is_dir() && run(ws, &["rev-parse", "--is-inside-work-tree"], 20).map(|o| o == "true").unwrap_or(false)
}

pub fn current_branch(ws: &str) -> String {
    run(ws, &["branch", "--show-current"], 20).map(|b| b.trim().chars().take(80).collect()).unwrap_or_default()
}

pub fn status(ws: &str) -> Result<String, String> {
    let o = run(ws, &["status", "--short", "--branch"], 60)?;
    Ok(if o.is_empty() { "(clean)".into() } else { o })
}

pub fn diff(ws: &str, staged: bool, path: &str) -> Result<String, String> {
    let mut args = vec!["diff", "--stat", "--patch"];
    if staged {
        args.push("--cached");
    }
    if !path.is_empty() {
        args.push("--");
        args.push(path);
    }
    let o: String = run(ws, &args, 60)?.chars().take(20000).collect();
    Ok(if o.is_empty() { "(no changes)".into() } else { o })
}

pub fn log(ws: &str, n: i64) -> Result<String, String> {
    run(ws, &["log", &format!("-{}", n.clamp(1, 100)), "--oneline", "--decorate"], 60)
}

pub fn commit(ws: &str, level: &str, message: &str, files: &[String]) -> Result<String, String> {
    need(level, "commit")?;
    let message = message.trim();
    if message.is_empty() {
        return Err("A commit needs a message.".into());
    }
    if files.is_empty() {
        run(ws, &["add", "-A"], 60)?;
    } else {
        let mut a = vec!["add", "--"];
        a.extend(files.iter().map(String::as_str));
        run(ws, &a, 60)?;
    }
    run(ws, &["commit", "-m", message], 60)
}

pub fn branch(ws: &str, level: &str, action: &str, name: &str) -> Result<String, String> {
    if action == "list" {
        return run(ws, &["branch", "--list", "-vv"], 60);
    }
    need(level, "branch")?;
    match action {
        "create" => run(ws, &["switch", "-c", safe_ref(name)?], 60),
        "switch" => run(ws, &["switch", safe_ref(name)?], 60),
        _ => Err("branch action must be list, create or switch".into()),
    }
}

pub fn merge(ws: &str, level: &str, name: &str) -> Result<String, String> {
    need(level, "branch")?;
    match run(ws, &["merge", "--no-edit", safe_ref(name)?], 60) {
        Err(e) if e.contains("CONFLICT") => {
            let _ = run(ws, &["merge", "--abort"], 60);
            Err(format!("Merging {name} conflicts, so I backed the merge out. Conflicts:\n{e}"))
        }
        other => other,
    }
}

pub fn push(ws: &str, level: &str, remote: &str, name: &str) -> Result<String, String> {
    need(level, "full")?;
    let remote = safe_ref(remote)?.to_string();
    let target = if name.is_empty() { run(ws, &["branch", "--show-current"], 20)? } else { safe_ref(name)?.to_string() };
    if target.is_empty() {
        return Err("Not on a branch, so there's nothing to push.".into());
    }
    run(ws, &["push", "--set-upstream", &remote, &target], 120)
}

#[cfg(test)]
mod tests {
    #[test]
    fn refs() {
        assert!(super::safe_ref("feature/x-1").is_ok());
        assert!(super::safe_ref("-rf").is_err());
        assert!(super::safe_ref("a..b").is_err());
        assert!(super::safe_ref("x.lock").is_err());
        assert!(super::safe_ref("a b").is_err());
    }
}
