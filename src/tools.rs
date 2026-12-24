//! The companion's coding tools. Every path is locked to the workspace; every call goes through approvals first.
//!
//! Each tool has a schema (what the model sees), a gate (what the approval card says, or a hard refusal) and a
//! runner (does it). `call` puts the three together and never fails: the model always gets a text result.

/// Tools that only look and never change anything, so several of them can run at the same time. Anything not
/// listed here (writes, commands, git changes, screenshots, tools in other programs) runs one at a time, in order.
pub fn is_read_only(name: &str) -> bool {
    matches!(
        name,
        "read_file" | "read_upload" | "list_dir" | "glob" | "search" | "git_status" | "git_diff" | "git_log" | "recall" | "web_search" | "read_page" | "system_stats"
    )
}

use crate::approvals::{self, Gate, MANAGER, Refused, level_rank};
use crate::{gitdrv, mind_store, shots, sys, uploads};
use regex::RegexBuilder;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// The most of a file read_file looks at (what it shows of it is capped by lines and by READ_SHOWN).
const MAX_READ: usize = 8 << 20;
/// The most characters one read shows; a small context window lowers it (fit).
const READ_SHOWN: usize = 60_000;
const MAX_OUTPUT: usize = 12_000;
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "__pycache__", ".venv", "venv", "dist", "build", ".mypy_cache", ".pytest_cache", ".idea", ".vs", "target", ".next"];

#[derive(Clone)]
pub struct Ctx {
    pub workspace: String,
    pub settings: Value,
    /// Pictures taken this round (the agent shows them to the model after the tool results).
    pub images: Vec<Value>,
    /// This conversation's id (the agent fills it from the request); the browser tools use it to find the pane.
    pub conversation: String,
}

pub enum PathErr {
    Refused(String),
    Tool(String),
}

pub use crate::tool_trait::ToolError as Fail;
impl From<PathErr> for Fail {
    fn from(e: PathErr) -> Self {
        match e {
            PathErr::Refused(r) => Fail::Refused(r),
            PathErr::Tool(t) => Fail::Failed(t),
        }
    }
}
impl From<String> for Fail {
    fn from(s: String) -> Self {
        Fail::Failed(s)
    }
}
impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Fail::Failed(e.to_string())
    }
}

/// Normalise a path without touching the disk (resolves `.` and `..`), then follow symlinks of the parts that exist.
fn canonical_lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    // resolve symlinks in the longest existing prefix
    let mut existing = out.clone();
    let mut rest = vec![];
    while !existing.exists() {
        match existing.file_name() {
            Some(n) => {
                rest.push(n.to_os_string());
                existing.pop();
            }
            None => break,
        }
    }
    let mut real = dunce(std::fs::canonicalize(&existing).unwrap_or(existing));
    for r in rest.into_iter().rev() {
        real.push(r);
    }
    real
}

/// Strip Windows' \\?\ prefix so paths compare and print normally.
fn dunce(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if !rest.starts_with("UNC\\") {
            return PathBuf::from(rest);
        }
    }
    p
}

pub fn resolve(ws: &str, rel: &str, for_write: bool) -> Result<PathBuf, PathErr> {
    if ws.is_empty() {
        return Err(PathErr::Tool("No workspace is open. Ask your user to pick one.".into()));
    }
    let root = canonical_lexical(Path::new(ws));
    let rel = if rel.is_empty() { "." } else { rel };
    let p = canonical_lexical(&root.join(rel));
    let inside = p == root || p.starts_with(&root);
    // Windows paths are case-insensitive: compare whole components, lower-cased (never a plain string prefix,
    // which would let C:\work2 pass for C:\work)
    let same_case = cfg!(windows)
        && PathBuf::from(p.to_string_lossy().to_lowercase()).starts_with(PathBuf::from(root.to_string_lossy().to_lowercase()));
    if !inside && !same_case {
        return Err(PathErr::Refused(format!("{rel} is outside the workspace.")));
    }
    if for_write {
        let tail = p.strip_prefix(&root).map(Path::to_path_buf).unwrap_or_default();
        if tail.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")) {
            return Err(PathErr::Refused("I don't write inside .git directly -- that's what the git tools are for.".into()));
        }
    }
    Ok(p)
}

fn rel_of(ws: &str, p: &Path) -> String {
    let root = canonical_lexical(Path::new(ws));
    let p = canonical_lexical(p);
    let r = p.strip_prefix(&root).map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.to_string_lossy().into_owned());
    if r.is_empty() { ".".into() } else { r }
}

fn clip(text: &str, limit: usize) -> String {
    let n = text.chars().count();
    if n <= limit { text.to_string() } else { format!("{}\n... ({} more characters cut)", text.chars().take(limit).collect::<String>(), n - limit) }
}

/// The largest file the code tab opens (bigger ones are almost never hand-edited source).
const EDITOR_MAX_BYTES: u64 = 4 << 20;

/// A workspace file's text, for the code tab. Refuses paths outside the workspace, very large files and binaries.
pub fn read_for_editor(ws: &str, rel: &str) -> Result<String, String> {
    let p = resolve(ws, rel, false).map_err(|e| match e {
        PathErr::Tool(m) | PathErr::Refused(m) => m,
    })?;
    let meta = std::fs::metadata(&p).map_err(|_| format!("{rel} doesn't exist."))?;
    if !meta.is_file() {
        return Err(format!("{rel} isn't a file."));
    }
    if meta.len() > EDITOR_MAX_BYTES {
        return Err(format!("{rel} is too big to open here ({} MB).", meta.len() >> 20));
    }
    let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
    if bytes.iter().take(8000).any(|&b| b == 0) {
        return Err(format!("{rel} isn't a text file."));
    }
    String::from_utf8(bytes).map_err(|_| format!("{rel} isn't UTF-8 text."))
}

/// Save what the user typed in the code tab. It is their own edit, so it needs no approval card; it still has to be
/// inside the workspace and outside .git.
pub fn save_from_editor(ws: &str, rel: &str, content: &str) -> Result<(), String> {
    let p = resolve(ws, rel, true).map_err(|e| match e {
        PathErr::Tool(m) | PathErr::Refused(m) => m,
    })?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    crate::paths::write_atomic(&p, content).map_err(|e| format!("Couldn't save {rel}: {e}"))
}

/// The workspace's files (relative, forward slashes), for the code tab's Open box. Skips the usual build and
/// dependency folders, and stops at `limit`.
pub fn workspace_files(ws: &str, limit: usize) -> Vec<String> {
    if ws.is_empty() {
        return vec![];
    }
    // generated folders of Unreal projects too: they hold hundreds of thousands of files nobody edits by hand
    const ALSO_SKIP: &[&str] = &["Intermediate", "Binaries", "Saved", "DerivedDataCache"];
    let mut out: Vec<String> = walkdir::WalkDir::new(ws)
        .into_iter()
        .filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            !(e.file_type().is_dir() && e.depth() > 0 && (SKIP_DIRS.contains(&n.as_ref()) || ALSO_SKIP.contains(&n.as_ref())))
        })
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .take(limit)
        .map(|e| rel_of(ws, e.path()))
        .collect();
    out.sort_by_key(|p| p.to_lowercase());
    out
}

fn walk(root: &Path) -> impl Iterator<Item = PathBuf> {
    walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| !(e.file_type().is_dir() && e.depth() > 0 && SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref())))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
}

/// Shell-style wildcard match (`*` matches anything, `/` included, like Python's fnmatch). Case-insensitive on Windows.
pub fn fnmatch(name: &str, pat: &str) -> bool {
    let mut rx = String::from("^");
    let mut chars = pat.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => rx.push_str(".*"),
            '?' => rx.push('.'),
            '[' => {
                let mut cls = String::new();
                let mut closed = false;
                for d in chars.by_ref() {
                    if d == ']' {
                        closed = true;
                        break;
                    }
                    cls.push(d);
                }
                if closed {
                    let cls = if let Some(r) = cls.strip_prefix('!') { format!("^{r}") } else { cls };
                    rx.push('[');
                    rx.push_str(&cls.replace('\\', "\\\\"));
                    rx.push(']');
                } else {
                    rx.push_str("\\[");
                    rx.push_str(&regex::escape(&cls));
                }
            }
            other => rx.push_str(&regex::escape(&other.to_string())),
        }
    }
    rx.push('$');
    RegexBuilder::new(&rx).case_insensitive(cfg!(windows)).dot_matches_new_line(true).build().map(|r| r.is_match(name)).unwrap_or(false)
}

fn a_str<'a>(a: &'a Value, k: &str) -> &'a str {
    a.get(k).and_then(Value::as_str).unwrap_or("")
}
fn need_str<'a>(a: &'a Value, k: &str) -> Result<&'a str, Fail> {
    a.get(k).and_then(Value::as_str).ok_or_else(|| Fail::Failed(format!("missing argument '{k}'")))
}
fn a_int(a: &Value, k: &str) -> Option<i64> {
    a.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).or_else(|| v.as_str().and_then(|s| s.parse().ok())))
}
fn a_bool(a: &Value, k: &str) -> bool {
    a.get(k).and_then(|v| v.as_bool().or_else(|| v.as_str().map(|s| s.eq_ignore_ascii_case("true")))).unwrap_or(false)
}

/// The screenshot tool's steps (models sometimes send the list as a JSON string).
fn actions_of(a: &Value) -> Vec<Value> {
    match a.get("actions") {
        Some(Value::Array(v)) => v.iter().filter(|x| x.is_object()).cloned().collect(),
        Some(Value::String(s)) => serde_json::from_str::<Vec<Value>>(s).unwrap_or_default().into_iter().filter(Value::is_object).collect(),
        _ => vec![],
    }
}

fn numbered(lines: &[&str], a: &Value) -> String {
    let start = a_int(a, "start_line").unwrap_or(1).max(1) as usize;
    let end = (a_int(a, "end_line").map(|e| e as usize).unwrap_or(start + 799)).min(lines.len());
    let body: Vec<String> = (start..=end).filter(|i| *i >= 1 && *i <= lines.len()).map(|i| format!("{i:>5}  {}", lines[i - 1])).collect();
    let more = if end < lines.len() || start > 1 { format!("\n({} lines total; showed {start}-{end})", lines.len()) } else { String::new() };
    fit_lines(&(body.join("\n") + &more), READ_SHOWN)
}

/// A numbered read cut to `max` characters at a line, saying where to read on.
fn fit_lines(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    // the footer of numbered(): "(N lines total; showed A-B)"
    let (body, total) = match text.rsplit_once("\n(") {
        Some((b, f)) if f.contains(" lines total") => (b, f.split(' ').next().and_then(|n| n.parse::<usize>().ok())),
        _ => (text, None),
    };
    let total = total.map(|n| format!(" of {n}")).unwrap_or_default();
    let number = |l: &str| l.trim_start().split(' ').next().and_then(|n| n.parse::<usize>().ok());
    let first = body.lines().next().and_then(number).unwrap_or(1);
    let room = max.saturating_sub(260);
    let (mut used, mut last, mut kept) = (0usize, 0usize, vec![]);
    for l in body.lines() {
        used += l.chars().count() + 1;
        if used > room {
            break;
        }
        last = number(l).unwrap_or(last);
        kept.push(l);
    }
    if kept.is_empty() {
        let head: String = body.chars().take(room).collect();
        return format!("{head}\n(line {first}{total} is too long to show whole in your context window. Use search to find the part you need.)");
    }
    format!("{}\n(cut to fit your context window: showed lines {first}-{last}{total}. To read on, call this again with start_line={}; \
or use search to find the part you need.)", kept.join("\n"), last + 1)
}

/// A tool's result cut to `max` characters (the agent's share of the model's context window for one result), saying how
/// to see the rest. What is worth keeping differs: a file or a page reads on from where it was cut, a list of matches
/// keeps its start, and a command's output keeps both ends (the end is where the error is).
pub fn fit(name: &str, args: &Value, text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    match name {
        "read_file" | "read_upload" => fit_lines(text, max),
        "read_page" => {
            let Some(at) = text.find(".\n\n").map(|i| i + 3) else { return clip(text, max) };
            let part = text[at..].rsplit_once("\n\n[").map(|(p, _)| p).unwrap_or(&text[at..]);
            let shown: String = part.chars().take(max.saturating_sub(text[..at].chars().count() + 160).max(200)).collect();
            let next = a_int(args, "start").unwrap_or(0).max(0) as usize + shown.chars().count();
            format!("{}{shown}\n\n[Cut to fit your context window: call read_page again with start={next} to read on.]", &text[..at])
        }
        "search" | "glob" | "list_dir" | "git_log" | "git_status" => {
            let mut used = 0;
            let kept: Vec<&str> = text.lines().take_while(|l| { used += l.chars().count() + 1; used + 160 <= max }).collect();
            if kept.is_empty() {
                return clip(text, max);
            }
            format!("{}\n({} more lines cut to fit your context window. Narrow the path or the pattern to see them.)", kept.join("\n"), text.lines().count() - kept.len())
        }
        _ => {
            let room = max.saturating_sub(160);
            let head: String = text.chars().take(room * 6 / 10).collect();
            let tail: String = text.chars().skip(n - room * 4 / 10).collect();
            format!("{head}\n... [{} characters cut from the middle to fit your context window; ask for a narrower part if you need them] ...\n{tail}", n - room * 6 / 10 - room * 4 / 10)
        }
    }
}

/// edit_file's replacement. read_file shows lines without their \r, so on a CRLF file (any Windows checkout with
/// core.autocrlf, Unreal projects included) the model's old_text has bare \n and never matched: it is matched in the
/// file's own line endings, and new_text is written in them too. If that still finds nothing, lines are compared with
/// trailing spaces ignored, and then with the whole block indented more or less than the file has it (new_text is
/// moved by the same amount); either is used only when it finds exactly one place. A miss says which lines come
/// closest. Returns (new text, replacements, a note for the model when the indentation was adjusted).
pub fn apply_edit(text: &str, old: &str, new: &str, all: bool) -> Result<(String, usize, Option<String>), String> {
    let crlf = text.contains("\r\n");
    let fix = |s: &str| {
        let lf = s.replace("\r\n", "\n");
        if crlf { lf.replace('\n', "\r\n") } else { lf }
    };
    let (old_f, new_f) = (fix(old), fix(new));
    let count = text.matches(&old_f).count();
    if count > 1 && !all {
        return Err(format!("old_text appears {count} times; add more context or set replace_all."));
    }
    if count > 0 {
        let out = if all { text.replace(&old_f, &new_f) } else { text.replacen(&old_f, &new_f, 1) };
        return Ok((out, if all { count } else { 1 }, None));
    }
    // trailing-whitespace-blind, whole lines only
    let eol = if crlf { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.split(eol).collect();
    let old_lf = old.replace("\r\n", "\n");
    let want: Vec<&str> = old_lf.trim_matches('\n').split('\n').map(str::trim_end).collect();
    if want.iter().all(|l| l.is_empty()) {
        return Err("old_text is only blank lines.".into());
    }
    let hits: Vec<usize> = (0..lines.len().saturating_sub(want.len() - 1))
        .filter(|&i| want.iter().enumerate().all(|(j, w)| lines[i + j].trim_end() == *w))
        .collect();
    match hits.len() {
        1 => {
            let i = hits[0];
            let mut out: Vec<String> = lines[..i].iter().map(|s| s.to_string()).collect();
            out.push(new.replace("\r\n", "\n").trim_matches('\n').split('\n').collect::<Vec<_>>().join(eol));
            out.extend(lines[i + want.len()..].iter().map(|s| s.to_string()));
            Ok((out.join(eol), 1, None))
        }
        0 => {
            let shifted: Vec<(usize, Shift)> = (0..lines.len().saturating_sub(want.len() - 1))
                .filter_map(|i| Shift::between(&want, &lines[i..i + want.len()]).map(|s| (i, s)))
                .collect();
            if let [(i, shift)] = &shifted[..]
                && let Some(moved) = shift.apply(new.replace("\r\n", "\n").trim_matches('\n'))
            {
                let mut out: Vec<String> = lines[..*i].iter().map(|s| s.to_string()).collect();
                out.push(moved.join(eol));
                out.extend(lines[i + want.len()..].iter().map(|s| s.to_string()));
                let note = format!("old_text was indented differently from the file (lines {}-{}), so new_text was moved to the file's indentation. Check it if that matters.", i + 1, i + want.len());
                return Ok((out.join(eol), 1, Some(note)));
            }
            let mut msg = String::from(if shifted.len() > 1 {
                "old_text wasn't found as written, and with a different indentation it fits more than one place."
            } else {
                "old_text wasn't found."
            });
            match closest(&lines, &want) {
                Some((i, share)) => {
                    let near: Vec<String> = (i..(i + want.len()).min(lines.len())).take(25)
                        .map(|k| format!("{:>5}  {}", k + 1, lines[k].trim_end().chars().take(240).collect::<String>())).collect();
                    msg.push_str(&format!(" The closest lines in the file ({share}% alike):\n{}\nCopy old_text from the file exactly, indentation included", near.join("\n")));
                }
                None => msg.push_str(" Nothing in the file is close to it. Read just the lines you need (start_line/end_line) and copy old_text from them exactly, indentation included"),
            }
            msg.push_str(" (the line numbers and the two spaces after them are not part of the file).");
            Err(msg)
        }
        n => Err(format!("old_text (ignoring trailing spaces) appears {n} times; add more context.")),
    }
}

/// How a whole block's indentation differs from the file's: the same whitespace in front of every line, more or less.
enum Shift {
    More(String),
    Less(String),
}

impl Shift {
    fn between(want: &[&str], have: &[&str]) -> Option<Shift> {
        let mut found: Option<Shift> = None;
        for (w, h) in want.iter().zip(have) {
            let h = h.trim_end();
            if w.is_empty() && h.is_empty() {
                continue;
            }
            if w.is_empty() || w.trim_start() != h.trim_start() {
                return None;
            }
            // the same text, so the longer line ends with the shorter one unless the whitespace itself differs
            let this = if let Some(p) = h.strip_suffix(w) { Shift::More(p.into()) } else { Shift::Less(w.strip_suffix(h)?.into()) };
            match (&found, &this) {
                (None, _) => found = Some(this),
                (Some(Shift::More(a)), Shift::More(b)) | (Some(Shift::Less(a)), Shift::Less(b)) if a == b => {}
                _ => return None,
            }
        }
        found
    }

    /// The new lines moved the same way, or None if one of them has less indentation than there is to take off.
    fn apply(&self, new: &str) -> Option<Vec<String>> {
        new.split('\n')
            .map(|l| match self {
                _ if l.trim().is_empty() => Some(String::new()),
                Shift::More(p) => Some(format!("{p}{l}")),
                Shift::Less(p) => l.strip_prefix(p.as_str()).map(String::from),
            })
            .collect()
    }
}

/// Where in the file the wanted lines come closest, and how alike they are (percent). None when nothing is near.
fn closest(lines: &[&str], want: &[&str]) -> Option<(usize, usize)> {
    // a line as its sorted pairs of characters: how many two lines share says how alike they are (Dice)
    fn pairs(l: &str) -> Vec<(char, char)> {
        let c: Vec<char> = l.trim().chars().filter(|c| !c.is_whitespace()).take(200).collect();
        let mut p: Vec<(char, char)> = if c.len() == 1 { vec![(c[0], c[0])] } else { c.windows(2).map(|w| (w[0], w[1])).collect() };
        p.sort_unstable();
        p
    }
    fn alike(a: &[(char, char)], b: &[(char, char)]) -> f64 {
        let (mut i, mut j, mut both) = (0, 0, 0usize);
        while i < a.len() && j < b.len() {
            match a[i].cmp(&b[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => { both += 1; i += 1; j += 1; }
            }
        }
        2.0 * both as f64 / (a.len() + b.len()).max(1) as f64
    }
    // the first lines that say something are enough to find the place, and keep a big file quick
    let want: Vec<(usize, Vec<(char, char)>)> = want.iter().enumerate().map(|(k, l)| (k, pairs(l))).filter(|(_, p)| !p.is_empty()).take(12).collect();
    let have: Vec<Vec<(char, char)>> = lines.iter().take(30_000).map(|l| pairs(l)).collect();
    if want.is_empty() {
        return None;
    }
    let mut best = (0usize, 0.0f64);
    for i in 0..have.len() {
        let score = want.iter().map(|(k, w)| have.get(i + k).map(|h| alike(w, h)).unwrap_or(0.0)).sum::<f64>() / want.len() as f64;
        if score > best.1 {
            best = (i, score);
        }
    }
    (best.1 >= 0.5).then_some((best.0, (best.1 * 100.0) as usize))
}

/// The longest project notes file kept (characters): it goes into every request.
pub const NOTES_MAX: usize = 6_000;

/// Where her notes on a workspace live: the data folder (never the user's repository), one file per folder.
/// On the Pi, root goes through one helper with its own limits (scripts/pi_admin.py): say so where the shell is offered.
fn pi_admin_note() -> &'static str {
    if cfg!(unix) && Path::new("/usr/local/sbin/pi-admin").exists() {
        " On this Pi you are not root and have no docker group: for anything needing root (logs, the journal, containers, \
services, packages, reading system files) run `sudo pi-admin <command>`; `sudo pi-admin help` lists them. Dredge and Portainer, \
the network, SSH, Tailscale, Docker itself, the firewall and power (reboot, shutdown) are off limits: it refuses them, so \
don't look for another way round. If a fix needs one of those, stop and say what the user should do."
    } else {
        ""
    }
}

pub fn notes_path(ws: &str) -> PathBuf {
    let key = canonical_lexical(Path::new(ws)).to_string_lossy().into_owned();
    let key = if cfg!(windows) { key.to_lowercase() } else { key };
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    crate::paths::sub("project_notes").join(format!("{h:016x}.md"))
}

/// What she knows about this workspace before looking: the project's own agent notes (AGENTS.md / CLAUDE.md) and her
/// notes from project_notes. Goes next to the user's message, not into the system prompt, so the cached start of the
/// request stays the same when she edits them.
pub fn project_context(ws: &str) -> Option<String> {
    if ws.is_empty() {
        return None;
    }
    let mut parts = vec![];
    // what kind of project this is, when its engine needs handling of its own
    if let Some(g) = crate::unity::guide(ws) {
        parts.push(g);
    }
    for name in ["AGENTS.md", "CLAUDE.md"] {
        if let Ok(t) = std::fs::read_to_string(Path::new(ws).join(name)) {
            if !t.trim().is_empty() {
                parts.push(format!("{name} (the project's own notes for coding agents):\n{}", clip(t.trim(), 6000)));
            }
        }
    }
    match std::fs::read_to_string(notes_path(ws)) {
        Ok(t) if !t.trim().is_empty() => parts.push(format!("Your own notes on this project (project_notes):\n{}", t.trim())),
        _ => parts.push("You have no notes on this project yet. When you learn how it is laid out, built or run, save that with project_notes.".into()),
    }
    Some(parts.join("\n\n"))
}

/// The todo tool's items, cleaned up (models send the list as a JSON string sometimes).
fn todo_items(a: &Value) -> Vec<Value> {
    let raw = match a.get("items") {
        Some(Value::Array(v)) => v.clone(),
        Some(Value::String(t)) => serde_json::from_str::<Vec<Value>>(t).unwrap_or_default(),
        _ => vec![],
    };
    raw.iter()
        .filter_map(|i| {
            let text = i["text"].as_str().or(i["content"].as_str()).or(i.as_str())?.trim();
            let status = match i["status"].as_str().unwrap_or("pending") {
                "done" | "completed" | "complete" => "done",
                "in_progress" | "active" | "doing" => "in_progress",
                _ => "pending",
            };
            (!text.is_empty()).then(|| json!({"text": text.chars().take(300).collect::<String>(), "status": status}))
        })
        .take(30)
        .collect()
}

pub fn todo_text(items: &[Value]) -> String {
    if items.is_empty() {
        return "(the to-do list is empty)".into();
    }
    items
        .iter()
        .map(|i| format!("[{}] {}", match i["status"].as_str() { Some("done") => "x", Some("in_progress") => ">", _ => " " }, i["text"].as_str().unwrap_or("")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A folder search skips files bigger than this (and binaries); a single file named as the path is searched whatever its
/// size (an Unreal log runs to hundreds of megabytes, and printing slices of it with commands cost dozens of steps).
const SEARCH_FOLDER_FILE_MAX: u64 = 50 << 20;

fn search_files(ws: &str, root: &Path, rx: &regex::Regex, glob: &str, max: usize, around: usize) -> String {
    use std::io::BufRead;
    let single = root.is_file();
    let t0 = Instant::now();
    let limit = Duration::from_secs(if single { 90 } else { 30 });
    let mut out: Vec<String> = vec![];
    let (mut shown, mut total, mut files_hit) = (0usize, 0usize, 0usize);
    let mut stopped = false;
    for f in walk(root) {
        let base = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !single && (!fnmatch(&base, glob) || f.metadata().map(|m| m.len() > SEARCH_FOLDER_FILE_MAX).unwrap_or(true)) {
            continue;
        }
        let Ok(file) = std::fs::File::open(&f) else { continue };
        let mut rd = std::io::BufReader::with_capacity(1 << 20, file);
        let rel = rel_of(ws, &f);
        let mut before: std::collections::VecDeque<(usize, String)> = std::collections::VecDeque::new();
        let mut after_left = 0usize;
        let mut last_printed = 0usize;
        let mut buf = Vec::new();
        let mut n = 0usize;
        let mut hit_here = false;
        loop {
            buf.clear();
            match rd.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            n += 1;
            if n == 1 && buf.iter().take(8000).any(|&b| b == 0) && !(buf.starts_with(&[0xFF, 0xFE]) || buf.starts_with(&[0xFE, 0xFF])) {
                break; // a binary file
            }
            let line = String::from_utf8_lossy(&buf).trim_end_matches(['\r', '\n']).to_string();
            let short = |l: &str| l.trim().chars().take(240).collect::<String>();
            if rx.is_match(&line) {
                total += 1;
                hit_here = true;
                if shown < max {
                    if around > 0 && last_printed > 0 && before.front().is_some_and(|(k, _)| *k > last_printed + 1) {
                        out.push("--".into());
                    }
                    for (k, l) in before.drain(..) {
                        if k > last_printed {
                            out.push(format!("{rel}-{k}- {}", short(&l)));
                        }
                    }
                    out.push(format!("{rel}:{n}: {}", short(&line)));
                    last_printed = n;
                    shown += 1;
                    after_left = around;
                }
            } else if after_left > 0 && shown <= max {
                out.push(format!("{rel}-{n}- {}", short(&line)));
                last_printed = n;
                after_left -= 1;
            }
            if around > 0 {
                before.push_back((n, line));
                if before.len() > around {
                    before.pop_front();
                }
            }
            if n % 4096 == 0 && t0.elapsed() > limit {
                stopped = true;
                break;
            }
        }
        if hit_here {
            files_hit += 1;
        }
        if stopped || t0.elapsed() > limit {
            stopped = true;
            break;
        }
    }
    if total == 0 {
        return if stopped { "(no matches before the search stopped at its time limit -- narrow the path)".into() } else { "(no matches)".into() };
    }
    let mut text = clip(&out.join("\n"), 40_000);
    if total > shown {
        text.push_str(&format!("\n({total} matches in {files_hit} file(s); showed the first {shown}. Narrow the pattern, or raise max_results.)"));
    }
    if stopped {
        text.push_str("\n(the search stopped at its time limit; there may be more)");
    }
    text
}

// ---------------------------------------------------------------- runners
fn run_tool(name: &str, a: &Value, ctx: &mut Ctx) -> Result<String, Fail> {
    let ws = ctx.workspace.clone();
    let level = ctx.settings["git_level"].as_str().unwrap_or("none").to_string();
    match name {
        "read_file" => {
            let rel = need_str(a, "path")?;
            let p = resolve(&ws, rel, false)?;
            if !p.is_file() {
                return Err(Fail::Failed(format!("{rel} isn't a file.")));
            }
            let mut data = std::fs::read(&p)?;
            data.truncate(MAX_READ);
            if data[..data.len().min(4096)].contains(&0) {
                return Ok(format!("{rel} is a binary file ({} bytes).", p.metadata().map(|m| m.len()).unwrap_or(0)));
            }
            let text = String::from_utf8_lossy(&data);
            let lines: Vec<&str> = text.lines().collect();
            Ok(numbered(&lines, a))
        }
        "read_upload" => {
            let info = uploads::describe(a_str(a, "id")).ok_or_else(|| Fail::Failed("No attached file with that id.".into()))?;
            if info["kind"] != "text" {
                return Ok(format!("{} is an image ({} bytes), not a text file.", info["name"].as_str().unwrap_or(""), info["size"]));
            }
            let text = uploads::text_of(a_str(a, "id"));
            let lines: Vec<&str> = text.lines().collect();
            Ok(numbered(&lines, a))
        }
        "web_search" => {
            let q = need_str(a, "query")?.trim();
            let n = a_int(a, "count").map(|n| n.max(1) as usize).unwrap_or(crate::websearch::DEFAULT_COUNT);
            let hits = crate::websearch::search(q, n).map_err(Fail::Failed)?;
            Ok(crate::websearch::format(q, &hits))
        }
        "system_stats" => Ok(crate::sysmon::report(a_int(a, "seconds").unwrap_or(60).max(0) as u64)),
        "read_page" => {
            let page = crate::websearch::fetch(need_str(a, "url")?).map_err(Fail::Failed)?;
            Ok(crate::websearch::format_page(&page, a_int(a, "start").unwrap_or(0).max(0) as usize))
        }
        "screenshot" => {
            let target = need_str(a, "target")?;
            let opts = shots::ShotOpts {
                width: a_int(a, "width").unwrap_or(1280).max(0) as u32,
                height: a_int(a, "height").unwrap_or(800).max(0) as u32,
                wait_ms: a_int(a, "wait_ms").unwrap_or(500).max(0) as u64,
                full_page: a_bool(a, "full_page"),
                selector: a_str(a, "selector").to_string(),
                actions: actions_of(a),
            };
            let r = shots::capture(&ws, target, &opts)?;
            let what = if opts.selector.trim().is_empty() { target.to_string() } else { format!("{} on {target}", opts.selector.trim()) };
            ctx.images.push(json!({"id": r.id, "label": format!("{what} at {}x{}", r.width, r.height)}));
            let mut text = format!("Took a screenshot of {what} at {}x{}. The picture follows.", r.width, r.height);
            if !r.steps.is_empty() {
                text.push_str("\nSteps:\n");
                text.push_str(&r.steps.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n"));
            }
            if !r.title.is_empty() {
                text.push_str(&format!("\nPage title: {}", r.title));
            }
            match &r.text {
                Some((_, 0)) => text.push_str("\nThe page shows no text at all -- check whether it rendered."),
                Some((t, n)) => text.push_str(&format!("\nVisible text ({n} characters): {t}{}", if *n > t.chars().count() { " ..." } else { "" })),
                None => {}
            }
            if r.problems.is_empty() {
                text.push_str("\nNo script errors or failed requests.");
            } else {
                text.push_str("\nThe page reported problems:\n");
                text.push_str(&r.problems.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n"));
            }
            Ok(text)
        }
        "browser_page" => {
            let conv = ctx.conversation.clone();
            if conv.is_empty() {
                return Err(Fail::Refused("this turn has no conversation id, so there is no browser pane to drive.".into()));
            }
            let target = a_str(a, "url").to_string();
            let tab = a_str(a, "tab").to_string();
            let new_tab = a.get("new_tab").and_then(Value::as_bool).unwrap_or(false);
            let steps = actions_of(a);
            if target.is_empty() && steps.is_empty() && !new_tab {
                return Err(Fail::Refused("Say what to do: a url to open, a tab to switch to, or steps to run on the page.".into()));
            }
            // opening a new tab goes through the registry so it exists before we drive it
            if new_tab {
                let url = if target.is_empty() { String::new() } else { crate::browser::check_url(&ws, &target).map_err(|e| Fail::Refused(e))?.0 };
                crate::browser::new_tab(&conv, &url).map_err(|e| Fail::Failed(e))?;
            } else if !target.is_empty() {
                let url = crate::browser::check_url(&ws, &target).map_err(|e| Fail::Refused(e))?.0;
                // navigate the active tab (or the tab matching `tab`)
                crate::browser::navigate(&conv, &url).map_err(|e| e)?;
            }
            let out = match shots::pane(&conv, &tab, |d| {
                // the one-driver rule: if your user is in the pane, let them finish before touching it
                d.wait_for_user()?;
                let mut notes = vec![];
                for s in steps.iter().take(shots::MAX_ACTIONS) {
                    let what = shots::describe_action(s);
                    match d.step(s) {
                        Ok(found) if found.is_empty() => notes.push(format!("{what}: ok")),
                        Ok(found) => notes.push(format!("{what} {found}")),
                        Err(e) => notes.push(format!("{what}: FAILED -- {e}")),
                    }
                }
                let v = d.view();
                let mut text = String::new();
                if !notes.is_empty() {
                    text.push_str(&notes.join("\n"));
                }
                text.push_str(&format!("\nNow showing {} \"{}\"", v.url.chars().take(120).collect::<String>(), v.title));
                if !v.text.is_empty() {
                    text.push_str(&format!("\nVisible text: {}", v.text));
                }
                if !v.problems.is_empty() {
                    text.push_str(&format!("\nThe page reported: {}", v.problems.join("; ")));
                }
                Ok(text)
            }) {
                Ok(out) => out,
                Err(r) => return Err(Fail::Refused(r.0)),
            };
            Ok(out)
        }
        "list_dir" => {
            let rel = a_str(a, "path");
            let p = resolve(&ws, rel, false)?;
            if !p.is_dir() {
                return Err(Fail::Failed(format!("{rel} isn't a folder.")));
            }
            let mut entries: Vec<(bool, String, u64)> = std::fs::read_dir(&p)?
                .flatten()
                .map(|e| {
                    let m = e.metadata().ok();
                    (m.as_ref().is_some_and(|m| m.is_dir()), e.file_name().to_string_lossy().into_owned(), m.map(|m| m.len()).unwrap_or(0))
                })
                .collect();
            entries.sort_by(|a, b| (!a.0, a.1.to_lowercase()).cmp(&(!b.0, b.1.to_lowercase())));
            let rows: Vec<String> = entries.iter().take(400).map(|(d, n, s)| if *d { format!("{n}/") } else { format!("{n}  ({s} B)") }).collect();
            Ok(if rows.is_empty() { "(empty)".into() } else { rows.join("\n") })
        }
        "glob" => {
            let root = resolve(&ws, a_str(a, "path"), false)?;
            let pat = need_str(a, "pattern")?;
            let mut hits: Vec<String> = walk(&root)
                .filter_map(|f| {
                    let r = rel_of(&ws, &f);
                    let base = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    (fnmatch(&r, pat) || fnmatch(&base, pat)).then_some(r)
                })
                .collect();
            hits.sort();
            hits.truncate(500);
            Ok(if hits.is_empty() { "(no matches)".into() } else { hits.join("\n") })
        }
        "search" => {
            let root = resolve(&ws, a_str(a, "path"), false)?;
            let rx = RegexBuilder::new(need_str(a, "pattern")?)
                .case_insensitive(!a_bool(a, "case_sensitive"))
                .build()
                .map_err(|e| Fail::Failed(format!("Bad regex: {e}")))?;
            let glob = if a_str(a, "glob").is_empty() { "*" } else { a_str(a, "glob") };
            let max = a_int(a, "max_results").unwrap_or(100).clamp(1, 500) as usize;
            let around = a_int(a, "context").unwrap_or(0).clamp(0, 5) as usize;
            Ok(search_files(&ws, &root, &rx, glob, max, around))
        }
        "write_file" => {
            let rel = need_str(a, "path")?;
            let content = need_str(a, "content")?;
            let p = resolve(&ws, rel, true)?;
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let existed = p.exists();
            crate::checkpoints::before_change(&ws, &rel_of(&ws, &p), &p);
            std::fs::write(&p, content)?;
            Ok(format!("{} {rel} ({} characters).", if existed { "Overwrote" } else { "Created" }, content.chars().count()))
        }
        "edit_file" => {
            let rel = need_str(a, "path")?;
            let (old, new) = (need_str(a, "old_text")?, need_str(a, "new_text")?);
            let p = resolve(&ws, rel, true)?;
            if !p.is_file() {
                return Err(Fail::Failed(format!("{rel} doesn't exist -- use write_file to create it.")));
            }
            let text = std::fs::read_to_string(&p)?;
            if old.is_empty() {
                return Err(Fail::Failed("old_text is empty.".into()));
            }
            let all = a_bool(a, "replace_all");
            let (edited, n, note) = apply_edit(&text, old, new, all).map_err(Fail::Failed)?;
            crate::checkpoints::before_change(&ws, &rel_of(&ws, &p), &p);
            std::fs::write(&p, edited)?;
            let note = note.map(|t| format!(" {t}")).unwrap_or_default();
            Ok(format!("Edited {rel} ({n} replacement{}).{note}", if n > 1 { "s" } else { "" }))
        }
        "delete_file" => {
            let rel = need_str(a, "path")?;
            let p = resolve(&ws, rel, true)?;
            if !p.is_file() {
                return Err(Fail::Failed(format!("{rel} isn't a file.")));
            }
            crate::checkpoints::before_change(&ws, &rel_of(&ws, &p), &p);
            std::fs::remove_file(&p)?;
            Ok(format!("Deleted {rel}."))
        }
        "run_command" => {
            /// Output passed on live per command; the rest is in the result when it ends.
            const LIVE_OUTPUT_MAX: usize = 200_000;
            let command = need_str(a, "command")?;
            let timeout = a_int(a, "timeout").unwrap_or(120).clamp(5, 600) as u64;
            let mut c = if cfg!(windows) {
                let mut c = sys::command("powershell.exe");
                // no -ExecutionPolicy Bypass: antivirus heuristics read that flag as malware tooling, and
                // inline -Command doesn't need it (policy only gates .ps1 files, which should stay gated)
                c.args(["-NoProfile", "-NonInteractive", "-Command", command]);
                c
            } else {
                let mut c = sys::command("/bin/bash");
                c.args(["-c", command]);
                c
            };
            c.current_dir(&ws).env("GIT_TERMINAL_PROMPT", "0");
            if a_bool(a, "background") {
                return crate::jobs::start(c, command).map(|t| clip(&t, MAX_OUTPUT)).map_err(Fail::Failed);
            }
            // Stop ends the command at once (it used to run on, unseen, until it finished or timed out)
            let o = match crate::turns::current() {
                // the output as it comes, for the Code tab and the chat (capped: a chatty build can print megabytes)
                Some(t) => {
                    let shown = std::sync::atomic::AtomicUsize::new(0);
                    let tell = |text: &str| {
                        let before = shown.fetch_add(text.len(), std::sync::atomic::Ordering::Relaxed);
                        if before < LIVE_OUTPUT_MAX {
                            let text: String = text.chars().take(LIVE_OUTPUT_MAX - before).collect();
                            t.emit(json!({"type": "cmd_output", "text": text, "cut": before + text.len() >= LIVE_OUTPUT_MAX}));
                        }
                    };
                    sys::run_capture_live(c, Duration::from_secs(timeout), &t.cancel, Some(&tell))?
                }
                None => sys::run_capture(c, Duration::from_secs(timeout))?,
            };
            if o.cancelled {
                return Ok(clip(&format!("(stopped: your user pressed Stop, so the command was ended)\n{}", o.stdout.trim()), MAX_OUTPUT));
            }
            let mut out = o.stdout;
            if !o.stderr.trim().is_empty() {
                out.push_str("\n[stderr]\n");
                out.push_str(&o.stderr);
            }
            let head = if o.timed_out {
                format!("(stopped after {timeout}s: it was still running, so it was ended. For a server, watcher or anything \
meant to stay open, or anything that takes minutes, run it with background: true.)")
            } else {
                format!("exit code {}", o.code.unwrap_or(-1))
            };
            let tail = if o.left_running {
                "\n(It started something that is still running in the background, so this is only the output up to the point the command itself finished. \
To start a long-running process and hear how it ends, use background: true.)"
            } else {
                ""
            };
            Ok(clip(&format!("{head}\n{}{tail}", out.trim()), MAX_OUTPUT))
        }
        "git_status" => Ok(gitdrv::status(&ws)?),
        "git_diff" => Ok(clip(&gitdrv::diff(&ws, a_bool(a, "staged"), a_str(a, "path"))?, MAX_OUTPUT)),
        "git_log" => Ok(gitdrv::log(&ws, a_int(a, "count").unwrap_or(15))?),
        "git_commit" => {
            let files: Vec<String> = a.get("files").and_then(Value::as_array).map(|f| f.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            Ok(gitdrv::commit(&ws, &level, need_str(a, "message")?, &files)?)
        }
        "git_branch" => Ok(gitdrv::branch(&ws, &level, need_str(a, "action")?, a_str(a, "name"))?),
        "git_merge" => Ok(gitdrv::merge(&ws, &level, need_str(a, "branch")?)?),
        "git_push" => {
            let remote = if a_str(a, "remote").is_empty() { "origin" } else { a_str(a, "remote") };
            Ok(gitdrv::push(&ws, &level, remote, a_str(a, "branch"))?)
        }
        "todo" => {
            let conv = crate::turns::current().map(|t| t.conversation.clone()).unwrap_or_default();
            let items = todo_items(a);
            if items.is_empty() && a.get("items").is_none() {
                return Ok(todo_text(&crate::conversations::todo(&conv)));
            }
            crate::conversations::set_todo(&conv, &items)?;
            Ok(todo_text(&items))
        }
        "project_notes" => {
            let path = notes_path(&ws);
            let old = std::fs::read_to_string(&path).unwrap_or_default();
            let text = a_str(a, "text").trim();
            let new = match a_str(a, "action") {
                "write" => text.to_string(),
                "append" => if old.trim().is_empty() { text.to_string() } else { format!("{}\n{text}", old.trim_end()) },
                _ => return Ok(if old.trim().is_empty() { "(no notes for this project yet)".into() } else { old }),
            };
            if new.chars().count() > NOTES_MAX {
                return Err(Fail::Failed(format!("The notes would be {} characters; keep them under {NOTES_MAX}: rewrite them shorter with action write.", new.chars().count())));
            }
            crate::paths::write_atomic(&path, &new)?;
            Ok(format!("Saved your notes for this project ({} characters). They are shown to you at the start of every message here.", new.chars().count()))
        }
        "remember" => {
            let text = need_str(a, "text")?;
            if !a_str(a, "title").is_empty() {
                let e = mind_store::add_knowledge(a_str(a, "title"), text, a_str(a, "category"), false, "companion")?;
                return Ok(format!("Saved a note: {}", e["title"].as_str().unwrap_or("")));
            }
            mind_store::add_memory(text, false, false, "companion")?;
            Ok("Remembered.".into())
        }
        "recall" => {
            let hits = mind_store::recall(need_str(a, "query")?, 8, true, &Default::default());
            let lines: Vec<String> = hits
                .iter()
                .map(|h| {
                    let tag = h["title"].as_str().filter(|t| !t.is_empty()).or(h["store"].as_str()).unwrap_or("");
                    format!("- [{tag}] {}", h["text"].as_str().unwrap_or("").chars().take(500).collect::<String>())
                })
                .collect();
            Ok(if lines.is_empty() { "(nothing related)".into() } else { lines.join("\n") })
        }
        _ => Err(Fail::Failed(format!("There's no tool called {name}."))),
    }
}

// ---------------------------------------------------------------- gates (what the approval card says)
fn unified(old: &str, new: &str, path: &str, ctx_lines: usize) -> String {
    similar::TextDiff::from_lines(old, new).unified_diff().context_radius(ctx_lines).header(path, path).to_string()
}

/// The protected pattern (Settings -> Work rules) a workspace path falls under, if any. A pattern matches the
/// path from the workspace root or the file's name; a folder ("assets" or "assets/") covers everything in it.
pub fn protected_by(st: &Value, ws: &str, p: &Path) -> Option<String> {
    let rel = rel_of(ws, p);
    let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    crate::persona::protected_patterns(st).into_iter().find(|pat| {
        let pat_t = pat.trim_start_matches("./").trim_end_matches('/');
        fnmatch(&rel, pat_t) || fnmatch(&base, pat_t) || fnmatch(&rel, &format!("{pat_t}/*"))
    })
}

fn refuse_protected(ctx: &Ctx, p: &Path, rel: &str) -> Result<(), Fail> {
    match protected_by(&ctx.settings, &ctx.workspace, p) {
        Some(pat) => Err(Fail::Refused(format!("{rel} is protected by your user (matches \"{pat}\" in Settings -> Work rules). Don't change it; tell them what you'd have done."))),
        None => Ok(()),
    }
}

fn gate(name: &str, a: &Value, ctx: &Ctx) -> Result<(String, String, String, bool, String), Fail> {
    let ws = &ctx.workspace;
    let level = ctx.settings["git_level"].as_str().unwrap_or("none");
    let git_gate = |required: &str, summary: String| {
        let refuse = if level_rank(level) < level_rank(required) {
            format!("Refused: that needs git level '{required}' and it's set to '{level}'.")
        } else {
            String::new()
        };
        Ok((summary, a_str(a, "message").to_string(), String::new(), false, refuse))
    };
    match name {
        "read_file" | "list_dir" | "glob" | "search" | "delete_file" => {
            let verb = if name == "delete_file" { "delete" } else { "read" };
            let p = resolve(ws, a_str(a, "path"), verb != "read")?;
            if verb == "delete" {
                refuse_protected(ctx, &p, a_str(a, "path"))?;
            }
            Ok((format!("{verb} {}", a_str(a, "path")), String::new(), a_str(a, "path").to_string(), false, String::new()))
        }
        "write_file" => {
            let rel = need_str(a, "path")?;
            let p = resolve(ws, rel, true)?;
            refuse_protected(ctx, &p, rel)?;
            let old = std::fs::read_to_string(&p).unwrap_or_default();
            Ok((format!("write {rel}"), unified(&old, a_str(a, "content"), rel, 2), rel.to_string(), false, String::new()))
        }
        "edit_file" => {
            let rel = need_str(a, "path")?;
            let p = resolve(ws, rel, true)?;
            refuse_protected(ctx, &p, rel)?;
            Ok((format!("edit {rel}"), unified(a_str(a, "old_text"), a_str(a, "new_text"), rel, 1), rel.to_string(), false, String::new()))
        }
        "run_command" => {
            let cmd = need_str(a, "command")?;
            let refuse = match approvals::git_allowed(cmd, level) {
                Ok(()) => String::new(),
                Err(why) => format!("Refused: {why}. Your user can change the git level in Settings -> Git."),
            };
            let verb = if a_bool(a, "background") { "run in background" } else { "run" };
            Ok((format!("{verb}: {}", cmd.chars().take(200).collect::<String>()), cmd.to_string(), cmd.to_string(), approvals::is_dangerous(cmd), refuse))
        }
        "screenshot" => {
            let target = a_str(a, "target");
            let url = shots::target_url(ws, target).map_err(|r| Fail::Refused(r.0))?;
            let mut detail = format!("Opens {url} in a hidden browser window and takes a picture. The page can run its own scripts, but cannot reach the internet from there.");
            let steps = actions_of(a);
            if !steps.is_empty() {
                detail.push_str("\nFirst:\n");
                detail.push_str(&steps.iter().take(shots::MAX_ACTIONS).map(|s| format!("- {}", shots::describe_action(s))).collect::<Vec<_>>().join("\n"));
            }
            Ok((format!("screenshot {target}"), detail, target.to_string(), false, String::new()))
        }
        "browser_page" => {
            let conv = ctx.conversation.clone();
            if conv.is_empty() {
                return Err(Fail::Refused("this turn has no conversation id, so there is no browser pane to drive.".into()));
            }
            let target = a_str(a, "url");
            let detail = if target.is_empty() {
                "Drives the live browser page of this conversation (the Browser tab) -- the same page your user can see and click.".to_string()
            } else {
                // localhost and workspace files are always allowed; non-localhost web addresses need approval
                match crate::browser::check_url(ws, target) {
                    Ok((url, needs_approval)) => {
                        if needs_approval {
                            format!("Opens {url} in this conversation's live browser pane -- your user sees it too. This is an external site; your user will be asked to approve it.")
                        } else {
                            format!("Opens {url} in this conversation's live browser pane -- your user sees it too.")
                        }
                    }
                    Err(e) => return Err(Fail::Refused(e)),
                }
            };
            let steps = actions_of(a);
            let mut all = detail.clone();
            if !steps.is_empty() {
                all.push_str("\nFirst:\n");
                all.push_str(&steps.iter().take(shots::MAX_ACTIONS).map(|s| format!("- {}", shots::describe_action(s))).collect::<Vec<_>>().join("\n"));
            }
            let dangerous = !target.is_empty() && matches!(crate::browser::check_url(ws, target), Ok((_, true)));
            Ok((format!("browser pane{}", if target.is_empty() { String::new() } else { format!(": {target}") }), all, target.to_string(), dangerous, String::new()))
        }
        "git_commit" => git_gate("commit", format!("commit: {}", a_str(a, "message").chars().take(120).collect::<String>())),
        "git_branch" => git_gate(if a_str(a, "action") == "list" { "none" } else { "branch" }, format!("branch {} {}", a_str(a, "action"), a_str(a, "name"))),
        "git_merge" => git_gate("branch", format!("merge {}", a_str(a, "branch"))),
        "git_push" => git_gate("full", format!("push to {}", if a_str(a, "remote").is_empty() { "origin" } else { a_str(a, "remote") })),
        "git_status" => Ok(("git status".into(), String::new(), String::new(), false, String::new())),
        "git_diff" => Ok(("git diff".into(), String::new(), String::new(), false, String::new())),
        "git_log" => Ok(("git log".into(), String::new(), String::new(), false, String::new())),
        "read_upload" => Ok((format!("read attachment {}", a_str(a, "id")), String::new(), String::new(), false, String::new())),
        "remember" => {
            let what = if a_str(a, "title").is_empty() { a_str(a, "text").chars().take(80).collect() } else { a_str(a, "title").to_string() };
            Ok((format!("remember: {what}"), String::new(), String::new(), false, String::new()))
        }
        "web_search" => {
            let q = need_str(a, "query")?.trim();
            // never send a stored key or a secret memory to a search engine
            match crate::guard::check(q) {
                Ok(clean) if clean == q => {}
                _ => return Err(Fail::Refused("that search contains something secret (a key or a secret memory), so it wasn't sent.".into())),
            }
            Ok((format!("search the web: {}", q.chars().take(120).collect::<String>()), format!("Sends this search to DuckDuckGo: {q}"), String::new(), false, String::new()))
        }
        "read_page" => {
            let url = need_str(a, "url")?.trim();
            match crate::guard::check(url) {
                Ok(clean) if clean == url => {}
                _ => return Err(Fail::Refused("that address contains something secret (a key or a secret memory), so it wasn't opened.".into())),
            }
            crate::websearch::check_url(url).map_err(Fail::Refused)?;
            Ok((format!("read {}", url.chars().take(150).collect::<String>()), format!("Downloads this page and reads its text: {url}"), String::new(), false, String::new()))
        }
        "system_stats" => {
            let secs = a_int(a, "seconds").unwrap_or(60).clamp(5, 300);
            Ok((format!("check this PC's resource use (last {secs} s)"),
                "Reads how busy this PC's processor, memory, graphics card, video memory and disk are, and which programs \
(by name) are using them, as on the System tab. The program names and numbers go to the model.".into(),
                String::new(), false, String::new()))
        }
        "todo" => {
            let items = todo_items(a);
            let done = items.iter().filter(|i| i["status"] == "done").count();
            let summary = if a.get("items").is_none() { "read the to-do list".to_string() } else { format!("to-do list: {done}/{} done", items.len()) };
            Ok((summary, String::new(), String::new(), false, String::new()))
        }
        "project_notes" => {
            let verb = match a_str(a, "action") { "write" => "rewrite", "append" => "add to", _ => "read" };
            Ok((format!("{verb} project notes"), a_str(a, "text").to_string(), String::new(), false, String::new()))
        }
        "recall" => Ok((format!("recall {}", a_str(a, "query").chars().take(60).collect::<String>()), String::new(), String::new(), false, String::new())),
        _ => Err(Fail::Failed(format!("There's no tool called {name}."))),
    }
}

/// What the tool row in the chat says (the gate's summary), or the tool's name when the gate would refuse.
pub fn summary(name: &str, a: &Value, ctx: &Ctx) -> String {
    if crate::mcp::is_mcp(name) {
        return crate::mcp::gate(name, a, &ctx.settings).map(|g| g.0).unwrap_or_else(|_| name.to_string());
    }
    crate::tool_trait::registry()
        .get(name)
        .and_then(|t| t.gate(a, ctx).ok())
        .map(|g| g.0)
        .unwrap_or_else(|| name.to_string())
}

/// A tool in another program (MCP): the same approvals as the built-in tools, then the server runs it.
fn call_mcp(name: &str, args: &Value, ctx: &mut Ctx) -> (bool, String) {
    let (summary, detail, key, refuse) = match crate::mcp::gate(name, args, &ctx.settings) {
        Ok(g) => g,
        Err(e) => return (false, format!("Failed: {e}")),
    };
    if let Err(Refused(r)) = MANAGER.check(&Gate { tool: name, summary, detail, key, dangerous: false, refuse }) {
        return (false, format!("Not done: {r}"));
    }
    match crate::mcp::call(name, args, &ctx.settings) {
        Ok((text, images)) => {
            ctx.images.extend(images);
            (true, text)
        }
        Err(e) => (false, format!("Failed: {e}")),
    }
}

/// Approve, then run one tool. Returns (ok, text for the model). Never fails.
pub fn call(name: &str, args: &Value, ctx: &mut Ctx) -> (bool, String) {
    if crate::mcp::is_mcp(name) {
        return call_mcp(name, args, ctx);
    }
    let Some(tool) = crate::tool_trait::registry().get(name).cloned() else {
        return (false, format!("There's no tool called {name}."));
    };
    let res = (|| -> Result<String, Fail> {
        let (summary, detail, key, dangerous, refuse) = tool.gate(args, ctx)?;
        MANAGER.check(&Gate { tool: name, summary, detail, key, dangerous, refuse }).map_err(|Refused(r)| Fail::Refused(r))?;
        tool.call(args, ctx)
    })();
    match res {
        Ok(t) => (true, t),
        Err(Fail::Refused(r)) => (false, format!("Not done: {r}")),
        Err(Fail::Failed(f)) => (false, format!("Failed: {f}")),
    }
}

/// A built-in tool: delegates to the same gate/run logic as before, so behaviour is unchanged.
struct BuiltinTool {
    name: &'static str,
}

impl crate::tool_trait::Tool for BuiltinTool {
    fn name(&self) -> &str {
        self.name
    }

    fn schema(&self) -> Value {
        schema(self.name)
    }

    fn gate(&self, args: &Value, ctx: &Ctx) -> Result<(String, String, String, bool, String), Fail> {
        gate(self.name, args, ctx)
    }

    fn call(&self, args: &Value, ctx: &mut Ctx) -> Result<String, Fail> {
        run_tool(self.name, args, ctx)
    }
}

/// Register all built-in tools in the registry. Called once by `tool_trait::registry()`.
pub fn register_builtin_tools(reg: &mut crate::tool_trait::Registry) {
    for name in NAMES {
        reg.register(std::sync::Arc::new(BuiltinTool { name }));
    }
}

pub const NAMES: &[&str] = &[
    "read_file", "read_upload", "screenshot", "browser_page", "list_dir", "glob", "search", "write_file", "edit_file", "delete_file", "run_command",
    "git_status", "git_diff", "git_log", "git_commit", "git_branch", "git_merge", "git_push", "remember", "recall",
    "web_search", "read_page", "system_stats", "todo", "project_notes",
];

fn f(name: &str, desc: &str, props: Value, required: &[&str]) -> Value {
    json!({"type": "function", "function": {"name": name, "description": desc, "parameters": {"type": "object", "properties": props, "required": required}}})
}

pub fn schema(name: &str) -> Value {
    let s = json!({"type": "string"});
    let i = json!({"type": "integer"});
    let b = json!({"type": "boolean"});
    match name {
        "read_file" => f(name, "Read a text file in the workspace, with line numbers. Default reads 800 lines; prefer a narrow start_line/end_line range around what you need, so the result stays in context.", json!({"path": s, "start_line": i, "end_line": i}), &["path"]),
        "read_upload" => f(name, "Read a text file the user attached to the chat, by its id, with line numbers.", json!({"id": s, "start_line": i, "end_line": i}), &["id"]),
        "screenshot" => f(
            name,
            "Open a web page on localhost (e.g. http://localhost:5173/) or an HTML, SVG or image file in the workspace in a hidden browser, \
optionally interact with it, take a screenshot and look at it. Use it to check anything visual you made or changed, and to test that it works: \
click buttons, type into fields, press keys, then see the result. The result also lists script errors, failed requests, the page title and its visible text. \
width/height: viewport in pixels (default 1280x800). wait_ms: let the page settle after loading (default 500). \
full_page: the whole page instead of the first screenful. selector: only this element (CSS selector). \
actions: steps run in order before the picture, each one of {\"action\":\"click\",\"selector\":\"#save\"}, {\"action\":\"hover\",\"selector\":\".menu\"}, \
{\"action\":\"type\",\"selector\":\"input[name=q]\",\"text\":\"hello\"}, {\"action\":\"press\",\"key\":\"Enter\"}, {\"action\":\"scroll\",\"y\":600} or {\"action\":\"scroll\",\"selector\":\"#footer\"}, \
{\"action\":\"wait\",\"ms\":500}, {\"action\":\"eval\",\"js\":\"document.querySelectorAll('.card').length\"} (returns the value, to check the page's state).",
            json!({"target": s, "width": i, "height": i, "wait_ms": i, "full_page": b, "selector": s,
                   "actions": {"type": "array", "items": {"type": "object", "properties": {
                       "action": {"type": "string", "enum": ["click", "hover", "type", "press", "scroll", "wait", "eval"]},
                       "selector": s, "text": s, "key": s, "y": i, "ms": i, "js": s}, "required": ["action"]}}}),
            &["target"],
        ),
        "browser_page" => f(
            name,
            "Drive the live browser page of this conversation -- the Browser tab, the same page your user can see and click. \
  Use it to test what you built: open it, click things, type into fields, then read the result. The page keeps working between \
  calls (its cookies and what you typed stay), and your user may be looking at it at the same time -- if they are clicking, \
  your calls wait for them to finish. url: open or navigate to this page (localhost or a workspace file). tab: drive a specific tab when the conversation has several (a url fragment that identifies it). new_tab: true opens the url in a fresh tab instead of navigating the current one. \
  steps: run in order, each {\"action\":\"click\",\"selector\":\"#save\"}, {\"action\":\"hover\",\"selector\":\".menu\"}, \
  {\"action\":\"type\",\"selector\":\"input[name=q]\",\"text\":\"hello\"}, {\"action\":\"press\",\"key\":\"Enter\"}, {\"action\":\"scroll\",\"y\":600}, \
  {\"action\":\"wait\",\"ms\":500}, {\"action\":\"eval\",\"js\":\"document.title\"}. \
  The result says what each step did and what the page shows now. For a one-off check of a page nobody else is using, screenshot is cheaper.",
            json!({"url": s, "tab": s, "new_tab": b, "steps": {"type": "array", "items": {"type": "object", "properties": {
                "action": {"type": "string", "enum": ["click", "hover", "type", "press", "scroll", "wait", "eval"]},
                "selector": s, "text": s, "key": s, "y": i, "ms": i, "js": s}, "required": ["action"]}}}),
            &[],
        ),
        "list_dir" => f(name, "List a folder in the workspace.", json!({"path": s}), &[]),
        "glob" => f(name, "Find files by glob pattern, e.g. **/*.py or *.md.", json!({"pattern": s, "path": s}), &["pattern"]),
        "search" => f(name, "Search file contents with a regex (like ripgrep). path: a folder (default the workspace) or one file -- a single file \
is searched whatever its size, so use this for big logs instead of printing them with commands. glob filters file names in a folder (e.g. *.cpp). \
max_results: matching lines shown (default 100, max 500); the result says how many more there were. context: lines shown before and after each \
match (0-5).", json!({"pattern": s, "path": s, "glob": s, "case_sensitive": b, "max_results": i, "context": i}), &["pattern"]),
        "write_file" => f(name, "Create or overwrite a file with the full content given.", json!({"path": s, "content": s}), &["path", "content"]),
        "edit_file" => f(name, "Replace exact text in a file. old_text must match exactly (read the file first).", json!({"path": s, "old_text": s, "new_text": s, "replace_all": b}), &["path", "old_text", "new_text"]),
        "delete_file" => f(name, "Delete one file in the workspace.", json!({"path": s}), &["path"]),
        "run_command" => f(name, &format!("Run a shell command in the workspace (PowerShell on Windows). Use for tests, builds and project scripts. timeout in seconds (default 120, max 600). \
For a build, a test run or anything else that takes more than about 20 seconds, set background: true and keep working on \
something else meanwhile: it returns at once with a job number, and you get a note with its exit code and last lines when it finishes \
(the job tool waits for one, shows more output or stops it). Use background: true too for anything meant to keep running (a dev server, \
a watcher, an app). Don't use Start-Process or & for that.{}", pi_admin_note()), json!({"command": s, "timeout": i, "background": b}), &["command"]),
        "git_status" => f(name, "Show git status.", json!({}), &[]),
        "git_diff" => f(name, "Show the git diff (staged=true for the staged diff).", json!({"staged": b, "path": s}), &[]),
        "git_log" => f(name, "Show recent commits.", json!({"count": i}), &[]),
        "git_commit" => f(name, "Stage and commit. files: only these paths (default: everything changed).", json!({"message": s, "files": {"type": "array", "items": s}}), &["message"]),
        "git_branch" => f(name, "List, create (and switch to) or switch branches.", json!({"action": {"type": "string", "enum": ["list", "create", "switch"]}, "name": s}), &["action"]),
        "git_merge" => f(name, "Merge a branch into the current one (backs out on conflicts).", json!({"branch": s}), &["branch"]),
        "git_push" => f(name, "Push the current branch (never forced).", json!({"remote": s, "branch": s}), &[]),
        "remember" => f(name, "Save something worth keeping: a short fact (text), or a titled note (title + text).", json!({"text": s, "title": s, "category": s}), &["text"]),
        "recall" => f(name, "Search your memories and notes.", json!({"query": s}), &["query"]),
        "todo" => f(
            name,
            "Your to-do list for the task in this conversation; it is kept between messages and shown to you at the start of each one. \
For anything with more than two steps, write the steps first, then keep it current: mark one item in_progress while you work on it and \
done as soon as it is finished (checked, not just written). Send the whole list each time. Call it with no items to read it.",
            json!({"items": {"type": "array", "items": {"type": "object", "properties": {"text": s, "status": {"type": "string", "enum": ["pending", "in_progress", "done"]}}, "required": ["text", "status"]}}}),
            &[],
        ),
        "project_notes" => f(
            name,
            "Your own notes on this workspace, kept between conversations and shown to you at the start of every message here: how the \
project is laid out, where things live (key files, logs, assets), how to build, run and test it, and pitfalls you have hit. Add to them when \
you learn something you would otherwise have to look up again; keep them short and current (rewrite with action write when they get stale). \
Not for task progress (that's todo). action: read, append or write.",
            json!({"action": {"type": "string", "enum": ["read", "append", "write"]}, "text": s}),
            &["action"],
        ),
        "system_stats" => f(
            name,
            "See how this PC is doing right now, as the System tab shows it: processor, memory, graphics card, video memory and disk use, \
each now, on average and at its peak over the last `seconds` (default 60, 5 to 300), with the programs using the most of each, and free space per drive. \
Use it when your user asks why the PC or a program is slow, what is using memory or the graphics card, or whether there is room to run something.",
            json!({"seconds": i}),
            &[],
        ),
        "web_search" => f(
            name,
            "Search the web (DuckDuckGo) for current information: documentation, error messages, library versions, APIs. Returns titles, links and short snippets. Write a short, specific query, as you would type it into a search engine. Never put code, file contents, keys or anything private in the query. count: how many results (default 8, max 15).",
            json!({"query": s, "count": i}),
            &["query"],
        ),
        "read_page" => f(
            name,
            "Read a web page (any public http/https address, e.g. a result from web_search) as plain text: headings, \
paragraphs, lists, tables and code blocks, without menus or scripts. Long pages come in parts of about 12,000 characters; \
the result says which start= to pass to read on. Read only as much as you need. Not for localhost (use screenshot).",
            json!({"url": s, "start": i}),
            &["url"],
        ),
        _ => Value::Null,
    }
}

/// Schemas for the given tool names, in the order given. Kept for callers that need a subset.
#[allow(dead_code)]
pub fn schemas(names: &[&str]) -> Vec<Value> {
    names.iter().filter_map(|n| crate::tool_trait::registry().get(n)).map(|t| t.schema()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing() {
        assert!(fnmatch("src/main.rs", "*.rs"));
        assert!(fnmatch("src/a/b.py", "**/*.py"));
        assert!(!fnmatch("main.rs", "*.py"));
        assert!(fnmatch("a1.txt", "a[0-9].txt"));
    }

    #[test]
    fn protected_files_are_refused() {
        let dir = std::env::temp_dir().join(format!("ln-ws-{}", sys::hex_id(6)));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("keep.txt"), "x").unwrap();
        let ws = dir.to_string_lossy().to_string();
        let st = json!({"work": {"protected": [".env", "assets/", "*.lock"]}});
        let mut ctx = Ctx { workspace: ws.clone(), settings: st.clone(), images: vec![], conversation: String::new() };
        assert!(protected_by(&st, &ws, &dir.join("assets/a/b.png")).is_some());
        assert!(protected_by(&st, &ws, &dir.join("sub/Cargo.lock")).is_some());
        assert!(protected_by(&st, &ws, &dir.join(".env")).is_some());
        assert!(protected_by(&st, &ws, &dir.join("src/main.rs")).is_none());
        let (ok, msg) = call("write_file", &json!({"path": "assets/x.txt", "content": "no"}), &mut ctx);
        assert!(!ok && msg.contains("protected"), "{msg}");
        assert!(!dir.join("assets/x.txt").exists());
        let (ok, _) = call("read_file", &json!({"path": "keep.txt"}), &mut ctx);
        assert!(ok, "reading is still fine");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn edits_match_crlf_files_and_keep_their_line_endings() {
        let file = "fn a() {\r\n    let x = 1;\r\n}\r\n";
        let (out, n, _) = apply_edit(file, "    let x = 1;\n}", "    let x = 2;\n    x\n}", false).unwrap();
        assert_eq!(n, 1);
        assert_eq!(out, "fn a() {\r\n    let x = 2;\r\n    x\r\n}\r\n");
        // LF files are untouched by the CRLF handling
        let (out, ..) = apply_edit("a\nb\n", "b", "c", false).unwrap();
        assert_eq!(out, "a\nc\n");
    }

    #[test]
    fn edits_forgive_trailing_spaces_only_when_unambiguous() {
        let file = "x = 1   \ny = 2\nz = 3\n";
        let (out, ..) = apply_edit(file, "x = 1\ny = 2", "x = 10\ny = 20", false).unwrap();
        assert_eq!(out, "x = 10\ny = 20\nz = 3\n");
        assert!(apply_edit("a \nb\na \nb\n", "a\nb", "c", false).unwrap_err().contains("2 times"));
        assert!(apply_edit("a\n", "q", "c", false).unwrap_err().contains("wasn't found"));
        assert!(apply_edit("a\na\n", "a", "c", false).unwrap_err().contains("appears 2 times"));
    }

    #[test]
    fn edits_forgive_one_shift_of_the_whole_block() {
        let file = "mod a {\n    fn f() {\n        one();\n\n        two();\n    }\n}\n";
        // the model left the outer indentation off
        let (out, n, note) = apply_edit(file, "fn f() {\n    one();\n\n    two();\n}", "fn f() {\n    one();\n\n    three();\n}", false).unwrap();
        assert_eq!((out.as_str(), n), ("mod a {\n    fn f() {\n        one();\n\n        three();\n    }\n}\n", 1));
        assert!(note.unwrap().contains("lines 2-6"));
        // ...or put too much on, in a CRLF file
        let (out, ..) = apply_edit("a:\r\n  b\r\n  c\r\n", "    b\n    c", "    b\n    d", false).unwrap();
        assert_eq!(out, "a:\r\n  b\r\n  d\r\n");
        // not when it fits two places, when lines moved by different amounts, or when new_text can't be moved back
        assert!(apply_edit("{\n  x;\n  y;\n}\n{\n    x;\n    y;\n}\n", "x;\ny;", "z;", false).unwrap_err().contains("more than one place"));
        assert!(apply_edit("  if a {\n    b\n  }\n", "if a {\nb\n}", "c", false).is_err());
        assert!(apply_edit("b\nc\n", "  b\n  c", "  b\nd", false).is_err());
        // tabs are not spaces
        assert!(apply_edit("\tx = 1\n\ty = 2\n", "    x = 1\n    y = 2", "    x = 3", false).is_err());
    }

    #[test]
    fn a_missed_edit_shows_the_closest_lines() {
        let file: String = (1..=300).map(|i| if i == 120 { "    let total = price * count;\n    return total + shipping;\n".into() } else { format!("// line {i}\n") }).collect();
        let e = apply_edit(&file, "let total = price * qty;\nreturn total + shipping;", "x", false).unwrap_err();
        assert!(e.contains("  120      let total = price * count;\n  121      return total + shipping;"), "{e}");
        let e = apply_edit(&file, "SELECT name FROM users", "x", false).unwrap_err();
        assert!(e.contains("Nothing in the file is close"), "{e}");
    }

    #[test]
    fn long_results_fit_the_window_and_say_how_to_read_on() {
        let lines: Vec<String> = (1..=2000).map(|i| format!("let value_{i} = {i};")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let whole = numbered(&lines, &json!({"start_line": 101}));
        let cut = fit("read_file", &json!({"start_line": 101}), &whole, 3000);
        assert!(cut.chars().count() <= 3000);
        let next: usize = cut.rsplit("start_line=").next().unwrap().split(';').next().unwrap().parse().unwrap();
        assert!(cut.contains(&format!("showed lines 101-{} of 2000", next - 1)), "{cut}");
        assert!(cut.contains(&format!("value_{} ", next - 1)) && !cut.contains(&format!("value_{next} ")), "nothing is lost between the parts");
        assert!(numbered(&lines, &json!({"start_line": next})).starts_with(&format!("{next:>5}  let value_{next} ")));
        assert_eq!(fit("read_file", &json!({}), "short", 3000), "short");
        // one endless line (minified code)
        let long = "x".repeat(50_000);
        let cut = fit("read_file", &json!({}), &numbered(&[&long], &json!({})), 3000);
        assert!(cut.chars().count() <= 3000 && cut.contains("Use search"), "{cut}");
        // a command keeps both ends, a search its start, a page reads on from the right character
        let out = fit("run_command", &json!({}), &format!("start{}error: boom", "y".repeat(9000)), 2000);
        assert!(out.starts_with("start") && out.ends_with("error: boom") && out.chars().count() <= 2000);
        let out = fit("search", &json!({}), &(0..900).map(|i| format!("a.rs:{i}: hit")).collect::<Vec<_>>().join("\n"), 2000);
        assert!(out.starts_with("a.rs:0") && out.contains("Narrow the path") && out.chars().count() <= 2000);
        let page = crate::websearch::Page { url: "https://x.test/".into(), title: String::new(), text: (0..9000).map(|i| char::from(b'a' + (i % 26) as u8)).collect() };
        let out = fit("read_page", &json!({"start": 100}), &crate::websearch::format_page(&page, 100), 2000);
        let next: usize = out.rsplit("start=").next().unwrap().split(' ').next().unwrap().parse().unwrap();
        assert_eq!(out.split(".\n\n").nth(1).unwrap().split("\n\n[").next().unwrap().len(), next - 100);
    }

    #[test]
    fn screenshots_take_file_urls_inside_the_workspace() {
        let dir = std::env::temp_dir().join(format!("ln-shot-{}", sys::hex_id(6)));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<p>hi</p>").unwrap();
        let ws = dir.to_string_lossy().to_string();
        let url = url::Url::from_file_path(dir.join("index.html")).unwrap().to_string();
        assert!(shots::target_url(&ws, &url).is_ok(), "{url}");
        let outside = url::Url::from_file_path(std::env::temp_dir().join("elsewhere.html")).unwrap().to_string();
        assert!(shots::target_url(&ws, &outside).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn search_reads_one_big_file_with_limits_and_context() {
        let dir = std::env::temp_dir().join(format!("ln-search-{}", sys::hex_id(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let mut log = String::new();
        for i in 0..200_000 {
            log.push_str(&format!("[{i}] LogTemp: tick\n"));
            if i % 1000 == 0 {
                log.push_str(&format!("Blueprint Runtime Error: Accessed None trying to read HUD (step {i})\n"));
            }
        }
        std::fs::write(dir.join("big.log"), &log).unwrap();
        std::fs::write(dir.join("latin.txt"), b"caf\xe9 Blueprint Runtime Error\n").unwrap();
        assert!(log.len() > 4_000_000);
        let ws = dir.to_string_lossy().to_string();
        let mut ctx = Ctx { workspace: ws.clone(), settings: json!({}), images: vec![], conversation: String::new() };
        let (ok, out) = call("search", &json!({"pattern": "Runtime Error", "path": "big.log", "max_results": 5, "context": 1}), &mut ctx);
        assert!(ok, "{out}");
        assert_eq!(out.matches("big.log:").count(), 5, "{out}");
        assert!(out.contains("200 matches") && out.contains("showed the first 5"), "{out}");
        assert!(out.contains("big.log-") && out.contains("LogTemp"), "context lines: {out}");
        // a folder search skips nothing readable: a Latin-1 file is still searched
        let (_, out) = call("search", &json!({"pattern": "Runtime Error", "glob": "*.txt"}), &mut ctx);
        assert!(out.contains("latin.txt:1:"), "{out}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn todo_items_are_cleaned_up() {
        let items = todo_items(&json!({"items": "[{\"content\": \"build it\", \"status\": \"completed\"}, {\"text\": \"test it\", \"status\": \"doing\"}, {\"text\": \" \"}]"}));
        assert_eq!(items, vec![json!({"text": "build it", "status": "done"}), json!({"text": "test it", "status": "in_progress"})]);
        assert_eq!(todo_text(&items), "[x] build it\n[>] test it");
    }

    #[test]
    fn project_notes_belong_to_their_folder() {
        if cfg!(windows) {
            assert_eq!(notes_path("C:\\Work\\Game"), notes_path("c:\\work\\game\\"));
            assert_ne!(notes_path("C:\\Work\\Game"), notes_path("C:\\Work\\Game2"));
        } else {
            assert_eq!(notes_path("/work/game"), notes_path("/work/./game/"));
            assert_ne!(notes_path("/work/Game"), notes_path("/work/game"));
            assert_ne!(notes_path("/work/game"), notes_path("/work/game2"));
        }
    }

    #[test]
    fn paths_stay_inside_the_workspace() {
        let dir = std::env::temp_dir().join(format!("ln-ws-{}", sys::hex_id(6)));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let ws = dir.to_string_lossy().to_string();
        assert!(resolve(&ws, "src/x.rs", true).is_ok());
        assert!(matches!(resolve(&ws, "../outside.txt", false), Err(PathErr::Refused(_))));
        assert!(matches!(resolve(&ws, ".git/config", true), Err(PathErr::Refused(_))));
        assert!(resolve(&ws, ".git/config", false).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}

