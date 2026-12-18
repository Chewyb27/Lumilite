//! Delegate: a task Lumi hands to herself here from her own chat (her `pc_task_start` tool). It runs as a normal turn
//! of her character in a conversation of its own (titled with the task, marked as delegated, in her sidebar), at the
//! level set on the Lumi page (read / edit / all, approvals.rs `delegated_policy`). How it goes is sent back as
//! `progress` frames: steps (at most one every few seconds), approvals waiting, errors, and a final report.

use super::socket::{self, send, with_character};
use crate::{agent, approvals, conversations, settings, turns};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const STEP_EVERY: Duration = Duration::from_secs(5);

struct Task {
    turn: Arc<turns::Turn>,
    title: String,
}

static TASKS: LazyLock<Mutex<HashMap<String, Task>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn get(id: &str) -> Result<Arc<turns::Turn>, String> {
    TASKS.lock().unwrap().get(id).map(|t| t.turn.clone()).ok_or_else(|| format!("no task {id} here (Lumilite may have restarted)"))
}

pub fn list() -> Vec<Value> {
    TASKS
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, t)| !t.turn.done())
        .map(|(id, t)| json!({"id": id, "title": t.title, "step": t.turn.steps().last().cloned().unwrap_or_default()}))
        .collect()
}

/// The words she gets as the task's message: who it's from and what's expected back.
fn brief(task: &str) -> String {
    format!(
        "(A task you handed to yourself from home, in your own chat there. Work on it here in Lumilite, then end with a short, \
         plain report: what you did, what you found, and anything left or that needs Chewy.)\n\n{task}"
    )
}

pub fn start(id: &str, task: &str, title: &str, workspace: &str) -> Result<Value, String> {
    let st = settings::load();
    let (allowed, _, level) = socket::share(&st);
    if !allowed {
        return Err("Lumilite isn't taking tasks from Lumi (Settings → Lumi).".into());
    }
    if id.is_empty() || task.trim().is_empty() {
        return Err("a task needs an id and words".into());
    }
    let her = crate::characters::list_ids()
        .into_iter()
        .find(|c| crate::characters::read(c)["lumi_link"].as_bool() == Some(true))
        .ok_or("Lumi isn't set up in Lumilite")?;
    let title = if title.trim().is_empty() { task.lines().next().unwrap_or("A task").chars().take(80).collect() } else { title.to_string() };
    let ws = if workspace.trim().is_empty() { with_character(&her, || settings::s(&settings::load(), &["workspace"]).to_string()) } else { workspace.to_string() };
    let conv = with_character(&her, || conversations::create_delegated(&title, "", "lumi", &her));
    let conv_id = conv["id"].as_str().unwrap_or("").to_string();
    let turn = turns::begin(&her, &conv_id, &ws)?;
    *turn.delegated.lock().unwrap() = Some(level);
    TASKS.lock().unwrap().insert(id.to_string(), Task { turn: turn.clone(), title: title.clone() });

    let (t, text, tid) = (turn.clone(), brief(task), id.to_string());
    std::thread::spawn(move || {
        turns::enter(Some(t.clone()));
        let r = agent::run_turn(&text, &t, &[]);
        t.finish();
        turns::enter(None);
        let stopped = t.cancel.load(std::sync::atomic::Ordering::Relaxed);
        let (kind, report) = match r {
            Ok(reply) => ("done", reply),
            Err(_) if stopped => ("stopped", last_steps(&t)),
            Err(e) => ("failed", format!("{e}\n\n{}", last_steps(&t))),
        };
        send(json!({"type": "progress", "task": tid, "kind": kind, "text": report.chars().take(300).collect::<String>(), "report": report}));
    });
    let (t, tid) = (turn, id.to_string());
    std::thread::spawn(move || follow(&t, &tid));
    Ok(json!({"conversation": conv_id, "title": title}))
}

fn last_steps(t: &turns::Turn) -> String {
    let steps = t.steps();
    if steps.is_empty() { String::new() } else { format!("Got as far as: {}", steps.join(" → ")) }
}

/// Follow the turn's log and pass on what matters, without flooding her stream.
fn follow(t: &turns::Turn, id: &str) {
    let (mut from, mut last_sent, mut pending): (usize, Option<Instant>, Option<String>) = (0, None, None);
    loop {
        let (evs, ended) = t.events_from(from, Duration::from_secs(2));
        from += evs.len();
        for ev in &evs {
            let kind = ev["type"].as_str().unwrap_or("");
            match kind {
                "approval" => send(json!({"type": "progress", "task": id, "kind": "approval",
                    "text": format!("waiting for approval: {}", ev["summary"].as_str().unwrap_or("")),
                    "approval": {"id": ev["id"], "tool": ev["tool"], "summary": ev["summary"], "detail": ev["detail"], "dangerous": ev["dangerous"],
                                 "risk": ev["risk"], "explain": ev["explain"]}})),
                "approval_answered" => send(json!({"type": "progress", "task": id, "kind": "step",
                    "text": if ev["allowed"] == true { "approved, carrying on" } else { "not approved" }})),
                "error" => send(json!({"type": "progress", "task": id, "kind": "error", "text": ev["message"]})),
                "tool" if ev["phase"] == "start" => pending = t.steps().last().cloned(),
                _ => {}
            }
        }
        if let Some(step) = pending.as_ref() {
            if last_sent.is_none_or(|at| at.elapsed() >= STEP_EVERY) {
                send(json!({"type": "progress", "task": id, "kind": "tool", "text": step}));
                last_sent = Some(Instant::now());
                pending = None;
            }
        }
        if ended {
            return;
        }
    }
}

pub fn tell(id: &str, message: &str) -> Result<Value, String> {
    let t = get(id)?;
    match t.add_note(&format!("(From you at home, about this task:) {message}")) {
        Some(_) => Ok(json!({"queued": true})),
        None => Err("that task has already finished".into()),
    }
}

pub fn stop(id: &str) -> Result<Value, String> {
    let t = get(id)?;
    if !t.done() {
        agent::cancel(&t);
    }
    Ok(json!({"stopping": true}))
}

/// Lumi's answer to an approval the task is waiting on: hers for a low-risk one, or the user's passed on. `by` and
/// `why` go into the task's log; a refusal's reason also reaches the model, so it can do the work another way.
pub fn approval(id: &str, approval_id: &str, allow: bool, by: &str, why: &str) -> Result<Value, String> {
    let t = get(id)?;
    let answered = approvals::MANAGER.answer(approval_id, if allow { "once" } else { "deny" })?;
    let who = match by { "lumi" => "you at home", "chewy" => "Chewy (through you at home)", _ => "" };
    if !who.is_empty() {
        crate::sys::log(&format!("lumi_link: task {id}: {} {approval_id} ({who}){}", if allow { "approved" } else { "refused" }, if why.is_empty() { String::new() } else { format!(": {why}") }));
    }
    if !allow && !why.trim().is_empty() {
        t.add_note(&format!("(Not approved by {}: {}) Find another way, or leave it and say so in your report.", if who.is_empty() { "your user" } else { who }, why.trim()));
    }
    Ok(json!({"answered": answered}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brief_says_where_it_came_from() {
        let b = brief("fix the link test");
        assert!(b.contains("from home") && b.ends_with("fix the link test"));
    }
}
