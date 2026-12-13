//! The Hermes engine: Hermes Agent (NousResearch, MIT) drives the work; the companion stays themselves and the user's
//! approvals stay in charge.
//!
//!   credential   gateless (loopback) dashboard: scrape window.__HERMES_SESSION_TOKEN__ from GET / -> /api/ws?token=
//!                login-gated dashboard: POST /auth/password-login, POST /api/auth/ws-ticket -> /api/ws?ticket=
//!   handshake    wait for event gateway.ready, then client.capabilities {server_requests: true}
//!   turn         session.create -> (config.set model) -> prompt.submit; events message.delta / tool.start /
//!                tool.complete / message.complete / status / error
//!   srq-approval routed through OUR approval manager; Hermes is only ever told "once" or "never"
//!   srq-sudo / secret / vault.* / connection / anything else: refused. Credentials are never handed to an agent.
//!   srq-clarify: answered empty (the companion asks the user directly in the reply).

use crate::agent::Emit;
use crate::approvals::{Gate, MANAGER, is_dangerous};
use crate::net::{self, Profile};
use crate::settings::s;
use crate::{events, keystore, persona};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

static TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"window\.__HERMES_SESSION_TOKEN__\s*=\s*"([^"]+)""#).unwrap());
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const TURN_TIMEOUT: Duration = Duration::from_secs(1800);

fn ws_base(base: &str) -> String {
    let u = url::Url::parse(base).ok();
    let scheme = if u.as_ref().map(|u| u.scheme()) == Some("https") { "wss" } else { "ws" };
    let netloc = u.map(|u| format!("{}{}", u.host_str().unwrap_or(""), u.port().map(|p| format!(":{p}")).unwrap_or_default())).unwrap_or_default();
    format!("{scheme}://{netloc}")
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

pub fn credential_url(st: &Value) -> Result<String, String> {
    let base = s(st, &["hermes", "url"]).trim_end_matches('/').to_string();
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err("Set the Hermes dashboard URL in Settings -> Engine (e.g. http://127.0.0.1:9119).".into());
    }
    let status = net::get(Profile::Normal, &format!("{base}/api/status"), &[]).ok().and_then(|mut r| if net::status(&r) == 200 { net::json(&mut r) } else { None });
    if let Some(stt) = status.filter(|v| v["auth_required"].as_bool().unwrap_or(false)) {
        let user = s(st, &["hermes", "username"]).to_string();
        let pw = keystore::get_secret("hermes");
        if user.is_empty() || pw.is_empty() {
            return Err("This Hermes dashboard needs a login: add the username in Settings -> Engine and the password under Keys.".into());
        }
        let providers: Vec<String> = stt["auth_providers"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect();
        let provider = {
            let p = s(st, &["hermes", "login_provider"]);
            if !p.is_empty() {
                p.to_string()
            } else if providers.iter().any(|x| x == "basic") || providers.is_empty() {
                "basic".into()
            } else {
                providers[0].clone()
            }
        };
        // the login sets a cookie the ticket request needs: one agent with a cookie jar is not available here, so
        // the session cookie is carried by hand
        let r = net::post_json(Profile::Normal, &format!("{base}/auth/password-login"), &[], &json!({"provider": provider, "username": user, "password": pw, "next": ""}))
            .map_err(|e| format!("Couldn't reach Hermes at {base} ({}). Is it running?", e.kind()))?;
        if net::status(&r) != 200 {
            return Err(format!("Hermes refused the login (HTTP {}).", net::status(&r)));
        }
        let cookies: Vec<String> = r.headers().get_all("set-cookie").iter().filter_map(|v| v.to_str().ok()).map(|c| c.split(';').next().unwrap_or("").to_string()).collect();
        let cookie = cookies.join("; ");
        let mut t = net::request(Profile::Normal, "POST", &format!("{base}/api/auth/ws-ticket"), &[("Cookie", &cookie)], Some(vec![]))
            .map_err(|e| format!("Hermes wouldn't give a connection ticket ({}).", e.kind()))?;
        let code = net::status(&t);
        let ticket = if code == 200 { net::json(&mut t).and_then(|v| v["ticket"].as_str().map(String::from)) } else { None };
        let ticket = ticket.ok_or(format!("Hermes wouldn't give a connection ticket (HTTP {code})."))?;
        return Ok(format!("{}/api/ws?ticket={}", ws_base(&base), enc(&ticket)));
    }
    let mut r = net::get(Profile::Normal, &format!("{base}/"), &[]).map_err(|e| format!("Couldn't reach Hermes at {base} ({}). Is it running?", e.kind()))?;
    let body = if net::status(&r) == 200 { net::text(&mut r) } else { String::new() };
    let tok = TOKEN_RE.captures(&body).map(|c| c[1].to_string()).ok_or(format!("{base} answered, but it doesn't look like a Hermes dashboard."))?;
    Ok(format!("{}/api/ws?token={}", ws_base(&base), enc(&tok)))
}

fn set_read_timeout(ws: &WebSocket<MaybeTlsStream<TcpStream>>, d: Duration) {
    match ws.get_ref() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(Some(d));
        }
        MaybeTlsStream::Rustls(s) => {
            let _ = s.sock.set_read_timeout(Some(d));
        }
        _ => {}
    }
}

type EventFn = Box<dyn Fn(&str, &Value, Option<&str>) + Send>;

/// A small JSON-RPC client over the gateway WebSocket. One thread owns the socket: it reads (with a short timeout)
/// and sends whatever is queued.
struct Gateway {
    out: Sender<String>,
    pending: Arc<Mutex<HashMap<u64, Sender<Value>>>>,
    next: AtomicU64,
    ready: Receiver<()>,
    closed: Arc<AtomicBool>,
}

impl Gateway {
    fn connect(url: &str, on_event: EventFn) -> Result<Gateway, String> {
        let (mut ws, _) = tungstenite::connect(url).map_err(|e| format!("Couldn't connect to Hermes ({e})."))?;
        set_read_timeout(&ws, Duration::from_millis(100));
        let (out_tx, out_rx) = channel::<String>();
        let (ready_tx, ready_rx) = channel::<()>();
        let pending: Arc<Mutex<HashMap<u64, Sender<Value>>>> = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (p2, c2, reply) = (pending.clone(), closed.clone(), out_tx.clone());
        // carries the turn, so the approvals Hermes asks for reach the turn that is running
        crate::turns::spawn(move || {
            let mut said_ready = false;
            loop {
                while let Ok(m) = out_rx.try_recv() {
                    if m.is_empty() {
                        let _ = ws.close(None);
                        c2.store(true, Ordering::Relaxed);
                        return;
                    }
                    if ws.send(Message::Text(m.into())).is_err() {
                        c2.store(true, Ordering::Relaxed);
                        return;
                    }
                }
                match ws.read() {
                    Ok(Message::Text(t)) => {
                        let Ok(msg) = serde_json::from_str::<Value>(t.as_str()) else { continue };
                        if msg["method"] == "event" {
                            let p = &msg["params"];
                            let ty = p["type"].as_str().unwrap_or("");
                            if ty == "gateway.ready" && !said_ready {
                                said_ready = true;
                                let _ = ready_tx.send(());
                            }
                            on_event(ty, &p["payload"], p["session_id"].as_str());
                        } else if let Some(id) = msg["id"].as_u64().filter(|_| msg.get("method").is_none()) {
                            if let Some(tx) = p2.lock().unwrap().remove(&id) {
                                let _ = tx.send(msg);
                            }
                        } else if let Some(method) = msg["method"].as_str().and_then(|m| m.strip_prefix("srq-")) {
                            let (method, params, id, reply) = (method.to_string(), msg["params"].clone(), msg["id"].clone(), reply.clone());
                            crate::turns::spawn(move || {
                                let resp = match answer_request(&method, &params) {
                                    Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                                    Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": e.chars().take(200).collect::<String>()}}),
                                };
                                let _ = reply.send(resp.to_string());
                            });
                        }
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
            c2.store(true, Ordering::Relaxed);
            p2.lock().unwrap().clear();
        });
        Ok(Gateway { out: out_tx, pending, next: AtomicU64::new(1), ready: ready_rx, closed })
    }

    fn rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        let _ = self.out.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string());
        let msg = rx.recv_timeout(RPC_TIMEOUT).map_err(|_| format!("Hermes didn't answer {method}."))?;
        if let Some(err) = msg.get("error").filter(|e| !e.is_null()) {
            return Err(format!("Hermes: {}", err["message"].as_str().map(String::from).unwrap_or_else(|| err.to_string())));
        }
        Ok(msg.get("result").cloned().unwrap_or(json!({})))
    }

    fn close(&self) {
        let _ = self.out.send(String::new());
    }
}

/// What we tell Hermes when it asks something mid-turn.
fn answer_request(method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "approval" => {
            let command = params["command"].as_str().unwrap_or("").to_string();
            let desc = params["description"].as_str().unwrap_or("");
            let summary: String = format!("Hermes wants to: {}", if desc.is_empty() { &command } else { desc }).chars().take(300).collect();
            let g = Gate { tool: "hermes_action", summary, detail: command.clone(), key: command.clone(), dangerous: is_dangerous(&command), refuse: String::new() };
            Ok(json!({"choice": if MANAGER.check(&g).is_ok() { "once" } else { "never" }}))
        }
        "clarify" => Ok(json!({"answers": {}})),
        _ => Err(format!("{method} requests are refused: credentials and connections stay with the user.")),
    }
}

fn provider_id(kind: &str) -> Option<&'static str> {
    match kind {
        "nim" => Some("nvidia"),
        "ollama" => Some("ollama"),
        "openai" => Some("openrouter"),
        _ => None,
    }
}

#[derive(Default)]
struct TurnState {
    text: String,
    final_text: Option<String>,
    error: Option<String>,
    tools: Vec<Value>,
    session: Option<String>,
    done: bool,
    ts: persona::ThoughtStream,
    tool_started: HashMap<String, Instant>,
}

/// One turn through Hermes. Returns (reply, thought, tools used).
/// `history` is the recent conversation so far ("the user:" / "you:" lines) -- Hermes sessions aren't
/// reused between turns, so without it the companion would only ever see the current message.
pub fn run(text: &str, history: &str, st: &Value, recalled: &[Value], emit: &Emit, cancel: &AtomicBool) -> Result<(String, Option<String>, Value), String> {
    let url = credential_url(st)?;
    let state: Arc<Mutex<TurnState>> = Arc::default();
    let (s2, e2) = (state.clone(), emit.clone());
    let on_event: EventFn = Box::new(move |ty: &str, payload: &Value, session: Option<&str>| {
        let mut stt = s2.lock().unwrap();
        if let (Some(mine), Some(theirs)) = (&stt.session, session) {
            if mine != theirs {
                return; // a subagent's events
            }
        }
        match ty {
            "message.delta" => {
                let clean = stt.ts.feed(payload["text"].as_str().unwrap_or(""));
                if !clean.is_empty() {
                    stt.text.push_str(&clean);
                    e2(json!({"type": "text", "text": clean}));
                    events::emit("stream", json!({"chars": clean.len()}));
                }
            }
            "reasoning.delta" => e2(json!({"type": "phase", "phase": "thinking"})),
            "tool.generating" => e2(json!({"type": "phase", "phase": "writing", "tool": payload["name"]})),
            "tool.start" => {
                let name = payload["name"].as_str().unwrap_or("tool").to_string();
                let id = payload["tool_id"].as_str().map(String::from).unwrap_or_else(|| format!("{name}-{}", stt.tools.len()));
                stt.tools.push(json!({"name": name, "ok": true}));
                stt.tool_started.insert(id.clone(), Instant::now());
                let what = ["command", "path", "file_path", "query", "url", "pattern"].iter().find_map(|k| payload["args"][k].as_str()).unwrap_or("");
                let summary = if what.is_empty() { format!("Hermes: {name}") } else { format!("Hermes: {name} {}", what.chars().take(120).collect::<String>()) };
                e2(json!({"type": "tool", "phase": "start", "id": id, "name": name, "summary": summary}));
                events::emit("agent", json!({"type": "tool.start", "name": name}));
            }
            "tool.complete" => {
                let name = payload["name"].as_str().unwrap_or("tool").to_string();
                let id = payload["tool_id"].as_str().map(String::from).unwrap_or_else(|| {
                    stt.tool_started.keys().find(|k| k.starts_with(&format!("{name}-"))).cloned().unwrap_or_default()
                });
                let ms = payload["duration_s"].as_f64().map(|d| (d * 1000.0) as u64).or_else(|| stt.tool_started.remove(&id).map(|t| t.elapsed().as_millis() as u64)).unwrap_or(0);
                let result = match &payload["result"] {
                    Value::String(t) => t.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                let failed = payload["result"]["exit_code"].as_i64().is_some_and(|c| c != 0) || payload["result"]["error"].as_str().is_some_and(|e| !e.is_empty());
                e2(json!({"type": "tool", "phase": "end", "id": id, "name": name, "ok": !failed, "output": result.chars().take(4000).collect::<String>(), "ms": ms}));
                e2(json!({"type": "phase", "phase": "reading", "why": "result"}));
            }
            "status.update" => {
                let kind = payload["kind"].as_str().unwrap_or("");
                if kind == "compacting" || kind == "compressing" {
                    e2(json!({"type": "phase", "phase": "compacting", "detail": payload["text"]}));
                }
            }
            "message.complete" => {
                stt.final_text = payload["text"].as_str().map(String::from);
                stt.done = true;
                events::emit("agent", json!({"type": "message.complete"}));
            }
            "error" => {
                stt.error = Some(payload["message"].as_str().map(String::from).unwrap_or_else(|| payload.to_string()).chars().take(300).collect());
                stt.done = true;
            }
            "status" => {
                let state = payload["state"].as_str().unwrap_or("").to_lowercase();
                if state.contains("failed") || state.contains("canceled") || state.contains("rejected") {
                    if stt.error.is_none() {
                        stt.error = Some(format!("Hermes: {state}"));
                    }
                    stt.done = true;
                }
            }
            _ => {}
        }
    });
    let gw = Gateway::connect(&url, on_event)?;
    let result = (|| -> Result<(String, Option<String>, Value), String> {
        gw.ready.recv_timeout(Duration::from_secs(15)).map_err(|_| "Hermes connected but never said it was ready.".to_string())?;
        gw.rpc("client.capabilities", json!({"server_requests": true}))?;
        let session = gw.rpc("session.create", json!({}))?["session_id"].as_str().map(String::from);
        state.lock().unwrap().session = session.clone();
        let model = s(st, &["hermes", "model"]);
        if !model.is_empty() {
            let mut parts = vec![];
            if let Some(p) = provider_id(s(st, &["provider", "kind"])) {
                parts.extend(["--provider".to_string(), p.to_string()]);
            }
            parts.push(model.to_string());
            let effort = s(st, &["hermes", "effort"]);
            if !effort.is_empty() {
                parts.extend(["--reasoning".to_string(), effort.to_string()]);
            }
            let _ = gw.rpc("config.set", json!({"key": "model", "value": parts.join(" "), "session_id": session}));
        }
        let ws = crate::conversations::effective();
        let preamble = persona::system_prompt(st, &ws, recalled, false, false);
        let hist = if history.is_empty() { String::new() } else { format!("\n\n[CONVERSATION SO FAR -- earlier messages in this chat, not something just said]\n{history}") };
        let prompt = format!("[WHO YOU ARE -- speak as this character throughout]\n{preamble}\n\n[WORKSPACE] {}{hist}\n\n[YOUR USER SAYS]\n{text}", if ws.is_empty() { "(none)" } else { ws.as_str() });
        events::emit("agent", json!({"type": "prompt"}));
        emit(json!({"type": "phase", "phase": "reading", "why": "message", "model": if model.is_empty() { "Hermes" } else { model }}));
        gw.rpc("prompt.submit", json!({"session_id": session, "text": prompt}))?;
        let deadline = Instant::now() + TURN_TIMEOUT;
        loop {
            std::thread::sleep(Duration::from_millis(200));
            if state.lock().unwrap().done {
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = gw.rpc("session.interrupt", json!({"session_id": session}));
                state.lock().unwrap().text.push_str("(stopped)");
                break;
            }
            if gw.closed.load(Ordering::Relaxed) {
                return Err("The connection to Hermes dropped mid-turn.".into());
            }
            if Instant::now() > deadline {
                return Err("Hermes took too long on this one.".into());
            }
        }
        let mut stt = state.lock().unwrap();
        if let Some(e) = stt.error.clone() {
            return Err(e);
        }
        let tail = stt.ts.flush();
        if !tail.is_empty() {
            stt.text.push_str(&tail);
            emit(json!({"type": "text", "text": tail}));
        }
        let reply = stt.text.trim().to_string();
        let tools = json!(stt.tools);
        if reply.is_empty() {
            if let Some(f) = stt.final_text.clone() {
                let (r, thought) = persona::extract_thought(&f);
                let r = r.trim().to_string();
                emit(json!({"type": "text", "text": r}));
                return Ok((r, thought, tools));
            }
        }
        Ok((reply, stt.ts.thought.clone(), tools))
    })();
    let session = state.lock().unwrap().session.clone(); // not held across the call: the reader needs the lock
    if let Some(sess) = session {
        let _ = gw.rpc("session.close", json!({"session_id": sess}));
    }
    gw.close();
    result
}

pub fn check(st: &Value) -> Value {
    match credential_url(st) {
        Ok(_) => json!({"ok": true}),
        Err(e) => json!({"ok": false, "error": e}),
    }
}
