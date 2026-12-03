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

pub struct Turn {
    pub id: String,
    pub character: String,
    pub conversation: String,
    /// The folder the turn works in, kept even if the window opens another conversation of the same character.
    pub workspace: String,
    pub started: f64,
    pub cancel: AtomicBool,
    log: Mutex<Log>,
    cv: Condvar,
}

static TURNS: LazyLock<Mutex<Vec<Arc<Turn>>>> = LazyLock::new(|| Mutex::new(vec![]));

thread_local! {
    static CURRENT: RefCell<Option<Arc<Turn>>> = const { RefCell::new(None) };
}

impl Turn {
    pub fn emit(&self, ev: Value) {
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

    /// For the window: which turn, where, and how it stands.
    pub fn info(&self) -> Value {
        let l = self.log.lock().unwrap();
        json!({"id": self.id, "character": self.character, "conversation": self.conversation, "started": self.started,
               "done": l.ended.is_some(), "failed": l.failed})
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
        log: Mutex::default(),
        cv: Condvar::new(),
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
    fn spawned_threads_keep_the_turn_and_character() {
        let t = begin("t-char2", "c1", "").unwrap();
        enter(Some(t.clone()));
        let got = spawn(|| assert_eq!(crate::paths::pinned_character().as_deref(), Some("t-char2"))).join();
        assert!(got.is_ok());
        enter(None);
        t.finish();
    }
}
