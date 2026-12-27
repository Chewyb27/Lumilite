//! The link's own connection to her server: Lumilite dials out to `WS /api/nite/link` and keeps it open (no port is
//! opened on this PC). Dormant without the switch (`enabled()`) or before she's been added.
//!
//! Out: `hello` / `presence` (what this app is doing, every few seconds and on change), `reply` to her server's
//! requests, `progress` of tasks she handed over, `llm.chunk` / `llm.end` while hosting, and `mode` when the user
//! takes the model back here.
//! In: `mode` (the switch she holds), `request` (mode, model, task.start, task.tell, task.stop, approval), `llm.request`,
//! `llm.cancel`.

use super::{base, delegate, headers_owned, host, passcode};
use crate::{characters, conversations, local_server, paths, settings, sys, turns};
use serde_json::{Value, json};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const PRESENCE_EVERY: Duration = Duration::from_secs(3);

static OUT: Mutex<Option<Sender<String>>> = Mutex::new(None);
static CONNECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The mode her server holds (side_by_side | delegate | host), as last told.
pub static MODE: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new("side_by_side".into()));

pub fn connected() -> bool {
    CONNECTED.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn mode() -> String {
    MODE.lock().unwrap().clone()
}

/// Queue a frame for her server. Dropped when not connected.
pub fn send(v: Value) {
    if let Some(tx) = OUT.lock().unwrap().as_ref() {
        let _ = tx.send(v.to_string());
    }
}

fn her_id() -> Option<String> {
    characters::list_ids().into_iter().find(|id| characters::read(id)["lumi_link"].as_bool() == Some(true))
}

/// Started once at launch. Without the switch this returns at once and nothing runs.
///
/// LUMINITE_LINK_SOCKET=0 keeps her (prompt, memories, what's said) but never dials the socket.
pub fn start() {
    if !super::enabled() || std::env::var("LUMINITE_LINK_SOCKET").as_deref() == Ok("0") {
        return;
    }
    std::thread::Builder::new()
        .name("lumi-link".into())
        .spawn(|| {
            let mut pause = 2u64;
            loop {
                let ready = her_id().is_some() && base(&settings::load()).is_some();
                if ready {
                    match run_once() {
                        Ok(()) => pause = 2,
                        Err(e) => {
                            sys::log(&format!("lumi link: socket: {e}"));
                            pause = (pause * 2).min(60);
                        }
                    }
                } else {
                    pause = 10;
                }
                std::thread::sleep(Duration::from_secs(pause));
            }
        })
        .ok();
}

fn run_once() -> Result<(), String> {
    use tungstenite::client::IntoClientRequest;
    use tungstenite::stream::MaybeTlsStream;
    let st = settings::load();
    let url = base(&st).ok_or("her server's address isn't set")?;
    let ws_url = format!("{}/api/nite/link", url.replacen("http", "ws", 1));
    let mut req = ws_url.into_client_request().map_err(|e| e.to_string())?;
    for (k, v) in headers_owned(&passcode()) {
        req.headers_mut().insert(k, v.parse().map_err(|_| "the passcode can't be sent".to_string())?);
    }
    let (mut sock, _) = tungstenite::connect(req).map_err(|e| e.to_string())?;
    let tcp = match sock.get_mut() {
        MaybeTlsStream::Plain(s) => Some(&*s),
        MaybeTlsStream::Rustls(s) => Some(s.get_ref()),
        _ => None,
    };
    if let Some(t) = tcp {
        let _ = t.set_read_timeout(Some(Duration::from_millis(40)));
    }
    let (tx, rx): (Sender<String>, Receiver<String>) = channel();
    *OUT.lock().unwrap() = Some(tx);
    CONNECTED.store(true, std::sync::atomic::Ordering::Relaxed);
    sys::log("lumi link: connected to her server");
    let result = pump(&mut sock, &rx);
    *OUT.lock().unwrap() = None;
    CONNECTED.store(false, std::sync::atomic::Ordering::Relaxed);
    host::lost_connection();
    let _ = sock.close(None);
    result
}

fn pump<S: std::io::Read + std::io::Write>(sock: &mut tungstenite::WebSocket<S>, rx: &Receiver<String>) -> Result<(), String> {
    let mut p = presence();
    p["type"] = json!("hello");
    sock.send(tungstenite::Message::Text(p.to_string().into())).map_err(|e| e.to_string())?;
    let mut last_sent = Instant::now();
    let mut last_presence = String::new();
    loop {
        match sock.read() {
            Ok(tungstenite::Message::Text(t)) => {
                if let Ok(v) = serde_json::from_str::<Value>(&t) {
                    handle(v);
                }
            }
            Ok(tungstenite::Message::Close(_)) => return Err("her server closed the link".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.to_string()),
        }
        while let Ok(frame) = rx.try_recv() {
            sock.send(tungstenite::Message::Text(frame.into())).map_err(|e| e.to_string())?;
        }
        let mut p = presence();
        if host::catch_up(p["model"]["running"] == true, p["allow"]["host"] == true) {
            p = presence();
        }
        let key = p.to_string();
        if key != last_presence || last_sent.elapsed() >= PRESENCE_EVERY {
            let mut p = p;
            p["type"] = json!("presence");
            sock.send(tungstenite::Message::Text(p.to_string().into())).map_err(|e| e.to_string())?;
            last_presence = key;
            last_sent = Instant::now();
        }
    }
}

fn handle(v: Value) {
    let kind = v["type"].as_str().unwrap_or("");
    match kind {
        "mode" => {
            // her server's switch, told on connect and whenever it changes there
            let m = v["mode"].as_str().unwrap_or("side_by_side").to_string();
            let _ = host::apply_mode(&m, "now");
        }
        "request" => {
            let id = v["id"].as_str().unwrap_or("").to_string();
            std::thread::spawn(move || {
                let r = request(&v);
                send(match r {
                    Ok(data) => json!({"type": "reply", "id": id, "ok": true, "data": data}),
                    Err(e) => json!({"type": "reply", "id": id, "ok": false, "error": e}),
                });
            });
        }
        "llm.request" => host::serve(v["id"].as_str().unwrap_or("").to_string(), v["body"].clone()),
        "llm.cancel" => host::cancel(v["id"].as_str().unwrap_or("")),
        _ => {}
    }
}

fn request(v: &Value) -> Result<Value, String> {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    match v["op"].as_str().unwrap_or("") {
        "mode" => {
            let before = mode();
            // when it can't be done she leaves the switch where it was, so what's remembered here stays too
            host::apply_mode(&s("mode"), &s("when")).inspect_err(|_| *MODE.lock().unwrap() = before)
        }
        "model" => model(&s("action")),
        "task.start" => delegate::start(&s("task_id"), &s("task"), &s("title"), &s("workspace")),
        "task.tell" => delegate::tell(&s("task_id"), &s("message")),
        "task.stop" => delegate::stop(&s("task_id")),
        "approval" => delegate::approval(&s("task_id"), &s("approval"), v["allow"].as_bool().unwrap_or(false), &s("by"), &s("why")),
        op => Err(format!("this Lumilite doesn't know \"{op}\" (is it up to date?)")),
    }
}

/// This PC's model, started or stopped from Lumi's PC window. Not while a turn here is using it.
fn model(action: &str) -> Result<Value, String> {
    let state = local_server::status()["state"].as_str().unwrap_or("").to_string();
    match action {
        "start" if state == "ready" || state == "starting" => {}
        "start" => {
            if settings::s(&settings::load(), &["local", "chat", "model"]).is_empty() {
                return Err("no model is chosen in Lumilite's Settings, This PC".into());
            }
            crate::server::start_local(false)?;
        }
        "stop" => {
            if turns::all().iter().any(|t| !t.done()) {
                return Err("Lumilite is in the middle of a turn. Try again when it's done".into());
            }
            local_server::stop();
        }
        _ => return Err(format!("unknown action \"{action}\"")),
    }
    Ok(json!({"model": local_server::status()}))
}

/// The share settings on the Lumi page: what she may do here.
pub fn share(st: &Value) -> (bool, bool, String) {
    let sh = &st["lumi_link_share"];
    let level = match sh["task_level"].as_str() {
        Some(l @ ("read" | "edit" | "all")) => l.to_string(),
        _ => "edit".into(),
    };
    (sh["delegate"].as_bool().unwrap_or(false), sh["host"].as_bool().unwrap_or(false), level)
}

/// Which machine this is, for her server: "pi" (LUMINITE_LINK_PLACE=pi, lumilite.service) or "pc". Her server keeps
/// the two apart: the Pi's takes tasks she sends there, and Host is always the PC's.
fn place(var: Option<&str>) -> &'static str {
    if var.map(str::trim) == Some("pi") { "pi" } else { "pc" }
}

/// What this app is doing, for her server (lumilite_link.py's presence).
pub fn presence() -> Value {
    let st = settings::load();
    let (delegate_ok, host_ok, level) = share(&st);
    let own: Vec<_> = turns::all().into_iter().filter(|t| !t.done() && t.delegated.lock().unwrap().is_none()).collect();
    let turn = own.last().map(|t| {
        let title = with_character(&t.character, || conversations::title(&t.conversation));
        let steps = t.steps();
        json!({"id": t.id, "title": if title.is_empty() { "a conversation".to_string() } else { title },
               "character": characters::read(&t.character)["name"], "step": steps.last().cloned().unwrap_or_default(),
               "started": t.started})
    });
    let recent: Vec<String> = own.last().map(|t| t.steps()).unwrap_or_default();
    let m = local_server::status();
    json!({
        "place": place(std::env::var("LUMINITE_LINK_PLACE").ok().as_deref()),
        "busy": !own.is_empty(),
        "turn": turn,
        "recent": recent,
        "workspace": settings::s(&st, &["workspace"]),
        "model": {"running": m["state"] == "ready", "name": m["name"], "state": m["state"], "vision": local_server::sees()},
        "allow": {"delegate": delegate_ok, "host": host_ok},
        "task_level": level,
        "hosting": host::state(),
        "tasks": delegate::list(),
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// Run f with `character` pinned (conversation files are per character).
pub fn with_character<T>(character: &str, f: impl FnOnce() -> T) -> T {
    let before = paths::pinned_character();
    paths::pin_character(Some(character.to_string()));
    let out = f();
    paths::pin_character(before);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pi_says_its_the_pi() {
        assert_eq!(place(Some("pi")), "pi");
        assert_eq!(place(None), "pc");
        assert_eq!(place(Some("laptop")), "pc");
        assert!(matches!(presence()["place"].as_str(), Some("pc" | "pi")));
    }
}
