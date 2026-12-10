//! Turns that are running (and ones that just ended), so the window can leave a turn and come back to it.
//!
//! A turn belongs to the character and conversation it started in. It runs on its own thread, pinned to that
//! character (paths::pin_character), and everything it says goes into its event log here, not straight to the
//! window. The window follows a turn by streaming that log (GET /api/turns/<id>/stream): from the start when it comes
//! back to a conversation mid-turn, so the bubbles, the reply so far and any open approval show again. Switching
//! conversations or characters only stops the window following; the turn carries on.
//!
//! One turn per conversation at a time; turns in different conversations (or of different characters) run side by
//! side. A finished turn is kept for KEEP_DONE so a window that looks just as it ends still sees how it ended.
//!
//! The user can keep talking while a turn runs: what they send goes into the turn's inbox (add_note), and the agent
//! loop takes it in at its next step (after a round's tool results, or just before it would stop). Once the loop
//! is done it closes the inbox; anything sent after that starts a turn of its own.

use serde_json::{Value, json};
use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

const KEEP_DONE: Duration = Duration::from_secs(90);

#[derive(Default)]
struct Log {
    events: Vec<Value>,
    ended: Option<Instant>,
    failed: bool,
}

/// Messages the user sent while the turn was running.
#[derive(Default)]
struct Inbox {
    waiting: Vec<(String, String)>, // (id, text), not yet seen by the model
    taken: Vec<String>,             // handed to the model, in order (saved to the conversation when the turn ends)
    closed: bool,
}

pub struct Turn {
    pub id: String,
    pub character: String,
    pub conversation: String,
    /// The folder the turn works in, kept even if the window opens another conversation of the same character.
    pub workspace: String,
    pub started: f64,
    pub cancel: AtomicBool,
    /// A task Lumi handed over from her server (lumi_link/delegate.rs): what it may do, "read" | "edit" | "all".
    /// None for every ordinary turn.
    pub delegated: Mutex<Option<String>>,
    /// The last few steps, in plain words ("edit_file src/agent.rs", "thinking"), for a cheap look at how it's going.
    steps: Mutex<Vec<String>>,
    log: Mutex<Log>,
    cv: Condvar,
    inbox: Mutex<Inbox>,
}

static TURNS: LazyLock<Mutex<Vec<Arc<Turn>>>> = LazyLock::new(|| Mutex::new(vec![]));

thread_local! {
    static CURRENT: RefCell<Option<Arc<Turn>>> = const { RefCell::new(None) };
}

impl Turn {
    pub fn emit(&self, ev: Value) {
        if let Some(step) = step_words(&ev) {
            let mut s = self.steps.lock().unwrap();
            if s.last() != Some(&step) {
                s.push(step);
                let n = s.len();
                if n > 12 {
                    s.drain(..n - 12);
                }
            }
        }
        let mut l = self.log.lock().unwrap();
        if ev["type"] == "error" {
            l.failed = true;
        }
        l.events.push(ev);
        self.cv.notify_all();
    }

    pub fn finish(&self) {
        let mut l = self.log.lock().unwrap();
        l.ended = Some(Instant::now());
        self.cv.notify_all();
    }

    pub fn done(&self) -> bool {
        self.log.lock().unwrap().ended.is_some()
    }

    /// The events from index `from` on, waiting up to `wait` for one if there are none yet. Also: has it ended?
    pub fn events_from(&self, from: usize, wait: Duration) -> (Vec<Value>, bool) {
        let mut l = self.log.lock().unwrap();
        if l.events.len() <= from && l.ended.is_none() {
            l = self.cv.wait_timeout(l, wait).unwrap().0;
        }
        (l.events.get(from..).map(<[Value]>::to_vec).unwrap_or_default(), l.ended.is_some())
    }

    /// A message from the user for this turn while it runs. None once the turn has stopped taking them.
    pub fn add_note(&self, text: &str) -> Option<String> {
        let mut i = self.inbox.lock().unwrap();
        if i.closed || self.done() {
            return None;
        }
        let id = crate::sys::hex_id(8);
        i.waiting.push((id.clone(), text.to_string()));
        // emitted under the inbox lock, so "queued" always comes before its "taken" in the log
        self.emit(json!({"type": "note", "phase": "queued", "id": id, "text": text}));
        Some(id)
    }

    /// The messages waiting for the model, oldest first (and marked as taken).
    pub fn take_notes(&self) -> Vec<String> {
        let mut i = self.inbox.lock().unwrap();
        let got: Vec<(String, String)> = std::mem::take(&mut i.waiting);
        for (id, text) in &got {
            self.emit(json!({"type": "note", "phase": "taken", "id": id}));
            i.taken.push(text.clone());
        }
        got.into_iter().map(|(_, t)| t).collect()
    }

    /// The loop is about to stop: take what's waiting, or, with nothing waiting, close the inbox (atomically, so a
    /// message can't slip in between the check and the close).
    pub fn take_or_close(&self) -> Vec<String> {
        {
            let mut i = self.inbox.lock().unwrap();
            if i.waiting.is_empty() {
                i.closed = true;
                return vec![];
            }
        }
        self.take_notes()
    }

    /// No more messages for this turn. What was still waiting goes back to the window (it puts it in the composer);
    /// returns what the model did take, to be saved with the turn.
    pub fn close_notes(&self) -> Vec<String> {
        let mut i = self.inbox.lock().unwrap();
        i.closed = true;
        let left = std::mem::take(&mut i.waiting);
        if !left.is_empty() {
            self.emit(json!({"type": "note", "phase": "dropped", "ids": left.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                             "text": left.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n\n")}));
        }
        std::mem::take(&mut i.taken)
    }

    /// The last few steps, oldest first.
    pub fn steps(&self) -> Vec<String> {
        self.steps.lock().unwrap().clone()
    }

    /// For the window: which turn, where, and how it stands.
    pub fn info(&self) -> Value {
        let l = self.log.lock().unwrap();
        json!({"id": self.id, "character": self.character, "conversation": self.conversation, "started": self.started,
               "done": l.ended.is_some(), "failed": l.failed})
    }
}

/// A turn event as a step in plain words, or None for events that aren't steps (text arriving, rates...).
fn step_words(ev: &Value) -> Option<String> {
    let s = |k: &str| ev[k].as_str().unwrap_or("");
    match (s("type"), s("phase")) {
        ("tool", "start") => {
            let summary = if s("summary").is_empty() || s("summary") == s("name") { s("name").replace('_', " ") } else { s("summary").to_string() };
            Some(summary.chars().take(160).collect())
        }
        ("tool", "end") if ev["ok"] == false => Some(format!("{} failed", s("name").replace('_', " "))),
        ("phase", "thinking") => Some("thinking".into()),
        ("phase", "writing") => Some(format!("writing ({})", s("tool").replace('_', " "))),
        ("approval", _) => Some(format!("waiting for approval: {}", s("summary").chars().take(120).collect::<String>())),
        ("error", _) => Some(format!("error: {}", s("message").chars().take(160).collect::<String>())),
        _ => None,
    }
}

fn prune(list: &mut Vec<Arc<Turn>>) {
    list.retain(|t| t.log.lock().unwrap().ended.is_none_or(|e| e.elapsed() < KEEP_DONE));
}

/// A new turn for this conversation, or Err if one is still running there.
pub fn begin(character: &str, conversation: &str, workspace: &str) -> Result<Arc<Turn>, String> {
    let mut list = TURNS.lock().unwrap();
    prune(&mut list);
    if list.iter().any(|t| t.character == character && t.conversation == conversation && !t.done()) {
        return Err("Still working on the last message.".into());
    }
    let t = Arc::new(Turn {
        id: crate::sys::hex_id(12),
        character: character.into(),
        conversation: conversation.into(),
        workspace: workspace.into(),
        started: crate::sys::now(),
        cancel: AtomicBool::new(false),
        delegated: Mutex::new(None),
        steps: Mutex::default(),
        log: Mutex::default(),
        cv: Condvar::new(),
        inbox: Mutex::default(),
    });
    list.push(t.clone());
    Ok(t)
}

pub fn get(id: &str) -> Option<Arc<Turn>> {
    TURNS.lock().unwrap().iter().find(|t| t.id == id).cloned()
}

/// The latest turn of a conversation (running, or recently ended).
pub fn latest(character: &str, conversation: &str) -> Option<Arc<Turn>> {
    TURNS.lock().unwrap().iter().rev().find(|t| t.character == character && t.conversation == conversation).cloned()
}

/// Is a turn running in this conversation?
pub fn running(character: &str, conversation: &str) -> bool {
    latest(character, conversation).is_some_and(|t| !t.done())
}

/// Is any turn of this character running?
pub fn character_busy(character: &str) -> bool {
    TURNS.lock().unwrap().iter().any(|t| t.character == character && !t.done())
}

pub fn all() -> Vec<Arc<Turn>> {
    let mut list = TURNS.lock().unwrap();
    prune(&mut list);
    list.clone()
}

/// The turn this thread is working on, if any.
pub fn current() -> Option<Arc<Turn>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Work on `turn` on this thread: its character is pinned (paths.rs) and it becomes current().
pub fn enter(turn: Option<Arc<Turn>>) {
    crate::paths::pin_character(turn.as_ref().map(|t| t.character.clone()));
    CURRENT.with(|c| *c.borrow_mut() = turn);
}

/// std::thread::spawn, carrying this thread's turn (and pinned character) into the new thread.
pub fn spawn<F: FnOnce() + Send + 'static>(f: F) -> std::thread::JoinHandle<()> {
    let (turn, pin) = (current(), crate::paths::pinned_character());
    std::thread::spawn(move || {
        enter(turn);
        if crate::paths::pinned_character().is_none() {
            crate::paths::pin_character(pin);
        }
        f()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_turn_per_conversation_and_a_log_to_follow() {
        let a = begin("t-char", "c1", "").unwrap();
        assert!(begin("t-char", "c1", "").is_err());
        let b = begin("t-char", "c2", "").unwrap(); // another conversation runs alongside
        a.emit(json!({"type": "text", "text": "hi"}));
        let (evs, done) = a.events_from(0, Duration::from_millis(1));
        assert_eq!((evs.len(), done), (1, false));
        let a2 = a.clone();
        let h = std::thread::spawn(move || a2.events_from(1, Duration::from_secs(5)));
        a.emit(json!({"type": "done"}));
        a.finish();
        assert_eq!(h.join().unwrap().0.len(), 1);
        assert!(!running("t-char", "c1") && running("t-char", "c2"));
        assert!(begin("t-char", "c1", "").is_ok());
        b.finish();
    }

    #[test]
    fn messages_sent_mid_turn() {
        let t = begin("t-char3", "c1", "").unwrap();
        assert!(t.add_note("also do X").is_some());
        assert_eq!(t.take_notes(), vec!["also do X".to_string()]);
        assert!(t.take_notes().is_empty());
        t.add_note("and Y");
        assert_eq!(t.take_or_close(), vec!["and Y".to_string()]); // something waiting: taken, inbox stays open
        assert!(t.take_or_close().is_empty()); // nothing waiting: closed
        assert!(t.add_note("too late").is_none());
        assert_eq!(t.close_notes(), vec!["also do X".to_string(), "and Y".to_string()]);
        let (evs, _) = t.events_from(0, Duration::ZERO);
        assert_eq!(evs.iter().filter(|e| e["phase"] == "taken").count(), 2);
        t.finish();
        let u = begin("t-char3", "c2", "").unwrap();
        u.add_note("left over");
        assert!(u.close_notes().is_empty());
        let (evs, _) = u.events_from(0, Duration::ZERO);
        assert_eq!(evs.last().unwrap()["phase"], "dropped");
        u.finish();
    }

    #[test]
    fn spawned_threads_keep_the_turn_and_character() {
        let t = begin("t-char2", "c1", "").unwrap();
        enter(Some(t.clone()));
        let got = spawn(|| assert_eq!(crate::paths::pinned_character().as_deref(), Some("t-char2"))).join();
        assert!(got.is_ok());
        enter(None);
        t.finish();
    }
}
