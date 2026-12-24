//! When the background reflection runs (persona::evolve: the personality sheet and the journal line).
//!
//! It becomes due every `evolve.every_turns` turns, but a local model has one slot: a reflection started as a turn
//! ends would hold it while the user writes the next message. So a due reflection waits until nothing has been said
//! or worked on for a while (idle), and a message that arrives while it runs cancels it. It stays due until a pass has really
//! finished: what is due is kept in <data>/mind/reflect.json, so a cancelled or failed pass, or the app closing,
//! only puts it off (an app that was closed picks it up after its next turn).

use crate::{conversations, llm, paths, persona, settings, sys, turns};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// How long it must have been quiet before a due reflection starts (tests shorten it: LUMINITE_REFLECT_IDLE_MS).
fn idle() -> Duration {
    std::env::var("LUMINITE_REFLECT_IDLE_MS").ok().and_then(|v| v.parse().ok()).map(Duration::from_millis).unwrap_or(Duration::from_secs(45))
}
/// Answers in a row that weren't a usable reflection before this one is given up (the next comes due as usual).
/// A model that can't be reached doesn't count.
const BAD_ANSWERS: u64 = 3;

struct Quiet {
    /// When something was last said or worked on.
    last: Instant,
    /// The cancel switch of the pass that is running now.
    pass: Option<Arc<AtomicBool>>,
}

static QUIET: LazyLock<Mutex<Quiet>> = LazyLock::new(|| Mutex::new(Quiet { last: Instant::now(), pass: None }));
/// Characters with a thread waiting to reflect.
static WAITING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static STATE: Mutex<()> = Mutex::new(());

/// A message arrived (or the model is needed for something else): stop a reflection that is running and start the
/// wait for quiet again.
pub fn interrupt() {
    let mut q = QUIET.lock().unwrap();
    q.last = Instant::now();
    if let Some(p) = &q.pass {
        p.store(true, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- what is due
fn file() -> std::path::PathBuf {
    paths::mind_dir().join("reflect.json")
}

fn load() -> Value {
    std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}

fn change(f: impl FnOnce(&mut Value)) -> Value {
    let _g = STATE.lock().unwrap();
    let mut v = load();
    f(&mut v);
    let _ = paths::write_atomic(&file(), &v.to_string());
    v
}

/// One more turn: is a reflection due now? `due` keeps the conversation it is about.
fn count(v: &mut Value, every: u64, conv: &str) {
    let n = v["since"].as_u64().unwrap_or(0) + 1;
    v["since"] = json!(n);
    if v["due"].is_null() && n >= every.max(1) {
        *v = json!({"since": 0, "due": conv, "bad": 0});
    }
}

pub fn clear_due() {
    change(|v| *v = json!({"since": 0}));
}

/// A turn of this thread's character ended.
pub fn turn_done(st: &Value, conv: &str) {
    if !settings::b(st, &["evolve", "enabled"], true) {
        return;
    }
    let every = st["evolve"]["every_turns"].as_u64().unwrap_or(8);
    if change(|v| count(v, every, conv))["due"].is_null() {
        return;
    }
    let who = paths::active_character();
    if !WAITING.lock().unwrap().insert(who.clone()) {
        return; // a thread waits for quiet already
    }
    paths::spawn_pinned(move || {
        when_quiet(idle(), Duration::from_millis(500), || turns::all().iter().any(|t| !t.done()) || crate::lumi_link::host::paused(), pass);
        WAITING.lock().unwrap().remove(&who);
    });
}

/// Wait until it has been quiet for `idle`, then run `pass`. A pass that was interrupted waits and runs again.
fn when_quiet(idle: Duration, poll: Duration, busy: impl Fn() -> bool, pass: impl Fn(&AtomicBool)) {
    loop {
        std::thread::sleep(poll);
        let working = busy();
        let cancel = {
            let mut q = QUIET.lock().unwrap();
            if working {
                q.last = Instant::now();
            }
            // (another character's pass counts as busy: there is one slot)
            if q.last.elapsed() < idle || q.pass.is_some() {
                continue;
            }
            let c = Arc::new(AtomicBool::new(false));
            q.pass = Some(c.clone());
            c
        };
        pass(&cancel);
        QUIET.lock().unwrap().pass = None;
        if !cancel.load(Ordering::Relaxed) {
            return;
        }
        sys::log("reflect: a message arrived, so the reflection waits for the next quiet spell");
    }
}

/// One attempt at the reflection that is due for this thread's character.
fn pass(cancel: &AtomicBool) {
    let st = settings::load();
    let Some(conv) = load()["due"].as_str().map(String::from) else { return };
    let h = conversations::messages(&conv);
    let recent = &h[h.len().saturating_sub(20)..];
    let client = llm::from_settings(&st);
    let answered = AtomicBool::new(false);
    let out = persona::evolve(&st, recent, |p| {
        // streamed, so that cancelling closes the request and the model's slot is free again
        let r = client.stream_max(&[json!({"role": "user", "content": p})], None, &mut |_| {}, cancel, 3000).map_err(|e| e.message)?;
        if r.finish == "cancelled" || cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        answered.store(true, Ordering::Relaxed);
        Ok(r.content)
    });
    if cancel.load(Ordering::Relaxed) && !answered.load(Ordering::Relaxed) {
        return; // still due
    }
    // answered in time: whatever arrived since, this one is done and must not run again
    cancel.store(false, Ordering::Relaxed);
    change(|v| settle(v, out["error"].as_str(), answered.load(Ordering::Relaxed)));
    if let Some(e) = out["error"].as_str() {
        sys::log(&format!("reflect: {e}"));
    }
}

/// After an attempt that wasn't interrupted: done, or still due (tried again after the next turn).
fn settle(v: &mut Value, error: Option<&str>, answered: bool) {
    let bad = v["bad"].as_u64().unwrap_or(0) + u64::from(answered);
    if error.is_none() || bad >= BAD_ANSWERS {
        let since = v["since"].clone();
        *v = json!({"since": since});
    } else {
        v["bad"] = json!(bad);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn comes_due_every_so_many_turns_and_stays_due() {
        let mut v = json!({});
        count(&mut v, 3, "a");
        count(&mut v, 3, "a");
        assert!(v["due"].is_null());
        count(&mut v, 3, "a");
        assert_eq!(v["due"], "a");
        count(&mut v, 3, "b"); // more turns while it waits: still the one that is due
        assert_eq!(v["due"], "a");
        // the model couldn't be reached: due for as long as that lasts
        for _ in 0..10 {
            settle(&mut v, Some("couldn't reach it"), false);
        }
        assert_eq!(v["due"], "a");
        // answers that are no use: given up after a few
        for _ in 0..BAD_ANSWERS {
            assert_eq!(v["due"], "a");
            settle(&mut v, Some("no JSON in the reply"), true);
        }
        assert!(v["due"].is_null());
        assert_eq!(v["since"], 1, "the turns since it came due count towards the next");
    }

    #[test]
    fn a_message_cancels_the_pass_and_it_runs_again_once_quiet() {
        let tries = Arc::new(AtomicUsize::new(0));
        let t = tries.clone();
        let idle = Duration::from_millis(120);
        let h = std::thread::spawn(move || {
            when_quiet(idle, Duration::from_millis(5), || false, |cancel| {
                if t.fetch_add(1, Ordering::SeqCst) == 0 {
                    // a model that would think for ever: only the cancel ends it
                    let t0 = Instant::now();
                    while !cancel.load(Ordering::Relaxed) {
                        assert!(t0.elapsed() < Duration::from_secs(20), "never cancelled");
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            })
        });
        while tries.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
        let at = Instant::now();
        interrupt();
        h.join().unwrap();
        assert_eq!(tries.load(Ordering::SeqCst), 2, "the due reflection ran after all");
        assert!(at.elapsed() >= idle, "and only after it had been quiet again");
    }
}
