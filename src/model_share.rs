//! Sharing this PC's model with Lumilite on the Pi, and the Pi's side of it: use the PC's model while it's there.
//!
//! The PC (settings `model_share.enabled`): a second listener on 127.0.0.1:`model_share.port` (7181) with an
//! OpenAI-compatible face for the model this PC runs. `tailscale serve` on the PC puts it on the tailnet over https;
//! nothing here listens beyond loopback. Every request carries `Authorization: Bearer <token>`: the token is made here
//! the first time sharing is switched on, kept in the key store ("model_share"), and shown in Settings to copy to the
//! Pi. It never starts the model: "available" means the model is running here, as the user started it.
//!
//! The Pi (settings `pc_model.url`, the token in its key store as "pc_model"): before a model call that would go to
//! NIM, ask the PC's /health (cached briefly); while it answers, the call goes to the PC instead. Otherwise NIM, as set.
//! A PC that starts in Windows or Linux is two addresses with a token each: `pc_model.url` may hold several, with spaces
//! between, and the key file several tokens, a line each. Whichever system is running answers.

use crate::{keystore, local_server, net, settings, sys};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const SECRET: &str = "model_share";
pub const PI_SECRET: &str = "pc_model";
const PORT: u16 = 7181;

static LISTENING: AtomicU16 = AtomicU16::new(0);

fn enabled(st: &Value) -> bool {
    st["model_share"]["enabled"].as_bool() == Some(true)
}

fn port(st: &Value) -> u16 {
    st["model_share"]["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 1024).unwrap_or(PORT)
}

/// Make the token if there isn't one yet. Called when sharing is switched on.
pub fn ensure_token() -> Result<(), String> {
    if keystore::get_secret(SECRET).is_empty() {
        let t: String = sys::random_bytes(32).iter().map(|b| format!("{b:02x}")).collect();
        keystore::set_secret(SECRET, &t)?;
    }
    Ok(())
}

/// What Settings shows: on or off, where, whether the model is up, and (asked for) the token to copy.
pub fn status(with_token: bool) -> Value {
    let st = settings::load();
    let token = keystore::get_secret(SECRET);
    json!({
        "enabled": enabled(&st), "port": port(&st), "listening": LISTENING.load(Ordering::Relaxed) != 0,
        "token_set": !token.is_empty(), "token": if with_token { token } else { String::new() },
        "model": local_server::endpoint().map(|(_, m)| m),
    })
}

/// Start the listener if sharing is on and it isn't running yet (at start, and when switched on). Switching off
/// leaves it listening but refusing: tiny_http has no clean stop, and a refusal is all the Pi needs to see.
pub fn apply() {
    let st = settings::load();
    if !enabled(&st) || LISTENING.load(Ordering::Relaxed) != 0 {
        return;
    }
    let p = port(&st);
    match tiny_http::Server::http(format!("127.0.0.1:{p}")) {
        Ok(server) => {
            LISTENING.store(p, Ordering::Relaxed);
            sys::log(&format!("model share: listening on 127.0.0.1:{p}"));
            let _ = std::thread::Builder::new().name("model-share".into()).spawn(move || {
                for req in server.incoming_requests() {
                    std::thread::spawn(move || handle(req));
                }
            });
        }
        Err(e) => sys::log(&format!("model share: couldn't listen on 127.0.0.1:{p}: {e}")),
    }
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn reply(req: tiny_http::Request, code: u16, v: Value) {
    let h = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
    let _ = req.respond(tiny_http::Response::from_string(v.to_string()).with_status_code(code).with_header(h));
}

fn handle(mut req: tiny_http::Request) {
    let st = settings::load();
    if !enabled(&st) {
        return reply(req, 503, json!({"error": "sharing is off on the PC"}));
    }
    let token = keystore::get_secret(SECRET);
    let given = req.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.as_str().to_string()).unwrap_or_default();
    let given = given.strip_prefix("Bearer ").unwrap_or("").trim();
    if token.is_empty() || !same(given.as_bytes(), token.as_bytes()) {
        return reply(req, 401, json!({"error": "wrong or missing token"}));
    }
    let path = req.url().split('?').next().unwrap_or("").to_string();
    let Some((url, model)) = local_server::endpoint() else {
        return reply(req, 503, json!({"error": local_server::not_running()}));
    };
    match (req.method().as_str(), path.as_str()) {
        ("GET", "/health") => reply(req, 200, json!({"ok": true, "model": model, "vision": local_server::sees()})),
        ("GET", "/v1/models") => reply(req, 200, json!({"object": "list", "data": [{"id": model, "object": "model"}]})),
        ("POST", "/v1/chat/completions") => {
            let mut raw = String::new();
            if req.as_reader().take(32 << 20).read_to_string(&mut raw).is_err() {
                return reply(req, 400, json!({"error": "couldn't read the request"}));
            }
            let Ok(mut body) = serde_json::from_str::<Value>(&raw) else {
                return reply(req, 400, json!({"error": "the request isn't JSON"}));
            };
            body["model"] = json!(model);
            // a plain reasoning_effort, in the shape this model takes (as Host does for Lumi)
            crate::llm::Client::new("local", &url, &model, "").shape_thinking(&mut body);
            let r = match net::post_json(net::Profile::Model, &format!("{url}/chat/completions"), &[], &body) {
                Ok(r) => r,
                Err(e) => return reply(req, 502, json!({"error": e.to_string()})),
            };
            pass_on(req, r);
        }
        _ => reply(req, 404, json!({"error": "not here"})),
    }
}

/// The model's answer as it comes, chunk by chunk (a stream stays a stream).
fn pass_on(req: tiny_http::Request, r: net::Response) {
    let code = net::status(&r);
    let ctype = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/json").to_string();
    let mut w = req.into_writer();
    let head = format!("HTTP/1.1 {code} OK\r\nContent-Type: {ctype}\r\nTransfer-Encoding: chunked\r\nCache-Control: no-store\r\n\r\n");
    if w.write_all(head.as_bytes()).is_err() {
        return;
    }
    let mut body = r.into_body().into_reader();
    let mut buf = vec![0u8; 16 << 10];
    loop {
        match body.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let ok = w.write_all(format!("{n:x}\r\n").as_bytes()).is_ok()
                    && w.write_all(&buf[..n]).is_ok()
                    && w.write_all(b"\r\n").and_then(|_| w.flush()).is_ok();
                if !ok {
                    return; // the Pi went away; the model finishes on its own
                }
            }
        }
    }
    let _ = w.write_all(b"0\r\n\r\n").and_then(|_| w.flush());
}

// ---------------------------------------------------------------- the Pi's side

/// The PC's model (address with /v1, its name, the token) while it answers; asked at most every 30 seconds.
static SEEN: LazyLock<Mutex<Option<(Instant, Option<(String, String, String)>)>>> = LazyLock::new(|| Mutex::new(None));
/// Whether the PC's model, as last asked, can see images (its /health says so; older PCs don't, so false).
static PC_SEES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True while the PC's model is the one answering and it has its picture reader loaded.
pub fn pc_sees(st: &Value) -> bool {
    pc_model(st).is_some() && PC_SEES.load(Ordering::Relaxed)
}

/// The addresses in what was typed: spaces, commas or new lines between them.
pub fn addresses(text: &str) -> Vec<String> {
    let split = text.split(|c: char| c.is_whitespace() || c == ',');
    split.map(|u| u.trim_end_matches('/').to_string()).filter(|u| !u.is_empty()).collect()
}

/// Ask one address for its model. Of several tokens, the one it takes: the others get "wrong token" (401).
fn ask(base: &str, tokens: &[String]) -> Option<(Value, String)> {
    for token in tokens {
        let auth = format!("Bearer {token}");
        let mut r = net::get(net::Profile::Probe, &format!("{base}/health"), &[("Authorization", &auth)]).ok()?;
        match net::status(&r) {
            200 => return Some((serde_json::from_str(&net::text(&mut r)).ok()?, token.clone())),
            401 => continue,
            _ => return None,
        }
    }
    None
}

pub fn pc_model(st: &Value) -> Option<(String, String, String)> {
    let bases = addresses(st["pc_model"]["url"].as_str().unwrap_or(""));
    if bases.is_empty() {
        return None;
    }
    let secret = keystore::get_secret(PI_SECRET);
    let tokens: Vec<String> = secret.split_whitespace().map(String::from).collect();
    if tokens.is_empty() {
        return None;
    }
    let mut seen = SEEN.lock().unwrap();
    if let Some((at, v)) = seen.as_ref() {
        if at.elapsed() < Duration::from_secs(30) {
            return v.clone();
        }
    }
    // all at once, and the first to answer: the system that isn't running only times out
    let (tx, rx) = std::sync::mpsc::channel();
    for base in bases {
        let (tx, tokens) = (tx.clone(), tokens.clone());
        std::thread::spawn(move || {
            let found = ask(&base, &tokens).and_then(|(v, token)| {
                let m = v["model"].as_str()?.to_string();
                Some((v["vision"].as_bool() == Some(true), (format!("{base}/v1"), m, token)))
            });
            let _ = tx.send(found);
        });
    }
    drop(tx);
    let health = rx.iter().flatten().next();
    PC_SEES.store(health.as_ref().is_some_and(|h| h.0), Ordering::Relaxed);
    let found = health.map(|h| h.1);
    let was = seen.as_ref().map(|(_, v)| v.is_some());
    if was != Some(found.is_some()) {
        sys::log(&match &found {
            Some((_, m, _)) => format!("model: the PC's {m} is there, using it"),
            None => "model: the PC's model isn't answering, using NIM".into(),
        });
    }
    *seen = Some((Instant::now(), found.clone()));
    found
}

/// Settings' view on the Pi: is the PC's model in use right now?
pub fn pc_status(st: &Value) -> Value {
    let set = !st["pc_model"]["url"].as_str().unwrap_or("").is_empty();
    *SEEN.lock().unwrap() = None; // someone is looking: ask now, not as it was half a minute ago
    let now = pc_model(st);
    json!({"set": set, "token": !keystore::get_secret(PI_SECRET).is_empty(), "using": now.as_ref().map(|(_, m, _)| m.clone())})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_compare() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"abcd"));
        assert!(!same(b"", b"a"));
    }

    /// Two systems of one PC, each with its own token: the one running is used, with the token it takes.
    #[test]
    fn whichever_system_answers() {
        let serve = |token: &'static str, model: &'static str| {
            let s = std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
            let (at, run) = (format!("http://{}", s.server_addr()), s.clone());
            std::thread::spawn(move || {
                for req in run.incoming_requests() {
                    let ok = req.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str() == format!("Bearer {token}"));
                    reply(req, if ok { 200 } else { 401 }, json!({"ok": ok, "model": model, "vision": false}));
                }
            });
            (at, s)
        };
        let (win, s1) = serve("token-w", "on-windows");
        let (lin, s2) = serve("token-l", "on-linux");
        let tokens: Vec<String> = ["token-w", "token-l"].map(String::from).to_vec();
        assert_eq!(ask(&win, &tokens).map(|(v, t)| (v["model"].clone(), t)), Some((json!("on-windows"), "token-w".into())));
        assert_eq!(ask(&lin, &tokens).map(|(v, t)| (v["model"].clone(), t)), Some((json!("on-linux"), "token-l".into())));
        assert!(ask(&lin, &tokens[..1].to_vec()).is_none());
        assert!(ask("http://127.0.0.1:1", &tokens).is_none());
        s1.unblock();
        s2.unblock();
        assert_eq!(addresses(" https://a:7443/ https://b:7443\n,"), ["https://a:7443", "https://b:7443"]);
        assert!(addresses("  ").is_empty());
    }

    #[test]
    fn port_falls_back() {
        assert_eq!(port(&json!({})), PORT);
        assert_eq!(port(&json!({"model_share": {"port": 80}})), PORT);
        assert_eq!(port(&json!({"model_share": {"port": 7200}})), 7200);
    }

    #[test]
    fn no_pc_model_without_an_address() {
        assert!(pc_model(&json!({})).is_none());
    }
}
