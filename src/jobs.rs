//! Background jobs for the coding agent: `run_command` with `background: true` starts a command and returns at once,
//! so the agent can keep working while a build, a test run or a server goes on. When a job ends, the agent loop tells
//! the model before its next step (`finished_notes`), with the exit code and the last lines, so a small model doesn't
//! have to remember to look. The `job` tool reads more output, waits for one, or stops it.
//!
//! Jobs belong to the turn that started them: notes go to that turn, and at its end the ones still running are left
//! running (a dev server is meant to) but no longer reported. Their process ids also let the approval gate tell a
//! page this app started (a dev server on a port) from anything else on the computer (`owns_port`).

use crate::sys;
use crate::tool_trait::{Tool, ToolError};
use crate::tools::Ctx;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Child;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const NAME: &str = "job";

/// How long a new job is watched before the call returns: a command that ends this quickly comes back like a normal one.
const PEEK: Duration = Duration::from_secs(6);
/// Lines of output a finish note carries.
const NOTE_LINES: usize = 30;
/// Characters a finish note carries at most.
const NOTE_CHARS: usize = 3000;

struct Job {
    id: u32,
    command: String,
    log: PathBuf,
    child: Child,
    started: Instant,
    /// The turn that started it ("" outside a turn).
    turn: String,
    /// (exit code, how long it ran) once it has ended.
    ended: Option<(i32, Duration)>,
    /// The model has been told how it ended (a note, `job output` / `wait` / `stop`).
    told: bool,
    /// Reminded once, when the model was about to finish while it still ran.
    reminded: bool,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static NEXT: Mutex<u32> = Mutex::new(1);

fn jobs() -> std::sync::MutexGuard<'static, Vec<Job>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner())
}

fn turn_id() -> String {
    crate::turns::current().map(|t| t.id.clone()).unwrap_or_default()
}

/// Notes which jobs have ended since the last look.
fn reap(all: &mut [Job]) {
    for j in all.iter_mut().filter(|j| j.ended.is_none()) {
        if let Ok(Some(st)) = j.child.try_wait() {
            j.ended = Some((st.code().unwrap_or(-1), j.started.elapsed()));
        }
    }
}

fn read_log(j: &Job) -> String {
    String::from_utf8_lossy(&std::fs::read(&j.log).unwrap_or_default()).replace("\r\n", "\n")
}

/// The last `n` lines of a text, with how many came before them.
pub(crate) fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    if lines.len() <= n {
        return lines.join("\n");
    }
    format!("({} earlier lines not shown)\n{}", lines.len() - n, lines[lines.len() - n..].join("\n"))
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let skip = s.chars().count() - max;
    format!("...{}", s.chars().skip(skip).collect::<String>())
}

fn secs(d: Duration) -> String {
    let s = d.as_secs();
    if s < 90 { format!("{s}s") } else { format!("{}m {}s", s / 60, s % 60) }
}

fn state(j: &Job) -> String {
    match j.ended {
        Some((code, took)) => format!("finished, exit code {code}, after {}", secs(took)),
        None => format!("running for {}", secs(j.started.elapsed())),
    }
}

/// Starts a command as a job. If it ends within a few seconds the result is the same as a normal run; otherwise it
/// says the job's number and that a note will come when it ends.
pub fn start(c: std::process::Command, command: &str) -> Result<String, String> {
    let id = {
        let mut n = NEXT.lock().unwrap_or_else(|e| e.into_inner());
        let id = *n;
        *n += 1;
        id
    };
    let log = crate::paths::data_dir().join("background").join(format!("job-{id}-{}.log", sys::hex_id(4)));
    let mut child = sys::spawn_logged(c, &log).map_err(|e| format!("couldn't start it: {e}"))?;
    let started = Instant::now();
    let exited = loop {
        if let Ok(Some(st)) = child.try_wait() {
            break Some(st.code().unwrap_or(-1));
        }
        if started.elapsed() > PEEK || crate::turns::current().is_some_and(|t| t.cancel.load(std::sync::atomic::Ordering::Relaxed)) {
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let out = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).trim().to_string();
    if let Some(code) = exited {
        let _ = std::fs::remove_file(&log);
        return Ok(format!("exit code {code} (it finished within {}s, so it didn't need the background)\n{out}", started.elapsed().as_secs()));
    }
    let pid = child.id();
    jobs().push(Job { id, command: command.to_string(), log, child, started, turn: turn_id(), ended: None, told: false, reminded: false });
    Ok(format!(
        "Started as job {id} (process id {pid}); it runs in the background, so keep working on something else. You'll get a note \
with its exit code and last lines when it finishes. If you need its result before you can go on, use job wait {id}; \
job output {id} shows what it has printed so far; job stop {id} ends it.\nOutput so far (first {}s):\n{}",
        PEEK.as_secs(),
        if out.is_empty() { "(nothing yet)".to_string() } else { clip(&tail(&out, 40), NOTE_CHARS) }
    ))
}

/// One note per job of this turn that has ended since the model last heard about it.
pub fn finished_notes() -> Vec<String> {
    let turn = turn_id();
    let mut all = jobs();
    reap(&mut all);
    let mut notes = Vec::new();
    for j in all.iter_mut().filter(|j| j.turn == turn && j.ended.is_some() && !j.told) {
        j.told = true;
        notes.push(finish_text(j));
    }
    notes
}

fn finish_text(j: &Job) -> String {
    let (code, took) = j.ended.unwrap_or((-1, j.started.elapsed()));
    let out = read_log(j);
    let last = if out.trim().is_empty() { "(it printed nothing)".to_string() } else { clip(&tail(&out, NOTE_LINES), NOTE_CHARS) };
    format!("[Lumilite: job {} finished: `{}`, exit code {code} after {}. Last lines:\n{last}]", j.id, short(&j.command), secs(took))
}

fn short(cmd: &str) -> String {
    let one: String = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 120 { format!("{}...", one.chars().take(117).collect::<String>()) } else { one }
}

/// When the model is about to end its turn: the jobs of this turn still running that it hasn't been reminded of
/// (once each). A server is meant to keep running, so the reminder says finishing is fine then.
pub fn still_running_note() -> Option<String> {
    let turn = turn_id();
    let mut all = jobs();
    reap(&mut all);
    let open: Vec<String> = all
        .iter_mut()
        .filter(|j| j.turn == turn && j.ended.is_none() && !j.reminded)
        .map(|j| {
            j.reminded = true;
            format!("job {} (`{}`, {})", j.id, short(&j.command), state(j))
        })
        .collect();
    if open.is_empty() {
        return None;
    }
    Some(format!(
        "[Lumilite: still running: {}. If you need the result (a build or a test run), use job wait before you finish. If it's \
meant to keep running (a dev server, a watcher), finishing is fine: it keeps running. If it's no longer needed, job stop it.]",
        open.join("; ")
    ))
}

/// At the end of a turn: what it started and still runs stays running, but its notes stop; what ended is forgotten.
pub fn end_turn(turn: &str) {
    let mut all = jobs();
    reap(&mut all);
    all.retain_mut(|j| {
        if j.turn != turn {
            return true;
        }
        if j.ended.is_some() {
            let _ = std::fs::remove_file(&j.log);
            return false;
        }
        j.turn = String::new(); // no turn hears about it now
        true
    });
}

/// The process ids of jobs still running (the roots a port's owner is traced back to).
fn running_pids() -> Vec<u32> {
    let mut all = jobs();
    reap(&mut all);
    all.iter().filter(|j| j.ended.is_none()).map(|j| j.child.id()).collect()
}

/// Whether the program listening on this port on this computer was started by one of this app's jobs (the job itself
/// or something it started).
pub fn owns_port(port: u16) -> bool {
    let roots = running_pids();
    if roots.is_empty() {
        return false;
    }
    let Some(owner) = sys::listening_pid(port) else { return false };
    let parents = sys::parent_map();
    descends(owner, &roots, &parents)
}

/// Whether `pid` is one of `roots` or started (at any depth) by one of them.
pub(crate) fn descends(pid: u32, roots: &[u32], parents: &std::collections::HashMap<u32, u32>) -> bool {
    let mut p = pid;
    for _ in 0..64 {
        if roots.contains(&p) {
            return true;
        }
        match parents.get(&p) {
            Some(&up) if up != 0 && up != p => p = up,
            _ => return false,
        }
    }
    false
}

/// A screenshot target this app is working on: a file in the workspace (the gate has checked it's inside), or a
/// localhost page served by a program one of its jobs started.
pub fn owns_screenshot_target(target: &str) -> bool {
    let t = target.trim();
    let low = t.to_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        let Ok(u) = url::Url::parse(t) else { return false };
        let host = u.host_str().unwrap_or("").trim_matches(['[', ']']).to_lowercase();
        if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
            return false;
        }
        return u.port_or_known_default().is_some_and(owns_port);
    }
    !t.is_empty() && !low.contains("://")
}

fn find(all: &mut [Job], id: u32) -> Result<&mut Job, ToolError> {
    let known: Vec<String> = all.iter().map(|j| j.id.to_string()).collect();
    all.iter_mut().find(|j| j.id == id).ok_or_else(|| {
        ToolError::Failed(if known.is_empty() { format!("there's no job {id}: no jobs are running") } else { format!("there's no job {id} (jobs: {})", known.join(", ")) })
    })
}

pub struct JobTool;

impl Tool for JobTool {
    fn name(&self) -> &str {
        NAME
    }

    fn schema(&self) -> Value {
        json!({"type": "function", "function": {"name": NAME, "description":
            "Background jobs started with run_command background: true. action: list (every job and whether it's still running), \
output (what job `id` has printed: the last `lines`, default 60), wait (wait for job `id` to finish, up to `seconds`, default 120, \
max 600, and get its exit code and last lines), stop (end job `id` and everything it started). You get a note on your own when a job \
finishes, so only wait when you can't go on without its result.",
            "parameters": {"type": "object", "properties": {
                "action": {"type": "string", "enum": ["list", "output", "wait", "stop"]},
                "id": {"type": "integer"},
                "lines": {"type": "integer"},
                "seconds": {"type": "integer"}},
                "required": ["action"]}}})
    }

    fn gate(&self, a: &Value, _ctx: &Ctx) -> Result<(String, String, String, bool, String), ToolError> {
        let action = a["action"].as_str().unwrap_or("");
        let id = a["id"].as_i64().map(|i| format!(" {i}")).unwrap_or_default();
        let summary = format!("job {action}{id}");
        Ok((summary.clone(), "Looks at, waits for or stops a command this agent started in the background.".into(), summary, false, String::new()))
    }

    fn call(&self, a: &Value, _ctx: &mut Ctx) -> Result<String, ToolError> {
        let action = a["action"].as_str().unwrap_or("list");
        let id = a.get("id").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().trim_start_matches('#').parse().ok()))).map(|i| i as u32);
        let need = || id.ok_or_else(|| ToolError::Failed(format!("job {action} needs the job's id")));
        match action {
            "list" => {
                let mut all = jobs();
                reap(&mut all);
                if all.is_empty() {
                    return Ok("No background jobs.".into());
                }
                Ok(all.iter().map(|j| format!("job {}: `{}`, {}", j.id, short(&j.command), state(j))).collect::<Vec<_>>().join("\n"))
            }
            "output" => {
                let lines = a["lines"].as_u64().unwrap_or(60).clamp(5, 400) as usize;
                let mut all = jobs();
                reap(&mut all);
                let j = find(&mut all, need()?)?;
                if j.ended.is_some() {
                    j.told = true;
                }
                let out = read_log(j);
                Ok(format!("job {} ({}):\n{}", j.id, state(j), if out.trim().is_empty() { "(nothing printed yet)".to_string() } else { clip(&tail(&out, lines), 12_000) }))
            }
            "wait" => {
                let id = need()?;
                let limit = Duration::from_secs(a["seconds"].as_u64().unwrap_or(120).clamp(1, 600));
                let start = Instant::now();
                let turn = crate::turns::current();
                loop {
                    {
                        let mut all = jobs();
                        reap(&mut all);
                        let j = find(&mut all, id)?;
                        if j.ended.is_some() {
                            j.told = true;
                            return Ok(finish_text(j).trim_start_matches("[Lumilite: ").trim_end_matches(']').to_string());
                        }
                        if start.elapsed() >= limit {
                            let out = read_log(j);
                            return Ok(format!("job {id} is still running after waiting {} ({}). Last lines:\n{}", secs(limit), state(j), clip(&tail(&out, 20), NOTE_CHARS)));
                        }
                    }
                    if turn.as_ref().is_some_and(|t| t.cancel.load(std::sync::atomic::Ordering::Relaxed)) {
                        return Err(ToolError::Failed("stopped: your user pressed Stop (the job keeps running)".into()));
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
            "stop" => {
                let mut all = jobs();
                reap(&mut all);
                let j = find(&mut all, need()?)?;
                if j.ended.is_some() {
                    j.told = true;
                    return Ok(format!("job {} had already finished ({}).", j.id, state(j)));
                }
                sys::kill_tree(&mut j.child);
                let code = j.child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
                j.ended = Some((code, j.started.elapsed()));
                j.told = true;
                let out = read_log(j);
                Ok(format!("Stopped job {} after {}. Last lines:\n{}", j.id, secs(j.started.elapsed()), clip(&tail(&out, 15), NOTE_CHARS)))
            }
            other => Err(ToolError::Failed(format!("unknown action {other:?}: use list, output, wait or stop"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tails_keep_the_end() {
        assert_eq!(tail("a\nb\nc", 5), "a\nb\nc");
        assert_eq!(tail("a\nb\nc\nd", 2), "(2 earlier lines not shown)\nc\nd");
    }

    #[test]
    fn descent_follows_parents() {
        let parents: std::collections::HashMap<u32, u32> = [(30, 20), (20, 10), (10, 1), (40, 1)].into_iter().collect();
        assert!(descends(30, &[10], &parents));
        assert!(descends(10, &[10], &parents));
        assert!(!descends(40, &[10], &parents));
        // a loop in the table doesn't hang
        let cyc: std::collections::HashMap<u32, u32> = [(5, 6), (6, 5)].into_iter().collect();
        assert!(!descends(5, &[9], &cyc));
    }

    #[test]
    fn screenshot_targets() {
        assert!(owns_screenshot_target("index.html"));
        assert!(owns_screenshot_target("web/dist/index.html"));
        assert!(!owns_screenshot_target("https://example.com/"));
        assert!(!owns_screenshot_target(""));
        // nothing of ours listens on this port
        assert!(!owns_screenshot_target("http://localhost:1/"));
    }

    fn ctx() -> Ctx {
        Ctx { workspace: String::new(), settings: json!({}), images: vec![], conversation: String::new() }
    }

    fn shell(cmd: &str) -> std::process::Command {
        if cfg!(windows) {
            let mut c = sys::command("powershell.exe");
            c.args(["-NoProfile", "-NonInteractive", "-Command", cmd]);
            c
        } else {
            let mut c = sys::command("/bin/bash");
            c.args(["-c", cmd]);
            c
        }
    }

    #[test]
    fn quick_commands_come_back_like_normal_ones() {
        let r = start(shell("echo hi"), "echo hi").unwrap();
        assert!(r.starts_with("exit code 0"), "{r}");
        assert!(r.contains("hi"), "{r}");
    }

    #[test]
    fn a_long_job_is_reported_when_it_ends() {
        let cmd = if cfg!(windows) { "Start-Sleep 20; echo done-here; exit 3" } else { "sleep 20; echo done-here; exit 3" };
        let r = start(shell(cmd), cmd).unwrap();
        assert!(r.starts_with("Started as job"), "{r}");
        let id: u32 = r.trim_start_matches("Started as job ").split_whitespace().next().unwrap().parse().unwrap();
        // still running: a reminder (once), no finish note yet
        assert!(finished_notes().iter().all(|n| !n.contains(&format!("job {id} "))));
        let rem = still_running_note().unwrap_or_default();
        assert!(rem.contains(&format!("job {id} ")), "{rem}");
        let waited = JobTool.call(&json!({"action": "wait", "id": id, "seconds": 60}), &mut ctx()).unwrap();
        assert!(waited.contains("exit code 3") && waited.contains("done-here"), "{waited}");
        // told by the wait, so no note afterwards
        assert!(finished_notes().iter().all(|n| !n.contains(&format!("job {id} "))));
    }

    #[test]
    fn stop_ends_a_job() {
        let cmd = if cfg!(windows) { "Start-Sleep 60" } else { "sleep 60" };
        let r = start(shell(cmd), cmd).unwrap();
        let id: u32 = r.trim_start_matches("Started as job ").split_whitespace().next().unwrap().parse().unwrap();
        let t = Instant::now();
        let s = JobTool.call(&json!({"action": "stop", "id": id}), &mut ctx()).unwrap();
        assert!(s.starts_with(&format!("Stopped job {id}")), "{s}");
        assert!(t.elapsed() < Duration::from_secs(15));
        let l = JobTool.call(&json!({"action": "list"}), &mut ctx()).unwrap();
        assert!(l.contains(&format!("job {id}: ")) && l.contains("finished"), "{l}");
    }

    /// A server started as a job owns its port; one started elsewhere doesn't. Needs Python on the PATH.
    #[test]
    #[ignore]
    fn a_jobs_server_owns_its_port() {
        let cmd = "python -m http.server 8765 --bind 127.0.0.1";
        let r = start(shell(cmd), cmd).unwrap();
        assert!(r.starts_with("Started as job"), "{r}");
        let id: u32 = r.trim_start_matches("Started as job ").split_whitespace().next().unwrap().parse().unwrap();
        assert!(owns_port(8765));
        assert!(owns_screenshot_target("http://localhost:8765/"));
        assert!(owns_screenshot_target("http://127.0.0.1:8765/index.html"));
        // a server this app didn't start
        let mut other = std::process::Command::new("python").args(["-m", "http.server", "8766", "--bind", "127.0.0.1"]).spawn().unwrap();
        std::thread::sleep(Duration::from_secs(3));
        assert!(!owns_port(8766));
        let _ = other.kill();
        JobTool.call(&json!({"action": "stop", "id": id}), &mut ctx()).unwrap();
        assert!(!owns_port(8765));
    }
}