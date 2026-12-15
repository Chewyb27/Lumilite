//! The Git window: your own git, for your repositories (Lumi's Git window, ported). Changes (stage, discard, diff,
//! commit), history (a commit's files and patch, revert, cherry-pick, reset, branch or tag from it), branches, stashes,
//! tags, remotes and sync, and the repositories themselves (the workspace and recent ones, clone, new).
//!
//! This is the user acting, not the companion: the companion's git freedom level (gitdrv.rs) doesn't apply here, and
//! destructive actions are confirmed in the window instead. Everything shells out to the system's git. Every ref,
//! stash index, remote name and path from the window is checked before it reaches argv (no leading '-', so nothing
//! can pass as an option), and a repository must be one this app knows (the workspace, a recent one, or one added
//! in the window).
//!
//! POST /api/gitui {"action", "repo", ...}: the result, or {"error", "kind", "recovery": [{action, label}]} so the
//! window can offer the way out (stash and retry, merge or rebase, continue or abort, push and set upstream...).

use crate::settings::{self, s};
use crate::sys;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const TIMEOUT_S: u64 = 25;
const NET_TIMEOUT_S: u64 = 180;
const DIFF_MAX: usize = 200_000;
const CONFLICT_CODES: &[&str] = &["DD", "AU", "UD", "UA", "DU", "AA", "UU"];
const LOG_FMT: &str = "%H%x1f%h%x1f%an%x1f%ae%x1f%aI%x1f%ar%x1f%D%x1f%P%x1f%s";

pub struct GitErr {
    pub message: String,
    pub kind: Option<&'static str>,
    pub recovery: Vec<Value>,
}

type R<T> = Result<T, GitErr>;

fn ge(m: impl Into<String>) -> GitErr {
    GitErr { message: m.into(), kind: None, recovery: vec![] }
}

fn recovery(kind: &str) -> Vec<Value> {
    let r = |a: &str, l: &str| json!({"action": a, "label": l});
    match kind {
        "diverged" => vec![r("merge", "Merge"), r("rebase", "Rebase onto remote")],
        "uncommitted_changes" => vec![r("stash", "Stash changes, then retry")],
        "checkout_blocked" => vec![r("stash", "Stash changes, then switch")],
        "push_rejected" => vec![r("fetch", "Fetch"), r("merge", "Merge remote, then push again"), r("rebase", "Rebase onto remote, then push again"), r("force_push", "Force push (overwrites remote)")],
        "no_upstream" => vec![r("push_set_upstream", "Push and set upstream")],
        "conflict" | "op_in_progress" => vec![r("continue", "I resolved it -- continue"), r("abort", "Abort")],
        "no_identity" => vec![r("open_identity", "Set your name and email")],
        _ => vec![],
    }
}

/// Map git's stderr onto a kind of failure the window knows a way out of.
fn classify(stderr: &str) -> Option<&'static str> {
    let s = stderr.to_lowercase();
    let k = if s.contains("not possible to fast-forward") || s.contains("diverging branches") {
        "diverged"
    } else if (s.contains("conflict") && (s.contains("merge conflict") || s.contains("fix conflicts") || s.trim().starts_with("conflict")))
        || s.contains("you have unmerged paths")
        || s.contains("unmerged files")
    {
        "conflict"
    } else if s.contains("commit your changes or stash them") || s.contains("please commit your changes") {
        "uncommitted_changes"
    } else if s.contains("local changes to the following files would be overwritten") {
        "checkout_blocked"
    } else if s.contains("[rejected]") || s.contains("updates were rejected") || s.contains("fetch first") {
        "push_rejected"
    } else if s.contains("has no upstream branch") || s.contains("no tracking information") {
        "no_upstream"
    } else if s.contains("a merge is already in progress") || s.contains("rebase in progress") || (s.contains("it looks like") && s.contains("rebase")) {
        "op_in_progress"
    } else if s.contains("please tell me who you are") || s.contains("unable to auto-detect email") {
        "no_identity"
    } else {
        return None;
    };
    Some(k)
}

fn run_codes(repo: Option<&Path>, args: &[&str], timeout: u64, ok_codes: &[i32]) -> R<String> {
    let mut c = sys::command("git");
    c.arg("-c").arg("core.quotepath=off");
    if let Some(r) = repo {
        c.arg("-C").arg(r);
    }
    c.args(args);
    // no terminal here: never wait on a password prompt or an editor
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true").env("GIT_SEQUENCE_EDITOR", "true").env("GCM_INTERACTIVE", "never");
    let o = sys::run_capture(c, Duration::from_secs(timeout)).map_err(|e| ge(format!("git couldn't start ({e}). Is git installed?")))?;
    if o.timed_out {
        return Err(ge(format!("git {} took longer than {timeout}s and was stopped.", args.first().unwrap_or(&""))));
    }
    if !ok_codes.contains(&o.code.unwrap_or(-1)) {
        let msg = if o.stderr.trim().is_empty() { o.stdout.trim().to_string() } else { o.stderr.trim().to_string() };
        let msg = if msg.is_empty() { format!("git {} failed", args.first().unwrap_or(&"")) } else { msg };
        let kind = classify(&msg);
        return Err(GitErr { recovery: kind.map(recovery).unwrap_or_default(), kind, message: msg });
    }
    Ok(o.stdout)
}

fn run(repo: &Path, args: &[&str]) -> R<String> {
    run_codes(Some(repo), args, TIMEOUT_S, &[0])
}

fn run_net(repo: &Path, args: &[&str]) -> R<String> {
    run_codes(Some(repo), args, NET_TIMEOUT_S, &[0])
}

fn op_in_progress(repo: &Path) -> Option<&'static str> {
    let g = repo.join(".git");
    if g.join("MERGE_HEAD").exists() {
        Some("merge")
    } else if g.join("rebase-merge").exists() || g.join("rebase-apply").exists() {
        Some("rebase")
    } else if g.join("CHERRY_PICK_HEAD").exists() {
        Some("cherry-pick")
    } else if g.join("REVERT_HEAD").exists() {
        Some("revert")
    } else {
        None
    }
}

fn conflict(e: GitErr, repo: &Path) -> GitErr {
    match op_in_progress(repo) {
        Some(_) => GitErr { kind: Some("conflict"), recovery: recovery("conflict"), ..e },
        None => e,
    }
}

// ---------------------------------------------------------------- checks (everything below reaches argv)
fn no_option(v: &str, what: &str) -> R<String> {
    let v = v.trim();
    if v.is_empty() {
        return Err(ge(format!("{what} is empty.")));
    }
    if v.starts_with('-') || v.contains(['\0', '\n', '\r']) {
        return Err(ge(format!("Bad {}: {v:?}", what.to_lowercase())));
    }
    Ok(v.to_string())
}

fn new_ref(name: &str, what: &str) -> R<String> {
    let n = no_option(name, what)?;
    run_codes(None, &["check-ref-format", "--allow-onelevel", &n], TIMEOUT_S, &[0])
        .map_err(|_| ge(format!("{what} {n:?} isn't valid in git (no spaces, ~ ^ : ? * [ \\ or '..').")))?;
    Ok(n)
}

fn rev(repo: &Path, r: &str, what: &str) -> R<String> {
    let r = no_option(r, what)?;
    let out = run_codes(Some(repo), &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")], TIMEOUT_S, &[0, 1])?;
    let out = out.trim();
    if out.is_empty() {
        return Err(ge(format!("{what} {r:?} not found.")));
    }
    Ok(out.to_string())
}

fn stash_ref(repo: &Path, index: &Value) -> R<String> {
    let i = index.as_u64().or_else(|| index.as_str().and_then(|s| s.parse().ok())).ok_or_else(|| ge("Bad stash index."))?;
    let r = format!("stash@{{{i}}}");
    if run_codes(Some(repo), &["rev-parse", "--verify", "--quiet", &r], TIMEOUT_S, &[0, 1])?.trim().is_empty() {
        return Err(ge(format!("There is no stash #{i}.")));
    }
    Ok(r)
}

fn remote_name(repo: &Path, name: &str, must_exist: bool) -> R<String> {
    let n = no_option(name, "Remote name")?;
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return Err(ge(format!("Bad remote name: {n:?}")));
    }
    let existing: Vec<String> = run(repo, &["remote"])?.split_whitespace().map(String::from).collect();
    if must_exist && !existing.contains(&n) {
        return Err(ge(format!("No remote named {n:?}.")));
    }
    if !must_exist && existing.contains(&n) {
        return Err(ge(format!("A remote named {n:?} already exists.")));
    }
    Ok(n)
}

fn url_arg(u: &str) -> R<String> {
    let u = no_option(u, "URL")?;
    if u.contains(' ') {
        return Err(ge("Bad URL (contains spaces)."));
    }
    Ok(u)
}

/// A path inside the repo, as git wants it (relative, forward slashes).
fn path_arg(repo: &Path, p: &str) -> R<String> {
    let p = no_option(p, "File path")?;
    let full = repo.join(&p);
    let norm = full.components().fold(PathBuf::new(), |mut acc, c| {
        match c {
            std::path::Component::ParentDir => {
                acc.pop();
            }
            std::path::Component::CurDir => {}
            o => acc.push(o),
        }
        acc
    });
    if !norm.starts_with(repo) {
        return Err(ge("Bad file path."));
    }
    Ok(p.replace('\\', "/"))
}

fn paths_arg(repo: &Path, v: &Value) -> R<Vec<String>> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(|p| path_arg(repo, p)).collect()
}

fn cap(t: String) -> String {
    if t.len() <= DIFF_MAX {
        return t;
    }
    let mut end = DIFF_MAX;
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n... (diff cut at {} kB)", &t[..end], DIFF_MAX / 1000)
}

fn has_head(repo: &Path) -> bool {
    run_codes(Some(repo), &["rev-parse", "--verify", "--quiet", "HEAD"], TIMEOUT_S, &[0, 1]).map(|o| !o.trim().is_empty()).unwrap_or(false)
}

// ---------------------------------------------------------------- repositories
fn norm(p: &str) -> String {
    p.trim().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

/// The repositories the window may open: the workspace, the recent workspaces, and ones added in the window.
pub fn known_repos() -> Vec<String> {
    let st = settings::load();
    let mut out: Vec<String> = vec![];
    let ws = crate::conversations::effective();
    let mut add = |p: &str| {
        if !p.is_empty() && Path::new(p).join(".git").exists() && !out.iter().any(|x| norm(x) == norm(p)) {
            out.push(p.to_string());
        }
    };
    add(&ws);
    // a workspace that holds repositories rather than being one (the Pi's /mnt/extra/repos): the ones right inside it
    if !ws.is_empty() && !Path::new(&ws).join(".git").exists() {
        let mut inside: Vec<String> = std::fs::read_dir(&ws).into_iter().flatten().flatten()
            .filter(|e| e.path().join(".git").exists())
            .map(|e| e.path().to_string_lossy().to_string())
            .collect();
        inside.sort_by_key(|p| p.to_lowercase());
        for p in inside.iter().take(30) {
            add(p);
        }
    }
    for list in [&st["recent_workspaces"], &st["git_repos"]] {
        for p in list.as_array().into_iter().flatten().filter_map(Value::as_str) {
            add(p);
        }
    }
    out
}

fn repo_path(p: &str) -> R<PathBuf> {
    let p = if p.trim().is_empty() { crate::conversations::effective() } else { p.to_string() };
    if p.is_empty() {
        return Err(ge("Pick a repository (or a workspace folder that is one) first."));
    }
    if !known_repos().iter().any(|k| norm(k) == norm(&p)) {
        return Err(ge("That folder isn't one of your repositories here. Add it under Repositories first."));
    }
    Ok(PathBuf::from(p))
}

fn remember_repo(p: &str) {
    let st = settings::load();
    let mut list: Vec<String> = st["git_repos"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    if !list.iter().any(|x| norm(x) == norm(p)) {
        list.insert(0, p.to_string());
        list.truncate(20);
        let _ = settings::update(&json!({"git_repos": list}));
    }
}

fn forget_repo(p: &str) {
    let st = settings::load();
    let list: Vec<String> = st["git_repos"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|x| norm(x) != norm(p)).collect();
    let recent: Vec<String> = st["recent_workspaces"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|x| norm(x) != norm(p)).collect();
    let _ = settings::update(&json!({"git_repos": list, "recent_workspaces": recent}));
}

pub fn status(repo: &Path) -> R<Value> {
    let head = has_head(repo);
    let out = run(repo, &["status", "--porcelain=v1", "-b", "-z", "--untracked-files=all"])?;
    let entries: Vec<&str> = out.split('\0').collect();
    let (mut branch, mut upstream, mut ahead, mut behind) = (String::new(), String::new(), 0u64, 0u64);
    let mut files = vec![];
    let mut conflicted = false;
    let num = |track: &str, word: &str| -> u64 {
        track.find(word).and_then(|i| track[i + word.len()..].trim_start().split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse().ok())).unwrap_or(0)
    };
    let mut i = 0;
    while i < entries.len() {
        let ln = entries[i];
        i += 1;
        if ln.is_empty() {
            continue;
        }
        if let Some(h) = ln.strip_prefix("## ") {
            let (head_part, track) = match (h.rfind('['), h.ends_with(']')) {
                (Some(b), true) => (h[..b].trim(), &h[b + 1..h.len() - 1]),
                _ => (h.trim(), ""),
            };
            if let Some(b) = head_part.strip_prefix("No commits yet on ") {
                branch = b.to_string();
            } else if head_part.starts_with("HEAD (no branch)") {
                branch = "HEAD".into();
            } else {
                let mut parts = head_part.splitn(2, "...");
                branch = parts.next().unwrap_or("").to_string();
                upstream = parts.next().unwrap_or("").to_string();
            }
            ahead = num(track, "ahead");
            behind = num(track, "behind");
            continue;
        }
        if ln.len() < 4 {
            continue;
        }
        let (x, y, path) = (&ln[..1], &ln[1..2], &ln[3..]);
        let mut orig = Value::Null;
        if x == "R" || x == "C" {
            if let Some(o) = entries.get(i) {
                orig = json!(o);
            }
            i += 1;
        }
        let xy = format!("{x}{y}");
        let is_conflicted = CONFLICT_CODES.contains(&xy.as_str());
        conflicted |= is_conflicted;
        let untracked = x == "?" && y == "?";
        files.push(json!({"path": path, "orig_path": orig, "index": x, "worktree": y,
            "staged": x != " " && x != "?" && !is_conflicted, "unstaged": (y != " " || untracked) && !is_conflicted,
            "untracked": untracked, "conflicted": is_conflicted}));
    }
    let stash_count = if head { run(repo, &["stash", "list", "--format=%gd"])?.lines().filter(|l| !l.trim().is_empty()).count() } else { 0 };
    let name = repo.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(json!({"name": name, "path": repo.to_string_lossy(), "branch": branch, "detached": branch == "HEAD", "upstream": upstream,
        "ahead": ahead, "behind": behind, "dirty": !files.is_empty(), "files": files, "operation": op_in_progress(repo),
        "conflicted": conflicted, "stash_count": stash_count, "has_commits": head}))
}

fn diff(repo: &Path, path: &str, staged: bool) -> R<String> {
    let p = path_arg(repo, path)?;
    if staged {
        return Ok(cap(run(repo, &["diff", "--cached", "--", &p])?));
    }
    let mut out = run(repo, &["diff", "--", &p])?;
    if out.is_empty() && run(repo, &["ls-files", "--", &p])?.trim().is_empty() && repo.join(&p).is_file() {
        // an untracked file: all of it is new (--no-index exits 1 when the files differ, which they always do here)
        out = run_codes(Some(repo), &["diff", "--no-index", "--", "/dev/null", &p], TIMEOUT_S, &[0, 1])?;
    }
    Ok(cap(out))
}

fn unstage(repo: &Path, paths: &[String]) -> R<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut a: Vec<&str> = if has_head(repo) { vec!["restore", "--staged", "--"] } else { vec!["rm", "--cached", "-r", "-q", "--"] };
    a.extend(paths.iter().map(String::as_str));
    run(repo, &a).map(|_| ())
}

fn discard(repo: &Path, path: &str) -> R<()> {
    let p = path_arg(repo, path)?;
    let st = status(repo)?;
    let entry = st["files"].as_array().into_iter().flatten().find(|f| f["path"] == p.as_str()).cloned();
    let Some(e) = entry.filter(|e| e["unstaged"] == true || e["conflicted"] == true) else {
        return Err(ge(format!("'{p}' has no unstaged changes to discard.")));
    };
    if e["untracked"] == true {
        let target = repo.join(&p);
        let r = if target.is_dir() { std::fs::remove_dir_all(&target) } else { std::fs::remove_file(&target) };
        r.map_err(|err| ge(format!("Couldn't delete {p}: {err}")))
    } else {
        run(repo, &["checkout", "--", &p]).map(|_| ())
    }
}

fn parse_log(out: &str) -> Vec<Value> {
    out.split('\x1e')
        .map(|l| l.trim_matches('\n'))
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let mut p: Vec<&str> = l.split('\x1f').collect();
            p.resize(9, "");
            json!({"full": p[0], "hash": p[1], "author": p[2], "email": p[3], "date": p[4], "when": p[5],
                   "refs": p[6].split(',').map(str::trim).filter(|r| !r.is_empty()).collect::<Vec<_>>(),
                   "parents": p[7].split_whitespace().collect::<Vec<_>>(), "subject": p[8]})
        })
        .collect()
}

fn branches(repo: &Path) -> R<Vec<Value>> {
    let fmt = "--format=%(refname:short)%00%(HEAD)%00%(upstream:short)%00%(upstream:track)%00%(objectname:short)%00%(committerdate:relative)%00%(contents:subject)";
    let num = |t: &str, w: &str| t.find(w).and_then(|i| t[i + w.len()..].trim_start().split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<u64>().ok())).unwrap_or(0);
    let mut rows = vec![];
    for ln in run(repo, &["for-each-ref", "refs/heads", fmt, "--sort=-committerdate"])?.lines() {
        let p: Vec<&str> = ln.split('\0').collect();
        if p.len() < 7 {
            continue;
        }
        rows.push(json!({"name": p[0], "current": p[1].trim() == "*", "upstream": p[2], "gone": p[3].contains("gone"),
            "ahead": num(p[3], "ahead"), "behind": num(p[3], "behind"), "hash": p[4], "when": p[5], "subject": p[6]}));
    }
    for ln in run(repo, &["for-each-ref", "refs/remotes", fmt, "--sort=-committerdate"])?.lines() {
        let p: Vec<&str> = ln.split('\0').collect();
        if p.len() < 7 || p[0].ends_with("/HEAD") || !p[0].contains('/') {
            continue;
        }
        rows.push(json!({"name": p[0], "current": false, "remote": true, "hash": p[4], "when": p[5], "subject": p[6]}));
    }
    Ok(rows)
}

fn checkout(repo: &Path, branch: &str, create: bool) -> R<String> {
    let b = no_option(branch, "Branch")?;
    if create {
        let remotes: Vec<String> = run(repo, &["remote"])?.split_whitespace().map(String::from).collect();
        if let Some((head, rest)) = b.split_once('/') {
            if remotes.iter().any(|r| r == head) && !rest.is_empty() {
                let local = new_ref(rest, "Branch name")?;
                let exists = !run_codes(Some(repo), &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{local}")], TIMEOUT_S, &[0, 1])?.trim().is_empty();
                return if exists { run(repo, &["checkout", &local]) } else { run(repo, &["checkout", "--track", &b]) }.map(|o| or(o, &format!("Switched to {local}.")));
            }
        }
        let n = new_ref(&b, "Branch name")?;
        return run(repo, &["checkout", "-b", &n]).map(|o| or(o, &format!("Switched to new branch {n}.")));
    }
    if run_codes(Some(repo), &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")], TIMEOUT_S, &[0, 1])?.trim().is_empty() {
        return Err(ge(format!("No local branch named {b:?}.")));
    }
    run(repo, &["checkout", &b]).map(|o| or(o, &format!("Switched to {b}.")))
}

fn or(out: String, fallback: &str) -> String {
    let t = out.trim();
    if t.is_empty() { fallback.to_string() } else { t.to_string() }
}

fn tags(repo: &Path) -> R<Vec<Value>> {
    let fmt = "--format=%(refname:short)%00%(objecttype)%00%(objectname:short)%00%(*objectname:short)%00%(creatordate:relative)%00%(contents:subject)";
    Ok(run(repo, &["for-each-ref", "refs/tags", fmt, "--sort=-creatordate"])?
        .lines()
        .filter_map(|ln| {
            let p: Vec<&str> = ln.split('\0').collect();
            if p.len() < 6 {
                return None;
            }
            let annotated = p[1] == "tag";
            Some(json!({"name": p[0], "annotated": annotated, "commit": if annotated { p[3] } else { p[2] }, "when": p[4], "message": if annotated { p[5] } else { "" }}))
        })
        .collect())
}

fn stash_list(repo: &Path) -> R<Vec<Value>> {
    if !has_head(repo) {
        return Ok(vec![]);
    }
    Ok(run(repo, &["stash", "list", "--format=%gd%x1f%h%x1f%cr%x1f%gs"])?
        .lines()
        .enumerate()
        .filter_map(|(n, ln)| {
            let p: Vec<&str> = ln.split('\x1f').collect();
            if p.len() < 4 {
                return None;
            }
            let idx = p[0].split('{').nth(1).and_then(|x| x.trim_end_matches('}').parse::<u64>().ok()).unwrap_or(n as u64);
            let msg = p[3];
            let (branch, message) = msg
                .strip_prefix("WIP on ")
                .or_else(|| msg.strip_prefix("On "))
                .and_then(|r| r.split_once(": "))
                .map(|(b, m)| (b.to_string(), m.to_string()))
                .unwrap_or_else(|| (String::new(), msg.to_string()));
            Some(json!({"index": idx, "ref": p[0], "hash": p[1], "when": p[2], "branch": branch, "message": message}))
        })
        .collect())
}

fn remotes(repo: &Path) -> R<Vec<Value>> {
    let mut rows: Vec<Value> = vec![];
    for ln in run(repo, &["remote", "-v"])?.lines() {
        let p: Vec<&str> = ln.split_whitespace().collect();
        if p.len() < 3 {
            continue;
        }
        let key = if p[2] == "(fetch)" { "fetch" } else { "push" };
        if let Some(r) = rows.iter_mut().find(|r| r["name"] == p[0]) {
            r[key] = json!(p[1]);
        } else {
            let mut r = json!({"name": p[0], "fetch": "", "push": ""});
            r[key] = json!(p[1]);
            rows.push(r);
        }
    }
    Ok(rows)
}

fn organize_prompt(repo: &Path) -> R<Value> {
    let st = status(repo)?;
    let staged = run(repo, &["diff", "--cached", "--name-status"])?.trim().to_string();
    if staged.is_empty() {
        return Err(ge("Nothing is staged -- stage the changes you want organized first."));
    }
    let stat = run(repo, &["diff", "--cached", "--stat"])?.trim().to_string();
    let recent = if st["has_commits"] == true { run(repo, &["log", "-n8", "--format=%h %s (%an, %ar)"])?.trim().to_string() } else { "(no commits yet)".into() };
    let upstream = st["upstream"].as_str().unwrap_or("").to_string();
    let mut overlap: Vec<String> = vec![];
    let mut upstream_log = String::new();
    if !upstream.is_empty() {
        upstream_log = run(repo, &["log", "-n8", "--format=%h %s (%an, %ar)", "HEAD..@{u}"]).unwrap_or_default().trim().to_string();
        let base = run_codes(Some(repo), &["merge-base", "HEAD", "@{u}"], TIMEOUT_S, &[0, 1]).unwrap_or_default().trim().to_string();
        if !base.is_empty() {
            let theirs: Vec<String> = run(repo, &["diff", "--name-only", &base, "@{u}"]).unwrap_or_default().lines().map(String::from).collect();
            overlap = run(repo, &["diff", "--cached", "--name-only"])?.lines().filter(|p| !p.is_empty() && theirs.iter().any(|t| t == p)).map(String::from).collect();
        }
    }
    let unstaged: Vec<String> = st["files"].as_array().into_iter().flatten().filter(|f| f["unstaged"] == true && f["staged"] != true).filter_map(|f| f["path"].as_str().map(String::from)).collect();
    let branch = if st["detached"] == true { "detached HEAD".to_string() } else { st["branch"].as_str().unwrap_or("").to_string() };
    let sync = if upstream.is_empty() { "no upstream branch".to_string() } else { format!("tracking {upstream}, {} ahead / {} behind as of the last fetch", st["ahead"], st["behind"]) };
    let r = repo.to_string_lossy();
    let mut lines = vec![
        format!("Please organize my staged changes in the repo at {r} (branch {branch}, {sync})."),
        String::new(),
        "Goal: compare my STAGED changes with the last few commits (local and upstream) and edit the staged content where needed so that committing it and then pulling, rebasing or merging goes through with no conflicts or breakage.".into(),
        String::new(),
        "Staged files:".into(),
        staged.clone(),
        String::new(),
        stat,
        String::new(),
        "Recent commits on this branch:".into(),
        recent,
    ];
    if !upstream.is_empty() {
        lines.push(String::new());
        lines.push(format!("Commits on {upstream} not in this branch yet:"));
        lines.push(if upstream_log.is_empty() { "(none as of the last fetch)".into() } else { upstream_log });
        if !overlap.is_empty() {
            lines.push(String::new());
            lines.push(format!("Staged files the upstream also changed (most likely conflicts): {}", overlap.join(", ")));
        }
    }
    if !unstaged.is_empty() {
        lines.push(String::new());
        lines.push(format!("Unstaged/untracked files (leave these alone): {}", unstaged.iter().take(30).cloned().collect::<Vec<_>>().join(", ")));
    }
    lines.push(String::new());
    lines.push("Look at `git diff --cached` and the upstream/recent commits that touch the same files, rework the staged changes so they apply cleanly on top, and stage your edits. Don't commit, push, pull, rebase, merge, reset or switch branches, and don't touch the unstaged files. Then tell me exactly what you changed and why.".into());
    Ok(json!({"prompt": lines.join("\n"), "staged_count": staged.lines().count(), "overlap": overlap}))
}

// ---------------------------------------------------------------- the window's one endpoint
pub fn handle(b: &Value) -> Value {
    match act(b) {
        Ok(v) => v,
        Err(e) => json!({"error": e.message, "kind": e.kind, "recovery": e.recovery}),
    }
}

fn act(b: &Value) -> R<Value> {
    let action = b["action"].as_str().unwrap_or("");
    let a = |k: &str| b[k].as_str().unwrap_or("").to_string();
    let flag = |k: &str| b[k].as_bool().unwrap_or(false);
    // actions without a repository
    match action {
        "repos" => {
            let list: Vec<Value> = known_repos()
                .iter()
                .map(|p| match status(Path::new(p)) {
                    Ok(st) => st,
                    Err(e) => json!({"path": p, "name": Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()), "error": e.message}),
                })
                .collect();
            return Ok(json!({"repos": list, "workspace": crate::conversations::effective()}));
        }
        "add_repo" => {
            let p = a("path");
            if !Path::new(&p).join(".git").exists() {
                return Err(ge("That folder isn't a git repository (no .git inside). Use New repository to make one."));
            }
            remember_repo(&p);
            return Ok(json!({"ok": true, "path": p}));
        }
        "forget_repo" => {
            forget_repo(&a("path"));
            return Ok(json!({"ok": true}));
        }
        "init" => {
            let p = a("path");
            if p.is_empty() || !Path::new(&p).is_dir() {
                return Err(ge("Pick an existing folder for the new repository."));
            }
            if Path::new(&p).join(".git").exists() {
                return Err(ge("That folder is already a git repository."));
            }
            run_codes(Some(Path::new(&p)), &["init", "-b", "main"], TIMEOUT_S, &[0])?;
            remember_repo(&p);
            return Ok(json!({"ok": true, "path": p}));
        }
        "clone" => {
            let url = url_arg(&a("url"))?;
            let parent = a("parent");
            if parent.is_empty() || !Path::new(&parent).is_dir() {
                return Err(ge("Pick the folder to clone into."));
            }
            let guess = url.trim_end_matches('/').trim_end_matches(".git").rsplit(['/', ':']).next().unwrap_or("repo").to_string();
            let name = if a("name").trim().is_empty() { guess } else { a("name").trim().to_string() };
            if name.contains(['/', '\\']) || name.starts_with('.') || name.starts_with('-') {
                return Err(ge("Bad folder name."));
            }
            let dest = Path::new(&parent).join(&name);
            if dest.exists() {
                return Err(ge(format!("{} already exists.", dest.display())));
            }
            run_codes(Some(Path::new(&parent)), &["clone", "--", &url, &name], NET_TIMEOUT_S * 3, &[0])?;
            let d = dest.to_string_lossy().to_string();
            remember_repo(&d);
            return Ok(json!({"ok": true, "path": d}));
        }
        _ => {}
    }
    let repo = repo_path(&a("repo"))?;
    let r = repo.as_path();
    let msg = |m: String| Ok(json!({"ok": true, "message": m}));
    match action {
        "status" => status(r),
        "diff" => Ok(json!({"diff": diff(r, &a("path"), flag("staged"))?})),
        "stage" => {
            let p = paths_arg(r, &b["paths"])?;
            if !p.is_empty() {
                let mut args = vec!["add", "--"];
                args.extend(p.iter().map(String::as_str));
                run(r, &args)?;
            }
            msg("Staged.".into())
        }
        "stage_all" => run(r, &["add", "-A"]).and_then(|_| msg("Staged everything.".into())),
        "unstage" => unstage(r, &paths_arg(r, &b["paths"])?).and_then(|_| msg("Unstaged.".into())),
        "unstage_all" => {
            if has_head(r) {
                run(r, &["reset", "-q"])?;
            } else {
                run_codes(Some(r), &["rm", "--cached", "-r", "-q", "--", "."], TIMEOUT_S, &[0, 128])?;
            }
            msg("Unstaged everything.".into())
        }
        "discard" => discard(r, &a("path")).and_then(|_| msg("Discarded.".into())),
        "discard_all" => {
            if has_head(r) || !run(r, &["ls-files"])?.trim().is_empty() {
                run(r, &["checkout", "--", "."])?;
            }
            run(r, &["clean", "-fd"])?;
            msg("Discarded every unstaged change.".into())
        }
        "commit" => {
            let m = a("message");
            if m.trim().is_empty() {
                return Err(ge("The commit message is empty."));
            }
            let p = paths_arg(r, &b["paths"])?;
            if !p.is_empty() {
                let mut args = vec!["add", "--"];
                args.extend(p.iter().map(String::as_str));
                run(r, &args)?;
            }
            let amend = flag("amend");
            if !amend && run(r, &["diff", "--cached", "--name-only"])?.trim().is_empty() {
                return Err(ge("Nothing staged to commit."));
            }
            if amend && !has_head(r) {
                return Err(ge("There is no commit to amend yet."));
            }
            let mut args = vec!["commit", "-m", m.trim()];
            if amend {
                args.push("--amend");
            }
            let out = run(r, &args)?;
            let hash = run(r, &["rev-parse", "--short", "HEAD"]).unwrap_or_default().trim().to_string();
            Ok(json!({"ok": true, "hash": hash, "message": out.lines().next().unwrap_or("").to_string()}))
        }
        "log" => {
            if !has_head(r) && !flag("all") {
                return Ok(json!({"commits": []}));
            }
            let limit = b["limit"].as_u64().unwrap_or(30).clamp(1, 500);
            let skip = b["skip"].as_u64().unwrap_or(0);
            let (n, sk, f) = (format!("-n{limit}"), format!("--skip={skip}"), format!("--pretty=format:{LOG_FMT}%x1e"));
            let mut args: Vec<String> = vec!["log".into(), n, sk, f];
            if flag("all") {
                args.push("--all".into());
            } else if !a("ref").is_empty() {
                args.push(rev(r, &a("ref"), "Branch or commit")?);
            }
            if !a("path").is_empty() {
                args.push("--".into());
                args.push(path_arg(r, &a("path"))?);
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            Ok(json!({"commits": parse_log(&run(r, &refs)?)}))
        }
        "show" => {
            let full = rev(r, &a("rev"), "Commit")?;
            let mut meta = parse_log(&run(r, &["log", "-n1", &format!("--pretty=format:{LOG_FMT}%x1e"), &full])?).into_iter().next().unwrap_or(json!({}));
            meta["body"] = json!(run(r, &["log", "-n1", "--pretty=format:%b", &full])?.trim());
            meta["files"] = json!(run(r, &["show", "--numstat", "--format=", "-M", &full])?
                .lines()
                .filter_map(|l| {
                    let p: Vec<&str> = l.splitn(3, '\t').collect();
                    (p.len() == 3).then(|| json!({"added": p[0], "deleted": p[1], "path": p[2]}))
                })
                .collect::<Vec<_>>());
            meta["diff"] = json!(cap(run(r, &["show", "--format=", "-M", "--patch", &full])?));
            Ok(meta)
        }
        "revert" => {
            let full = rev(r, &a("rev"), "Commit")?;
            run(r, &["revert", "--no-edit", &full]).map_err(|e| conflict(e, r)).and_then(|o| msg(or(o, "Reverted.")))
        }
        "cherry_pick" => {
            let full = rev(r, &a("rev"), "Commit")?;
            run(r, &["cherry-pick", &full]).map_err(|e| conflict(e, r)).and_then(|o| msg(or(o, "Cherry-picked.")))
        }
        "reset" => {
            let mode = a("mode");
            if !["soft", "mixed", "hard"].contains(&mode.as_str()) {
                return Err(ge("Reset mode must be soft, mixed or hard."));
            }
            let full = rev(r, &a("rev"), "Commit")?;
            run(r, &["reset", &format!("--{mode}"), "-q", &full]).and_then(|o| msg(or(o, &format!("Reset ({mode}) to {}.", &full[..7]))))
        }
        "branches" => Ok(json!({"branches": branches(r)?})),
        "checkout" => checkout(r, &a("branch"), flag("create")).and_then(msg),
        "create_branch" => {
            let n = new_ref(&a("name"), "Branch name")?;
            let start = if a("start").trim().is_empty() { None } else { Some(rev(r, &a("start"), "Start point")?) };
            let mut args = if flag("switch") { vec!["checkout", "-b", n.as_str()] } else { vec!["branch", n.as_str()] };
            if let Some(s) = &start {
                args.push(s);
            }
            run(r, &args).and_then(|o| msg(or(o, &format!("Created {n}."))))
        }
        "delete_branch" => {
            let n = no_option(&a("name"), "Branch")?;
            match run(r, &["branch", if flag("force") { "-D" } else { "-d" }, "--", &n]) {
                Ok(o) => msg(or(o, &format!("Deleted {n}."))),
                Err(e) if e.message.contains("not fully merged") => Err(GitErr {
                    kind: Some("not_merged"),
                    recovery: vec![json!({"action": "force_delete_branch", "label": "Delete anyway (loses its unmerged commits)", "arg": n})],
                    ..e
                }),
                Err(e) => Err(e),
            }
        }
        "rename_branch" => {
            let (old, new) = (no_option(&a("old"), "Branch")?, new_ref(&a("new"), "Branch name")?);
            run(r, &["branch", "-m", "--", &old, &new]).and_then(|_| msg(format!("Renamed {old} to {new}.")))
        }
        "delete_remote_branch" => {
            let rb = no_option(&a("name"), "Remote branch")?;
            let (remote, branch) = rb.split_once('/').ok_or_else(|| ge("Bad remote branch."))?;
            let remote = remote_name(r, remote, true)?;
            let branch = no_option(branch, "Branch")?;
            run_net(r, &["push", &remote, "--delete", &branch]).and_then(|o| msg(or(o, "Deleted on the remote.")))
        }
        "merge" | "rebase" => {
            let target = if a("branch").trim().is_empty() {
                "@{u}".to_string()
            } else {
                rev(r, &a("branch"), "Branch")?;
                a("branch").trim().to_string()
            };
            let args: Vec<&str> = if action == "merge" { vec!["merge", "--no-ff", "--no-edit", &target] } else { vec!["rebase", &target] };
            run(r, &args).map_err(|e| conflict(e, r)).and_then(|o| msg(or(o, "Done.")))
        }
        "abort" | "merge_abort" | "rebase_abort" => {
            let op = op_in_progress(r).ok_or_else(|| ge("Nothing is in progress to abort."))?;
            run(r, &[op, "--abort"]).and_then(|o| msg(or(o, &format!("{op} aborted."))))
        }
        "continue" => {
            let op = op_in_progress(r).ok_or_else(|| ge("No merge, rebase, cherry-pick or revert is in progress."))?;
            let args: Vec<&str> = if op == "merge" { vec!["commit", "--no-edit", "--cleanup=strip"] } else { vec![op, "--continue"] };
            run(r, &args).map_err(|e| GitErr { kind: Some("conflict"), recovery: recovery("conflict"), ..e }).and_then(|o| msg(or(o, "Continued.")))
        }
        "push" | "force_push" | "push_set_upstream" => {
            let mut args: Vec<String> = vec!["push".into(), "--porcelain".into()];
            if action == "force_push" {
                args.push("--force-with-lease".into());
            }
            if action == "push_set_upstream" || flag("set_upstream") {
                let branch = run(r, &["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string();
                let rem: Vec<String> = run(r, &["remote"])?.split_whitespace().map(String::from).collect();
                let remote = if rem.iter().any(|x| x == "origin") { "origin".to_string() } else { rem.first().cloned().ok_or_else(|| ge("This repository has no remote to push to -- add one under Remotes."))? };
                args.extend(["--set-upstream".into(), remote, branch]);
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run_net(r, &refs).and_then(|o| msg(or(o, "Pushed.")))
        }
        "push_tags" => {
            let remote = remote_name(r, if a("remote").is_empty() { "origin" } else { b["remote"].as_str().unwrap_or("origin") }, true)?;
            run_net(r, &["push", &remote, "--tags"]).and_then(|o| msg(or(o, "Tags pushed.")))
        }
        "fetch" => run_net(r, &["fetch", "--all", "--prune", "--tags"]).and_then(|o| msg(or(o, "Fetched."))),
        "pull" => {
            let fl = match a("mode").as_str() {
                "" | "ff-only" => "--ff-only",
                "merge" => "--no-rebase",
                "rebase" => "--rebase",
                _ => return Err(ge("Pull mode must be ff-only, merge or rebase.")),
            };
            run_net(r, &["pull", fl]).map_err(|e| conflict(e, r)).and_then(|o| msg(or(o, "Pulled.")))
        }
        "remotes" => Ok(json!({"remotes": remotes(r)?})),
        "remote_add" => {
            let (n, u) = (remote_name(r, &a("name"), false)?, url_arg(&a("url"))?);
            run(r, &["remote", "add", "--", &n, &u]).and_then(|_| msg(format!("Added {n}.")))
        }
        "remote_remove" => {
            let n = remote_name(r, &a("name"), true)?;
            run(r, &["remote", "remove", &n]).and_then(|_| msg(format!("Removed {n}.")))
        }
        "remote_set_url" => {
            let (n, u) = (remote_name(r, &a("name"), true)?, url_arg(&a("url"))?);
            run(r, &["remote", "set-url", "--", &n, &u]).and_then(|_| msg(format!("{n} now points at {u}.")))
        }
        "tags" => Ok(json!({"tags": tags(r)?})),
        "tag_create" => {
            let n = new_ref(&a("name"), "Tag name")?;
            let target = rev(r, if a("rev").trim().is_empty() { "HEAD" } else { b["rev"].as_str().unwrap_or("HEAD") }, "Commit")?;
            let m = a("message");
            if m.trim().is_empty() {
                run(r, &["tag", "--", &n, &target])?;
            } else {
                run(r, &["tag", "-a", "-m", m.trim(), "--", &n, &target])?;
            }
            msg(format!("Tagged {} as {n}.", &target[..7]))
        }
        "tag_delete" => {
            let n = no_option(&a("name"), "Tag")?;
            run(r, &["tag", "-d", "--", &n]).and_then(|o| msg(or(o, "Deleted.")))
        }
        "stashes" => Ok(json!({"stashes": stash_list(r)?})),
        "stash" => {
            if !has_head(r) {
                return Err(ge("Make a first commit before stashing."));
            }
            let m = if a("message").trim().is_empty() { "Stashed from Lumilite's Git window".to_string() } else { a("message").trim().to_string() };
            let mut args: Vec<&str> = vec!["stash", "push"];
            if b["include_untracked"].as_bool().unwrap_or(true) {
                args.push("-u");
            }
            if flag("keep_index") {
                args.push("--keep-index");
            }
            args.extend(["-m", m.as_str()]);
            let out = run(r, &args)?;
            if out.trim().starts_with("No local changes") {
                return Err(ge("No local changes to stash."));
            }
            msg(or(out, "Stashed."))
        }
        "stash_show" => {
            let sr = stash_ref(r, &b["index"])?;
            let stat = run_codes(Some(r), &["stash", "show", "--include-untracked", "--stat", &sr], TIMEOUT_S, &[0, 1])?;
            let patch = run_codes(Some(r), &["stash", "show", "--include-untracked", "-p", &sr], TIMEOUT_S, &[0, 1])?;
            Ok(json!({"ref": sr, "stat": stat.trim(), "diff": cap(patch)}))
        }
        "stash_apply" | "stash_pop" => {
            let sr = stash_ref(r, &b["index"])?;
            let args: Vec<&str> = if action == "stash_pop" { vec!["stash", "pop", &sr] } else { vec!["stash", "apply", &sr] };
            run(r, &args).map_err(|e| if e.message.to_lowercase().contains("conflict") { GitErr { kind: Some("stash_conflict"), recovery: vec![], ..e } } else { e }).and_then(|o| msg(or(o, "Applied.")))
        }
        "stash_drop" => {
            let sr = stash_ref(r, &b["index"])?;
            run(r, &["stash", "drop", &sr]).and_then(|o| msg(or(o, "Dropped.")))
        }
        "stash_clear" => run(r, &["stash", "clear"]).and_then(|_| msg("All stashes dropped.".into())),
        "stash_branch" => {
            let sr = stash_ref(r, &b["index"])?;
            let n = new_ref(&a("name"), "Branch name")?;
            run(r, &["stash", "branch", &n, &sr]).and_then(|o| msg(or(o, &format!("Made {n} from the stash."))))
        }
        "organize" => organize_prompt(r),
        "identity" => {
            let get = |args: &[&str]| run_codes(Some(r), args, TIMEOUT_S, &[0, 1]).unwrap_or_default().trim().to_string();
            Ok(json!({"name": get(&["config", "--local", "--get", "user.name"]), "email": get(&["config", "--local", "--get", "user.email"]),
                      "effective_name": get(&["config", "--get", "user.name"]), "effective_email": get(&["config", "--get", "user.email"])}))
        }
        "set_identity" => {
            for (key, v) in [("user.name", a("name")), ("user.email", a("email"))] {
                let v = v.trim().to_string();
                if v.contains(['\0', '\n', '\r']) {
                    return Err(ge(format!("Bad {key}.")));
                }
                if v.is_empty() {
                    run_codes(Some(r), &["config", "--local", "--unset", key], TIMEOUT_S, &[0, 5])?;
                } else {
                    run(r, &["config", "--local", key, &v])?;
                }
            }
            msg("Saved.".into())
        }
        _ => Err(ge(format!("Unknown action {action:?}."))),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn classifies_common_failures() {
        assert_eq!(super::classify("hint: Updates were rejected because the remote contains work"), Some("push_rejected"));
        assert_eq!(super::classify("fatal: The current branch x has no upstream branch."), Some("no_upstream"));
        assert_eq!(super::classify("fatal: Not possible to fast-forward, aborting."), Some("diverged"));
        assert_eq!(super::classify("all good"), None);
    }
}
