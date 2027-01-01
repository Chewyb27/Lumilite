//! A personal link to the user's own companion server (Lumi). Dormant unless LUMINITE_LUMI_LINK=1 is set on this PC:
//! without it nothing here shows or runs.
//!
//! A character marked `lumi_link: true` is her. She talks through whatever model is chosen for her here, but her
//! prompt, memories, knowledge base and journal come from her server (POST /api/nite/context, and her MCP server as
//! `lumi`), what's said goes back to it (/api/nite/said), she wears her current outfit (/api/nite/avatar), and her
//! body copies what her body there is doing (the /api/nite/pose relay, passed on to the window as a stream).
//! Settings: `lumi_link.url` (shared); the passcode is in the keystore.

pub mod delegate;
pub mod host;
pub mod socket;

use crate::{characters, keystore, net, paths, settings, sys};
use serde_json::{Value, json};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const SECRET: &str = "lumi_link";
const MAX_AVATAR: u64 = 200 << 20;

pub fn enabled() -> bool {
    std::env::var("LUMINITE_LUMI_LINK").as_deref() == Ok("1")
}

/// Is this (merged) settings value hers?
pub fn is_linked(st: &Value) -> bool {
    enabled() && st["lumi_link"].as_bool() == Some(true)
}

fn base(st: &Value) -> Option<String> {
    let u = st["lumi_link_url"].as_str().unwrap_or("").trim().trim_end_matches('/').to_string();
    if u.starts_with("http://") || u.starts_with("https://") { Some(u) } else { None }
}

fn passcode() -> String {
    keystore::get_secret(SECRET)
}

fn headers(code: &str) -> Vec<(&'static str, &str)> {
    vec![("X-Lumi-Passcode", code)]
}

fn headers_owned(code: &str) -> Vec<(&'static str, String)> {
    vec![("X-Lumi-Passcode", code.to_string())]
}

// ---------------------------------------------------------------- her prompt

/// Her last prompt, for when her server can't be reached (she's still herself, just without this turn's recall).
fn cache_file() -> std::path::PathBuf {
    paths::char_dir().join("lumi_prompt.txt")
}

/// (system, turn): her prompt, and what she recalls for this message. Err only if there's nothing at all to go on.
/// `conv`: the conversation it's for. Her prompt opens every request in it, so it has to stay the same from one
/// message to the next, or the model on this PC reads the whole conversation again (voice_for).
pub fn context(st: &Value, message: &str, conv: &str) -> Result<(String, String), String> {
    let url = base(st).ok_or("her server's address isn't set")?;
    let code = passcode();
    let fetched = net::post_json(net::Profile::Normal, &format!("{url}/api/nite/context"), &headers(&code), &json!({"message": message}))
        .map_err(|e| e.to_string())
        .and_then(|mut r| match net::status(&r) {
            200 => net::json(&mut r).ok_or_else(|| "her server answered with something that isn't JSON".to_string()),
            401 => Err("her server refused the passcode".into()),
            s => Err(format!("her server answered {s}")),
        });
    match fetched {
        Ok(v) => {
            let mut system = v["system"].as_str().unwrap_or("").to_string();
            // how she talks at home, so the model answering here sounds like her (her server sends a few replies)
            let voice: Vec<&str> = v["voice"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            system.push_str(&voice_for(conv, &voice));
            let _ = paths::write_atomic_bytes(&cache_file(), system.as_bytes());
            Ok((system, v["turn"].as_str().unwrap_or("").to_string()))
        }
        Err(e) => {
            sys::log(&format!("lumi link: context: {e}"));
            let cached = std::fs::read_to_string(cache_file()).unwrap_or_default();
            if cached.is_empty() {
                return Err(e);
            }
            Ok((cached, format!("(Your server couldn't be reached just now ({e}), so nothing was recalled for this message and your memory tools may fail.)")))
        }
    }
}

/// The examples of how she talks, as a conversation got them first. Her server sends her latest replies each time;
/// taking the new ones into the prompt changed its opening whenever she'd said something at home, and everything
/// after them (the work rules, the whole conversation) was read again. A conversation keeps the ones it started with.
fn voice_for(conv: &str, latest: &[&str]) -> String {
    static KEPT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let mut kept = KEPT.lock().unwrap();
    if let Some((_, v)) = kept.iter().find(|(c, _)| c == conv) {
        return v.clone();
    }
    if latest.is_empty() {
        return String::new(); // not kept: the next message may bring some
    }
    let v = format!(
        "\n\n[How you talk -- a few of your own recent replies at home, for your voice, not to repeat:]\n{}",
        latest.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n")
    );
    if kept.len() >= 32 {
        kept.remove(0);
    }
    kept.push((conv.to_string(), v.clone()));
    v
}

/// What a turn did, from its steps (turns.rs), as short lines for her stream: the tools, not the thinking.
pub fn did_from(steps: &[String]) -> Vec<String> {
    steps.iter().filter(|s| !(s.as_str() == "thinking" || s.starts_with("writing ("))).take(10).cloned().collect()
}

/// After a reply: the exchange goes back to her server, in the background, with what she did here (`did`, short
/// lines) and what she thought (`thought`), so it's her own day there too, not a transcript she overheard.
pub fn said(st: &Value, user: &str, reply: &str, did: &[String], thought: Option<&str>) {
    let Some(url) = base(st) else { return };
    let body = json!({"user": user, "reply": reply, "did": did, "thought": thought.unwrap_or("")});
    std::thread::spawn(move || {
        let code = passcode();
        if let Err(e) = net::post_json(net::Profile::Normal, &format!("{url}/api/nite/said"), &headers(&code), &body) {
            sys::log(&format!("lumi link: said: {e}"));
        }
    });
}

// ---------------------------------------------------------------- her mind map

/// Her real mind map while she's the active character: GET /api/mind/<what> from her server (the same shapes
/// mindviz.rs serves, so the map draws it as it is). None when the active character isn't her.
pub fn mind(st: &Value, what: &str, query: &str) -> Option<Result<Value, String>> {
    if !is_linked(st) || !matches!(what, "nodes" | "graph" | "events" | "search") {
        return None;
    }
    let url = base(st)?;
    let code = passcode();
    let q = if query.is_empty() { String::new() } else { format!("?{query}") };
    Some(
        net::get(net::Profile::Normal, &format!("{url}/api/mind/{what}{q}"), &headers(&code))
            .map_err(|e| e.to_string())
            .and_then(|mut r| match net::status(&r) {
                200 => net::json(&mut r).ok_or_else(|| "her server answered with something that isn't JSON".to_string()),
                s => Err(format!("her server answered {s}")),
            }),
    )
}

// ---------------------------------------------------------------- her tools

/// Her own tools (memory, knowledge base, journal, body...) from her MCP server; only the ones that make sense here.
const TOOLS: &[&str] = &[
    "search_memories", "list_memories", "search_knowledge_base", "recall_journal", "get_personality_sheet", "look_around",
    "what_am_i_doing", "do_activity", "stop_activity", "move_body", "perform_movement", "gesture", "body_goal",
    "change_outfit", "list_avatars", "mind_ideas", "get_weather", "sing_song",
];
const READ_ONLY: &[&str] =
    &["search_memories", "list_memories", "search_knowledge_base", "recall_journal", "get_personality_sheet", "look_around", "what_am_i_doing", "list_avatars", "get_weather"];

pub fn mcp_server(st: &Value) -> Option<crate::mcp::ServerCfg> {
    if !is_linked(st) {
        return None;
    }
    let url = base(st)?;
    Some(crate::mcp::ServerCfg {
        id: "lumi".into(),
        name: "Your own mind and body".into(),
        transport: "http".into(),
        url: format!("{url}/mcp/"),
        read_only: READ_ONLY.iter().map(|s| s.to_string()).collect(),
        hint: "your memories, knowledge base and journal, and your body (it's the same body your avatar here shows)".into(),
        headers: vec![("X-Lumi-Passcode".into(), passcode())],
        only: TOOLS.iter().map(|s| s.to_string()).collect(),
        promote: vec![],
    })
}

// ---------------------------------------------------------------- setup and her avatar

/// What the window needs: whether the link exists at all, where it points, whether the passcode is set, and which
/// character is her.
pub fn status(st: &Value) -> Value {
    if !enabled() {
        return Value::Null;
    }
    let her = characters::list_ids().into_iter().find(|id| characters::read(id)["lumi_link"].as_bool() == Some(true));
    let active = her.as_deref() == Some(paths::active_character().as_str());
    let (delegate, host_ok, level) = socket::share(st);
    json!({"url": st["lumi_link_url"].as_str().unwrap_or(""), "passcode": !passcode().is_empty(), "character": her, "active": active,
           "connected": socket::connected(), "mode": socket::mode(), "hosting": host::state(),
           "share": {"delegate": delegate, "host": host_ok, "task_level": level}, "tasks": delegate::list()})
}

/// Save the address and passcode (empty passcode: keep the one saved), check them, and make her character if there
/// isn't one yet. Returns her id.
pub fn setup(url: &str, code: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("The address must start with http:// or https://".into());
    }
    if !code.is_empty() {
        keystore::set_secret(SECRET, code)?;
    }
    let code = passcode();
    let r = net::get(net::Profile::Normal, &format!("{url}/api/nite/pose/status"), &headers(&code)).map_err(|e| format!("Couldn't reach her server: {e}"))?;
    match net::status(&r) {
        200 => {}
        401 => return Err("Her server refused that passcode.".into()),
        s => return Err(format!("Her server answered {s} (is it new enough to have the link?)")),
    }
    settings::update(&json!({"lumi_link_url": url}))?;
    if let Some(id) = characters::list_ids().into_iter().find(|id| characters::read(id)["lumi_link"].as_bool() == Some(true)) {
        return Ok(id);
    }
    let id = characters::create_from(None, "Lumi")?;
    let mut c = characters::read(&id);
    c["lumi_link"] = json!(true);
    c["pronouns"] = json!("she/her");
    c["palette"] = json!("neri");
    c["tagline"] = json!("It's me.");
    characters::write(&id, &c)?;
    Ok(id)
}

/// Fetch her current outfit into her folder if it changed. Ok(true) when a new file was written.
pub fn refresh_avatar(id: &str) -> Result<bool, String> {
    let st = settings::load();
    let url = base(&st).ok_or("her server's address isn't set")?;
    let mut c = characters::read(id);
    if c["lumi_link"].as_bool() != Some(true) {
        return Err("that character isn't linked".into());
    }
    let have = c["lumi_avatar_tag"].as_str().unwrap_or("").to_string();
    let file = paths::characters_dir().join(id).join("avatars").join("avatar.vrm");
    let have = if file.is_file() { have } else { String::new() };
    let code = passcode();
    let q: String = url::form_urlencoded::byte_serialize(have.as_bytes()).collect();
    let mut r = net::get(net::Profile::Download, &format!("{url}/api/nite/avatar?gpu=1&have={q}"), &headers(&code)).map_err(|e| e.to_string())?;
    match net::status(&r) {
        304 => return Ok(false),
        200 => {}
        s => return Err(format!("her server answered {s}")),
    }
    let tag = r.headers().get("x-avatar-tag").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let data = net::bytes(&mut r, MAX_AVATAR).map_err(|e| e.to_string())?;
    if !data.starts_with(b"glTF") {
        return Err("her avatar isn't a VRM file".into());
    }
    std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
    paths::write_atomic_bytes(&file, &data).map_err(|e| e.to_string())?;
    c["avatar"] = json!({"file": "avatar.vrm", "enabled": true, "rev": chrono::Utc::now().timestamp_millis()});
    c["lumi_avatar_tag"] = json!(tag);
    characters::write(id, &c)?;
    Ok(true)
}

// ---------------------------------------------------------------- her body: the relay, passed on to the window

struct Latest {
    seq: u64,
    frame: String,
    /// "connecting", "live", "no window of hers is open", an error...
    state: String,
}

static LATEST: LazyLock<(Mutex<Latest>, Condvar)> =
    LazyLock::new(|| (Mutex::new(Latest { seq: 0, frame: String::new(), state: "connecting".into() }), Condvar::new()));
static LISTENERS: AtomicUsize = AtomicUsize::new(0);
static WATCHING: Mutex<bool> = Mutex::new(false);

fn publish(frame: Option<String>, state: Option<&str>) {
    let (m, cv) = &*LATEST;
    let mut l = m.lock().unwrap();
    if let Some(f) = frame {
        l.frame = f;
    }
    if let Some(s) = state {
        l.state = s.to_string();
    }
    l.seq += 1;
    cv.notify_all();
}

/// One connection to her relay, as long as a window listens. Reconnects with a growing pause.
fn watch_loop() {
    let mut pause = 1u64;
    while LISTENERS.load(Ordering::SeqCst) > 0 {
        match watch_once() {
            Ok(()) => pause = 1,
            Err(e) => {
                publish(None, Some(&format!("not connected: {e}")));
                pause = (pause * 2).min(30);
            }
        }
        let until = Instant::now() + Duration::from_secs(pause);
        while Instant::now() < until && LISTENERS.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    *WATCHING.lock().unwrap() = false;
}

fn watch_once() -> Result<(), String> {
    use tungstenite::client::IntoClientRequest;
    use tungstenite::stream::MaybeTlsStream;
    let st = settings::load();
    let url = base(&st).ok_or("her server's address isn't set")?;
    let ws_url = format!("{}/api/nite/pose?role=watch", url.replacen("http", "ws", 1));
    let mut req = ws_url.into_client_request().map_err(|e| e.to_string())?;
    req.headers_mut().insert("X-Lumi-Passcode", passcode().parse().map_err(|_| "the passcode can't be sent".to_string())?);
    let (mut sock, _) = tungstenite::connect(req).map_err(|e| e.to_string())?;
    let tcp = match sock.get_mut() {
        MaybeTlsStream::Plain(s) => Some(&*s),
        MaybeTlsStream::Rustls(s) => Some(s.get_ref()),
        _ => None,
    };
    if let Some(t) = tcp {
        let _ = t.set_read_timeout(Some(Duration::from_millis(1000)));
    }
    publish(None, Some("connected"));
    let mut last_ping = Instant::now();
    while LISTENERS.load(Ordering::SeqCst) > 0 {
        match sock.read() {
            Ok(tungstenite::Message::Text(t)) => {
                let t = t.to_string();
                if t.contains("\"type\":\"hello\"") {
                    let none = t.contains("\"publishers\":0");
                    publish(None, Some(if none { "no window of hers is open" } else { "connected" }));
                } else {
                    publish(Some(t), Some("live"));
                }
            }
            Ok(tungstenite::Message::Close(_)) => return Err("her server closed the connection".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.to_string()),
        }
        if last_ping.elapsed() >= Duration::from_secs(1) {
            last_ping = Instant::now();
            sock.send(tungstenite::Message::Text("ping".into())).map_err(|e| e.to_string())?;
        }
    }
    let _ = sock.close(None);
    Ok(())
}

struct Listener;
impl Listener {
    fn new() -> Self {
        LISTENERS.fetch_add(1, Ordering::SeqCst);
        let mut w = WATCHING.lock().unwrap();
        if !*w {
            *w = true;
            std::thread::Builder::new().name("lumi-pose".into()).spawn(watch_loop).ok();
        }
        Listener
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        LISTENERS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Her body as server-sent events for the window: `{"type":"pose",...}` frames as they come, and
/// `{"type":"link","state":...}` when the connection changes. Ends when the window goes.
pub fn pose_stream(req: tiny_http::Request, extra_headers: &[(String, String)]) {
    let _listening = Listener::new();
    let mut w = req.into_writer();
    let mut head = String::from("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n");
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    if w.write_all(head.as_bytes()).and_then(|_| w.flush()).is_err() {
        return;
    }
    let mut send = |data: String| {
        let chunk = format!("{:x}\r\n{data}\r\n", data.len());
        w.write_all(chunk.as_bytes()).and_then(|_| w.flush()).is_ok()
    };
    let (m, cv) = &*LATEST;
    let mut seen = 0u64;
    let mut state = String::new();
    loop {
        let (frame, st) = {
            let l = m.lock().unwrap();
            let (l, _) = cv.wait_timeout_while(l, Duration::from_secs(10), |l| l.seq == seen).unwrap();
            if l.seq == seen {
                (None, None)
            } else {
                seen = l.seq;
                (Some(l.frame.clone()), Some(l.state.clone()))
            }
        };
        let mut out = String::new();
        if let Some(s) = st.filter(|s| *s != state) {
            out.push_str(&format!("data: {}\n\n", json!({"type": "link", "state": s})));
            state = s;
        }
        if let Some(f) = frame.filter(|f| !f.is_empty() && state == "live") {
            out.push_str(&format!("data: {f}\n\n"));
        }
        if out.is_empty() {
            out = ": waiting\n\n".into();
        }
        if !send(out) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dormant_without_the_switch() {
        // SAFETY: tests in this module don't run alongside others that read this variable
        unsafe { std::env::remove_var("LUMINITE_LUMI_LINK") };
        assert!(!is_linked(&json!({"lumi_link": true, "lumi_link_url": "http://x"})));
        assert!(mcp_server(&json!({"lumi_link": true, "lumi_link_url": "http://x"})).is_none());
        assert!(status(&json!({})).is_null());
        socket::start(); // returns at once: nothing connects without the switch
        assert!(!socket::connected());
    }

    #[test]
    fn a_conversation_keeps_the_voice_it_started_with() {
        let first = voice_for("voice-a", &["Hey you.", "I fixed the lamp."]);
        assert!(first.contains("- I fixed the lamp."));
        assert_eq!(voice_for("voice-a", &["Something newer."]), first);
        assert_eq!(voice_for("voice-a", &[]), first);
        assert!(voice_for("voice-b", &["Something newer."]).contains("Something newer."));
        assert_eq!(voice_for("voice-c", &[]), "");
        assert!(voice_for("voice-c", &["Now there is one."]).contains("Now there is one."));
    }

    #[test]
    fn did_leaves_out_the_thinking() {
        let steps = vec!["thinking".to_string(), "edit_file src/a.rs".into(), "writing (edit file)".into(), "run command".into()];
        assert_eq!(did_from(&steps), vec!["edit_file src/a.rs".to_string(), "run command".into()]);
    }

    #[test]
    fn only_an_http_address_counts() {
        assert_eq!(base(&json!({"lumi_link_url": "http://100.83.144.90:8080/"})).as_deref(), Some("http://100.83.144.90:8080"));
        assert!(base(&json!({"lumi_link_url": "ajpi:8080"})).is_none());
    }
}
