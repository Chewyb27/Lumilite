//! Host: this PC's model as Lumi's brain. Her server sends `llm.request` frames (an OpenAI chat-completions body) and
//! gets the model's answer back as `llm.chunk`s. While hosting, this app's own turns wait: a message sent here starts
//! a turn as usual, but it holds before its first model call until the model is given back ("Take it back").
//!
//! States: off -> (waiting: an own turn is finishing first) -> active -> off.

use super::socket::{self, send};
use crate::{agent, local_server, net, sys, turns};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::Duration;

static STATE: LazyLock<(Mutex<String>, Condvar)> = LazyLock::new(|| (Mutex::new("off".into()), Condvar::new()));
static CANCELLED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
/// Own turns holding for the model to come back: not "busy" for presence, since they haven't started.
static HELD: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

pub fn state() -> String {
    STATE.0.lock().unwrap().clone()
}

fn set(s: &str) {
    let (m, cv) = &*STATE;
    let mut st = m.lock().unwrap();
    if *st != s {
        sys::log(&format!("lumi link: hosting {s}"));
        *st = s.to_string();
    }
    cv.notify_all();
}

/// Is the model lent out (or about to be)? Own turns hold while it is.
pub fn paused() -> bool {
    state() != "off"
}

pub fn is_held(turn_id: &str) -> bool {
    HELD.lock().unwrap().contains(turn_id)
}

/// Own turns (not tasks she handed over, not ones holding for the model) that are running.
fn own_running() -> Vec<std::sync::Arc<turns::Turn>> {
    turns::all().into_iter().filter(|t| !t.done() && t.delegated.lock().unwrap().is_none() && !is_held(&t.id)).collect()
}

/// The switch, as her server holds it. when: "stop" stops an own turn that's running; "after_turn" (and "now" while
/// busy, which is what a reconnect sends) waits for it to finish.
pub fn apply_mode(mode: &str, when: &str) -> Result<Value, String> {
    if !matches!(mode, "side_by_side" | "delegate" | "host") {
        return Err(format!("unknown mode {mode}"));
    }
    *socket::MODE.lock().unwrap() = mode.to_string();
    if mode != "host" {
        set("off");
        return Ok(json!({"hosting": "off"}));
    }
    let (_, host_ok, _) = socket::share(&crate::settings::load());
    if !host_ok {
        set("off");
        return Err("Lending this PC's model to Lumi is switched off in Lumilite's settings (Lumi page).".into());
    }
    if local_server::status()["state"] != "ready" {
        set("off"); // catch_up lends it once it's there, if the switch says so
        return Err("The model on this PC isn't running.".into());
    }
    let busy = own_running();
    if busy.is_empty() {
        set("active");
        return Ok(json!({"hosting": "active"}));
    }
    if when == "stop" {
        for t in &busy {
            agent::cancel(t);
        }
    }
    set("waiting");
    std::thread::spawn(|| {
        // active once the own turns are done (or stopped), unless the switch moved on meanwhile
        for _ in 0..(30 * 60) {
            if state() != "waiting" {
                return;
            }
            if own_running().is_empty() {
                set("active");
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    Ok(json!({"hosting": "waiting"}))
}

/// Her server says where the switch stands once, on connecting. After a start that is before the model has loaded, so
/// "host" can't be done yet: this does it as soon as it can. True when that changed something.
pub fn catch_up(model_ready: bool, shared: bool) -> bool {
    due(&socket::mode(), &state(), model_ready, shared) && apply_mode("host", "now").is_ok()
}

fn due(mode: &str, hosting: &str, model_ready: bool, shared: bool) -> bool {
    mode == "host" && hosting == "off" && model_ready && shared
}

/// The user takes the model back here (the banner's button): her server moves the switch to Side by side.
pub fn take_back() {
    *socket::MODE.lock().unwrap() = "side_by_side".into(); // first, or catch_up would lend it straight out again
    set("off");
    send(json!({"type": "mode", "mode": "side_by_side"}));
}

/// Her server went away: nothing is lent out any more (it says so again when it's back).
pub fn lost_connection() {
    set("off");
}

/// Called by an own turn before it starts: hold while the model is lent out. Err when the turn was stopped meanwhile.
pub fn hold_if_lent(turn: &turns::Turn) -> Result<(), String> {
    if !paused() || turn.delegated.lock().unwrap().is_some() {
        return Ok(());
    }
    HELD.lock().unwrap().insert(turn.id.clone());
    turn.emit(json!({"type": "phase", "phase": "held", "detail": "Lumi is using this PC's model. This message runs when you take it back."}));
    let (m, cv) = &*STATE;
    let mut st = m.lock().unwrap();
    while *st != "off" && !turn.cancel.load(std::sync::atomic::Ordering::Relaxed) {
        st = cv.wait_timeout(st, Duration::from_millis(500)).unwrap().0;
    }
    drop(st);
    HELD.lock().unwrap().remove(&turn.id);
    if turn.cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("Stopped.".into());
    }
    Ok(())
}

pub fn cancel(id: &str) {
    CANCELLED.lock().unwrap().insert(id.to_string());
}

/// One of her model calls, on this PC's model. Streams back as llm.chunk frames, then llm.end.
pub fn serve(id: String, body: Value) {
    std::thread::spawn(move || {
        let end = |error: Option<String>| send(json!({"type": "llm.end", "id": id, "error": error}));
        if state() != "active" {
            return end(Some("Lumilite isn't lending its model right now".into()));
        }
        let Some((url, model)) = local_server::endpoint() else {
            return end(Some("the model on the PC isn't running".into()));
        };
        let mut body = body;
        body["model"] = json!(model); // whatever name her side used, it's this PC's model
        // her thinking level, asked in plain words, in the shape this model takes (its reasoning streams back as
        // reasoning_content, with everything else, chunk by chunk)
        crate::llm::Client::new("local", &url, &model, "").shape_thinking(&mut body);
        if let Some(marked) = crate::strata::mark_start(&url, &body) {
            body = marked;
        }
        let streaming = body["stream"].as_bool().unwrap_or(false);
        let r = match net::post_json(net::Profile::Model, &format!("{url}/chat/completions"), &[], &body) {
            Ok(r) => r,
            Err(e) => return end(Some(e.to_string())),
        };
        let code = net::status(&r);
        if code != 200 {
            let mut r = r;
            return end(Some(format!("the model answered {code}: {}", net::text(&mut r).chars().take(300).collect::<String>())));
        }
        if !streaming {
            let mut r = r;
            send(json!({"type": "llm.chunk", "id": id, "data": net::text(&mut r)}));
            return end(None);
        }
        for line in net::lines(r) {
            if CANCELLED.lock().unwrap().remove(&id) || state() != "active" {
                return end(Some("cancelled".into()));
            }
            let Ok(line) = line else { return end(Some("the model's stream broke off".into())) };
            let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
            if data == "[DONE]" {
                break;
            }
            send(json!({"type": "llm.chunk", "id": id, "data": data}));
        }
        end(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_is_lent_once_it_has_loaded_and_only_if_the_switch_says_so() {
        assert!(!due("host", "off", false, true)); // still loading
        assert!(due("host", "off", true, true)); // there it is
        assert!(!due("host", "active", true, true));
        assert!(!due("host", "waiting", true, true)); // an own turn is finishing first
        assert!(!due("side_by_side", "off", true, true));
        assert!(!due("host", "off", true, false)); // sharing is off here
    }

    #[test]
    fn a_switch_that_comes_too_early_is_remembered_and_taking_it_back_forgets_it() {
        // no model runs in a test
        assert!(apply_mode("host", "now").is_err());
        assert_eq!((socket::mode().as_str(), state().as_str()), ("host", "off"));
        take_back();
        assert_eq!(socket::mode(), "side_by_side");
        assert!(!catch_up(true, true));
    }
}
