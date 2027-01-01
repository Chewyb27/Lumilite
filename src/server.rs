//! The local API the window talks to.
//!
//! Security model (the server can touch the user's files, so it is locked to this one window):
//!   * binds 127.0.0.1 only, on a random free port
//!   * every /api call needs X-LumiNite-Token: a random per-launch token handed to the window in the URL fragment
//!     (which browsers never send anywhere). Other web pages can't read it, and the custom header means a cross-site
//!     request can't even be sent without a CORS preflight, which this server never approves (no CORS headers).
//!   * the Host header must be our own loopback address (stops DNS rebinding)
//!   * secrets go in through /api/keys and never come back out; uploads are size-capped and saved under fixed names

use crate::settings::s;
use crate::{
    agent, animations, approvals, characters, checkpoints, conversations, discord, events, git_ui, gitdrv, hermes, keystore, llm, local_models, local_plan, local_server, lsp, mind_store, mindviz, paths, persona, settings, shots, storage, sys, tools,
    tts, turns, update, uploads, voice, voice_history, zonos,
};
use base64::Engine;
use serde_json::{Value, json};
use sha2::Digest;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{LazyLock, Mutex};
use tiny_http::{Header, Method, Request, Response, StatusCode};

/// The window's token: random per launch, unless LUMINITE_TOKEN_FILE names a file holding a fixed one (the Pi, where
/// Lumi's server proxies this UI into her Agent mode and adds the token itself, so a restart doesn't break it).
pub static TOKEN: LazyLock<String> = LazyLock::new(|| {
    if let Some(f) = std::env::var_os("LUMINITE_TOKEN_FILE") {
        match std::fs::read_to_string(&f).map(|t| t.trim().to_string()) {
            Ok(t) if t.len() >= 32 => return t,
            _ => sys::log(&format!("LUMINITE_TOKEN_FILE {} is missing or shorter than 32 characters -- using a random token", std::path::Path::new(&f).display())),
        }
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sys::random_bytes(32))
});
static PORT: AtomicU16 = AtomicU16::new(0);

/// Where to listen. Default: a random loopback port. LUMINITE_BIND=ip:port pins it (the Pi: its Docker bridge address,
/// reachable by Lumi's container and nothing outside the machine).
fn bind_addr() -> String {
    std::env::var("LUMINITE_BIND").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "127.0.0.1:0".into())
}

/// Host headers accepted: this port on loopback, the bound address, and LUMINITE_ALLOWED_HOSTS (comma-separated
/// host[:port], e.g. the name Lumi's proxy is reached by). Anything else is refused, which stops DNS rebinding.
static ALLOWED_HOSTS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let p = port();
    let mut v = vec![format!("127.0.0.1:{p}"), format!("localhost:{p}")];
    if let Some(ip) = bind_addr().rsplit_once(':').map(|(ip, _)| ip.to_string()).filter(|ip| ip != "127.0.0.1") {
        v.push(format!("{ip}:{p}"));
    }
    if let Ok(extra) = std::env::var("LUMINITE_ALLOWED_HOSTS") {
        v.extend(extra.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()));
    }
    v
});

/// Who may show this UI in a frame (CSP frame-ancestors). Default nobody; LUMINITE_FRAME_ANCESTORS lists origins,
/// e.g. Lumi's own address for her Agent mode.
static FRAME_ANCESTORS: LazyLock<String> = LazyLock::new(|| {
    let v: Vec<String> = std::env::var("LUMINITE_FRAME_ANCESTORS")
        .unwrap_or_default()
        .split([',', ' '])
        .map(str::trim)
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric() || ":/.-_".contains(c)))
        .map(String::from)
        .collect();
    if v.is_empty() { "'none'".into() } else { v.join(" ") }
});
pub static WINDOWED: AtomicBool = AtomicBool::new(false);
const MAX_AVATAR: usize = 100 * 1024 * 1024;
const SAMPLE_TEXT: &str = "Hi, it's {name}. I'm really looking forward to working on your code with you. Let's see what we can build together today.";

pub fn port() -> u16 {
    PORT.load(Ordering::Relaxed)
}

/// The address this server answers on, for the launch line (loopback unless LUMINITE_BIND moved it).
pub fn host() -> String {
    let ip = bind_addr().rsplit_once(':').map(|(ip, _)| ip.to_string()).unwrap_or_else(|| "127.0.0.1".into());
    let ip = if ip == "0.0.0.0" { "127.0.0.1".to_string() } else { ip };
    format!("{ip}:{}", port())
}

/// Start serving (a random loopback port unless LUMINITE_BIND says otherwise), in the background. Returns the port.
pub fn start() -> std::io::Result<u16> {
    let server = tiny_http::Server::http(bind_addr()).map_err(|e| std::io::Error::other(e.to_string()))?;
    let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(0);
    PORT.store(port, Ordering::Relaxed);
    std::thread::Builder::new()
        .name("api".into())
        .spawn(move || {
            for req in server.incoming_requests() {
                std::thread::spawn(move || handle(req));
            }
        })?;
    Ok(port)
}

/// Start this PC's model the way Settings has it set up: the button there, and Lumi's PC window (lumi_link/socket.rs).
pub fn start_local(use_for_chat: bool) -> Result<(), String> {
    let st = settings::load();
    let cfg = local_plan::Config::from_settings(&st);
    // what this setup would be with Lumilite's own engines stopped: they are about to be restarted
    let p = local_server::plan(&cfg);
    // Strata measures the card and memory and places the model itself; the estimate is llama.cpp's
    if p["fits"] != true && !crate::strata::wanted(&st, &cfg.model) {
        return Err("That setup doesn't fit in this PC's memory right now. Lower the context, move speech to the processor, or offload more.".into());
    }
    voice::stop_service();
    if cfg.model.is_empty() {
        local_server::stop();
    } else {
        local_server::start(&cfg)?;
        if use_for_chat {
            settings::update(&json!({"provider": {"kind": "local"}}))?;
        }
    }
    // speech after the model, on the device the setup says
    if s(&st, &["voice", "engine"]) == "chatterbox" && s(&st, &["local", "speech", "device"]) != "off" {
        std::thread::spawn(|| {
            local_server::wait_ready(std::time::Duration::from_secs(300));
            let _ = voice::start_service();
        });
    }
    Ok(())
}

// ---------------------------------------------------------------- responses
enum Out {
    Json(u16, Value),
    Bytes(u16, Vec<u8>, String),
    File(PathBuf, String),
    /// A turn's events from this index on, as server-sent events (turn_stream).
    Turn(std::sync::Arc<turns::Turn>, usize),
    /// Lumi's body as it moves (lumi_link.rs)
    #[cfg(feature = "lumi")]
    LumiPose,
}

fn ok(v: Value) -> Out {
    Out::Json(200, v)
}
fn bad(msg: impl Into<String>) -> Out {
    Out::Json(400, json!({"detail": msg.into()}))
}
fn err(code: u16, msg: impl Into<String>) -> Out {
    Out::Json(code, json!({"detail": msg.into()}))
}

static IMPORTMAP_HASH: LazyLock<String> = LazyLock::new(|| {
    // the browser hashes the script as parsed, and HTML parsing turns CRLF into LF
    let html = std::fs::read_to_string(paths::static_dir().join("index.html")).unwrap_or_default().replace("\r\n", "\n");
    let re = regex::Regex::new(r#"(?s)<script type="importmap">(.*?)</script>"#).unwrap();
    re.captures(&html)
        .map(|c| format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(c[1].as_bytes()))))
        .unwrap_or_default()
});

// 'wasm-unsafe-eval' and the blob: worker are the avatar texture decoder (KTX2Loader builds its worker from our own files)
fn security_headers(path: &str) -> Vec<(String, String)> {
    let _ = path;
    vec![
        ("X-Content-Type-Options".into(), "nosniff".into()),
        ("Referrer-Policy".into(), "no-referrer".into()),
        ("Cache-Control".into(), "no-store".into()),
        (
            "Content-Security-Policy".into(),
            format!(
                "default-src 'self'; script-src 'self' 'wasm-unsafe-eval' {}; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' blob:; frame-ancestors {}; object-src 'none'; base-uri 'none'; form-action 'none'",
                *IMPORTMAP_HASH, *FRAME_ANCESTORS
            ),
        ),
    ]
}

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap()
}

fn mime_for(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "md" | "txt" => "text/plain; charset=utf-8",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

fn respond(req: Request, path: &str, out: Out) {
    let mut headers: Vec<Header> = security_headers(path).iter().map(|(k, v)| header(k, v)).collect();
    let _ = match out {
        Out::Json(code, v) => {
            headers.push(header("Content-Type", "application/json"));
            let mut r = Response::from_data(serde_json::to_vec(&v).unwrap()).with_status_code(StatusCode(code));
            for h in headers {
                r.add_header(h);
            }
            req.respond(r)
        }
        Out::Bytes(code, data, mime) => {
            headers.push(header("Content-Type", &mime));
            let mut r = Response::from_data(data).with_status_code(StatusCode(code));
            for h in headers {
                r.add_header(h);
            }
            req.respond(r)
        }
        Out::File(p, mime) => match std::fs::File::open(&p) {
            Ok(f) => {
                headers.push(header("Content-Type", &mime));
                let mut r = Response::from_file(f);
                for h in headers {
                    r.add_header(h);
                }
                req.respond(r)
            }
            Err(_) => {
                let mut r = Response::from_string("{\"detail\":\"not found\"}").with_status_code(404);
                r.add_header(header("Content-Type", "application/json"));
                req.respond(r)
            }
        },
        Out::Turn(turn, from) => {
            turn_stream(req, &turn, from);
            Ok(())
        }
        #[cfg(feature = "lumi")]
        Out::LumiPose => {
            crate::lumi_link::pose_stream(req, &security_headers(path));
            Ok(())
        }
    };
}

// ---------------------------------------------------------------- requests
fn read_body(req: &mut Request, cap: usize) -> Result<Vec<u8>, Out> {
    let mut data = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    let r = req.as_reader();
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                data.extend_from_slice(&buf[..n]);
                if data.len() > cap {
                    return Err(err(413, format!("file is larger than {} MB", cap / (1024 * 1024))));
                }
            }
            Err(e) => return Err(bad(format!("couldn't read the request ({e})"))),
        }
    }
    Ok(data)
}

fn read_json(req: &mut Request) -> Result<Value, Out> {
    let body = read_body(req, 25 * 1024 * 1024)?;
    if body.is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(&body) {
        Ok(v) if v.is_object() => Ok(v),
        Ok(_) => Err(bad("expected a JSON object")),
        Err(_) => Err(bad("expected JSON")),
    }
}

fn query(url: &str) -> std::collections::HashMap<String, String> {
    url.split_once('?')
        .map(|(_, q)| {
            q.split('&')
                .filter_map(|kv| {
                    let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                    let dec = |s: &str| percent_encoding::percent_decode_str(&s.replace('+', " ")).decode_utf8_lossy().into_owned();
                    Some((dec(k), dec(v)))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn handle(mut req: Request) {
    let url = req.url().to_string();
    let path = url.split('?').next().unwrap_or("/").to_string();
    let host = req.headers().iter().find(|h| h.field.equiv("Host")).map(|h| h.value.as_str().to_string()).unwrap_or_default();
    if !ALLOWED_HOSTS.contains(&host.to_lowercase()) {
        return respond(req, &path, err(403, "wrong host"));
    }
    if path.starts_with("/api/") {
        let given = req.headers().iter().find(|h| h.field.equiv("X-LumiNite-Token")).map(|h| h.value.as_str().to_string()).unwrap_or_default();
        if !constant_eq(given.as_bytes(), TOKEN.as_bytes()) {
            return respond(req, &path, err(401, "not this window"));
        }
        let method = req.method().clone();
        let q = query(&url);
        let parts: Vec<String> = path.trim_start_matches("/api/").split('/').map(|s| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()).collect();
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let out = match route(&mut req, &method, &parts, &q) {
            Ok(o) => o,
            Err(o) => o,
        };
        return respond(req, &path, out);
    }
    if req.method() != &Method::Get && req.method() != &Method::Head {
        return respond(req, &path, err(405, "method not allowed"));
    }
    // static files
    let rel = if path == "/" { "index.html".to_string() } else { percent_encoding::percent_decode_str(path.trim_start_matches('/')).decode_utf8_lossy().into_owned() };
    if rel.split(['/', '\\']).any(|seg| seg == ".." || seg.contains(':')) {
        return respond(req, &path, err(404, "not found"));
    }
    let file = paths::static_dir().join(&rel);
    let mime = mime_for(&file).to_string();
    respond(req, &path, Out::File(file, mime));
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn route(req: &mut Request, method: &Method, parts: &[&str], q: &std::collections::HashMap<String, String>) -> Result<Out, Out> {
    use Method::*;
    Ok(match (method, parts) {
        // ------------------------------------------------ state & settings
        (Get, ["state"]) => ok(state()),
        (Post, ["settings"]) => {
            let b = read_json(req)?;
            match settings::update(&b) {
                Ok(st) => ok(json!({"settings": st})),
                Err(e) => bad(e),
            }
        }
        (Post, ["setup", "stage"]) => {
            let b = read_json(req)?;
            let stage = b["stage"].as_str().unwrap_or("");
            if stage == "storage" && !paths::locations_chosen() {
                let _ = paths::save_locations(&paths::data_dir(), &paths::components_dir());
            }
            let st = settings::mark_stage(stage).map_err(bad)?;
            if stage == "personality" && persona::load_sheet().is_empty() && !s(&st, &["personality_seed"]).is_empty() {
                persona::save_sheet(s(&st, &["personality_seed"]), false);
            }
            ok(json!({"settings": st, "setup_complete": settings::setup_complete(&st)}))
        }
        (Post, ["keys"]) => {
            let b = read_json(req)?;
            let name = b["name"].as_str().unwrap_or("");
            if !keystore::NAMES.contains(&name) {
                return Err(bad("unknown key name"));
            }
            keystore::set_secret(name, b["value"].as_str().unwrap_or("")).map_err(|e| err(500, e))?;
            if name == "openai_compat" {
                let host = llm::host_of(s(&settings::load(), &["provider", "base_url"]));
                let _ = settings::update(&json!({"openai_key_host": host}));
            }
            ok(json!({"keys": keystore::status()}))
        }
        (Post, ["provider", "test"]) => ok(provider_test()),
        // ------------------------------------------------ Lumi (lumi_link.rs; dormant without its switch)
        #[cfg(feature = "lumi")]
        (_, ["lumi-link", ..]) if !crate::lumi_link::enabled() => return Err(err(404, "not found")),
        #[cfg(feature = "lumi")]
        (Get, ["lumi-link"]) => ok(crate::lumi_link::status(&settings::load())),
        // this PC's model for the Pi (model_share.rs): on/off, and the token to copy (only when asked for)
        #[cfg(feature = "lumi")]
        (Get, ["model-share"]) => ok(crate::model_share::status(false)),
        #[cfg(feature = "lumi")]
        (Post, ["model-share"]) => {
            let b = read_json(req)?;
            if let Some(on) = b["enabled"].as_bool() {
                if on {
                    crate::model_share::ensure_token().map_err(bad)?;
                }
                settings::update(&json!({"model_share": {"enabled": on}})).map_err(bad)?;
                crate::model_share::apply();
            }
            ok(crate::model_share::status(b["reveal"].as_bool().unwrap_or(false)))
        }
        // the Pi: where the PC's model is, and whether it's in use now
        #[cfg(feature = "lumi")]
        (Get, ["pc-model"]) => ok(crate::model_share::pc_status(&settings::load())),
        #[cfg(feature = "lumi")]
        (Post, ["pc-model"]) => {
            let b = read_json(req)?;
            let urls = crate::model_share::addresses(b["url"].as_str().unwrap_or(""));
            if urls.iter().any(|u| !u.starts_with("https://") && !u.starts_with("http://")) {
                return Err(bad("Each address must start with https://"));
            }
            settings::update(&json!({"pc_model": {"url": urls.join(" ")}})).map_err(bad)?;
            ok(crate::model_share::pc_status(&settings::load()))
        }
        #[cfg(feature = "lumi")]
        (Post, ["lumi-link"]) => {
            let b = read_json(req)?;
            let id = crate::lumi_link::setup(b["url"].as_str().unwrap_or(""), b["passcode"].as_str().unwrap_or("")).map_err(bad)?;
            let fetched = crate::lumi_link::refresh_avatar(&id);
            ok(json!({"character": id, "avatar": fetched.as_ref().map(|_| "ok").unwrap_or_else(|e| e.as_str()), "list": characters::list()}))
        }
        #[cfg(feature = "lumi")]
        (Post, ["lumi-link", "avatar"]) => {
            let id = paths::active_character();
            ok(json!({"changed": crate::lumi_link::refresh_avatar(&id).map_err(bad)?}))
        }
        #[cfg(feature = "lumi")]
        (Get, ["lumi-link", "pose"]) => Out::LumiPose,
        // what she may do here (Delegate, Host, what tasks may do); turning Host off here also takes the model back
        #[cfg(feature = "lumi")]
        (Post, ["lumi-link", "share"]) => {
            let b = read_json(req)?;
            let level = match b["task_level"].as_str() {
                Some(l @ ("read" | "edit" | "all")) => l,
                _ => return Err(bad("task_level must be read, edit or all")),
            };
            let host_ok = b["host"].as_bool().unwrap_or(false);
            settings::update(&json!({"lumi_link_share": {"delegate": b["delegate"].as_bool().unwrap_or(false), "host": host_ok, "task_level": level}}))
                .map_err(bad)?;
            if !host_ok && crate::lumi_link::host::paused() {
                crate::lumi_link::host::take_back();
            }
            ok(crate::lumi_link::status(&settings::load()))
        }
        #[cfg(feature = "lumi")]
        (Post, ["lumi-link", "take-back"]) => {
            crate::lumi_link::host::take_back();
            ok(crate::lumi_link::status(&settings::load()))
        }
        // ------------------------------------------------ connections to other programs (mcp.rs)
        (Get, ["mcp"]) => ok(crate::mcp::status(&settings::load())),
        // ------------------------------------------------ storage (where things go)
        (Get, ["sysmon"]) => ok(crate::sysmon::samples(q.get("since").and_then(|v| v.parse().ok()).unwrap_or(0))),
        (Get, ["storage"]) => ok(storage::status(q.get("measure").is_some_and(|v| v == "true"))),
        (Post, ["storage"]) => {
            let b = read_json(req)?;
            ok(storage::set(b["data"].as_str(), b["components"].as_str()).map_err(bad)?)
        }
        (Post, ["storage", "confirm"]) => {
            let b = read_json(req)?;
            ok(storage::confirm(b["data"].as_str().unwrap_or(""), b["components"].as_str().unwrap_or("")).map_err(bad)?)
        }
        (Post, ["pick-folder"]) => {
            let b = read_json(req)?;
            #[cfg(feature = "ui")]
            {
                let mut d = rfd::FileDialog::new().set_title(b["title"].as_str().unwrap_or("Choose a folder"));
                if let Some(start) = b["start"].as_str().filter(|s| Path::new(s).is_dir()) {
                    d = d.set_directory(start);
                }
                ok(json!({"path": d.pick_folder().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()}))
            }
            #[cfg(not(feature = "ui"))]
            // headless: no dialog -- the caller names the folder itself
            ok(json!({"path": b["start"].as_str().unwrap_or("").to_string()}))
        }
        (Post, ["reveal"]) => {
            let b = read_json(req)?;
            let target = match b["what"].as_str() {
                Some("data") => paths::data_dir(),
                Some("components") => paths::components_dir(),
                Some("logs") => voice::root(),
                Some("animations") => {
                    let _ = std::fs::create_dir_all(animations::dir());
                    animations::dir()
                }
                _ => return Err(bad("data, components or logs")),
            };
            sys::reveal(&target);
            ok(json!({"ok": true}))
        }
        // ------------------------------------------------ updates (update.rs)
        (Get, ["update"]) => ok(update::check(q.get("force").is_some_and(|v| v == "true"))),
        (Post, ["update", "install"]) => ok(update::install().map_err(bad)?),
        (Get, ["update", "progress"]) => ok(update::progress()),
        (Post, ["uninstall"]) => {
            // the installer's own uninstaller, next to the exe; this app closes so its files can be removed
            let un = paths::app_root().join("unins000.exe");
            if !un.is_file() {
                return Err(bad("This copy wasn't installed with the installer, so there's nothing to uninstall: just delete its folder."));
            }
            sys::command(&un).spawn().map_err(|e| err(500, e.to_string()))?;
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(500));
                crate::strata::shutdown(); // even when it's set to outlive the app: its files are going
                crate::close_down();
                std::process::exit(0);
            });
            ok(json!({"ok": true}))
        }
        (Get, ["task-times"]) => ok(std::fs::read_to_string(paths::data_dir().join("task_times.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))),
        (Post, ["task-times"]) => {
            let b = read_json(req)?;
            let (key, ms) = (b["key"].as_str().unwrap_or(""), b["ms"].as_f64().unwrap_or(-1.0));
            if key.is_empty() || key.len() > 120 || !(0.0..=86_400_000.0).contains(&ms) {
                return Err(bad("key and ms"));
            }
            let f = paths::data_dir().join("task_times.json");
            static LOCK: Mutex<()> = Mutex::new(());
            let _g = LOCK.lock().unwrap();
            let mut all: Value = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
            let mut list = all[key].as_array().cloned().unwrap_or_default();
            list.push(json!(ms.round()));
            let n = list.len();
            all[key] = json!(list[n.saturating_sub(15)..]);
            let _ = paths::write_atomic(&f, &all.to_string());
            ok(json!({"ok": true}))
        }
        // ------------------------------------------------ local models
        (Get, ["local", "scan"]) => ok(local_models::scan()),
        (Post, ["local", "ollama", "start"]) => ok(local_models::start_ollama()),
        (Post, ["local", "ollama", "pull"]) => {
            let b = read_json(req)?;
            if b["cancel"].as_bool().unwrap_or(false) {
                ok(local_models::cancel_pull())
            } else {
                ok(local_models::pull(b["model"].as_str().unwrap_or("")).map_err(bad)?)
            }
        }
        (Get, ["local", "ollama", "pull"]) => ok(local_models::pull_status()),
        // Settings -> This PC: the estimate for a setup (saved one, with any field overridden by the query), saving
        // it, downloading, starting and stopping the model Lumilite runs itself (local_plan.rs, local_server.rs)
        (Get, ["local", "plan"]) => {
            let mut cfg = local_plan::Config::from_settings(&settings::load());
            if let Some(v) = q.get("model") { cfg.model = v.clone(); }
            if let Some(v) = q.get("device").filter(|v| ["gpu", "split", "cpu"].contains(&v.as_str())) { cfg.device = v.clone(); }
            if let Some(v) = q.get("ctx").and_then(|v| v.parse::<u32>().ok()) { cfg.ctx = v.clamp(2048, 262_144); }
            if let Some(v) = q.get("cache").filter(|v| ["f16", "q8_0", "q4_0"].contains(&v.as_str())) { cfg.cache = v.clone(); }
            if let Some(v) = q.get("offload").and_then(|v| v.parse::<u32>().ok()) { cfg.offload = v.min(128); }
            if let Some(v) = q.get("speech").filter(|v| ["auto", "gpu", "cpu", "off"].contains(&v.as_str())) { cfg.speech = v.clone(); }
            if let Some(v) = q.get("vision") { cfg.vision = v == "1"; }
            ok(local_server::plan(&cfg))
        }
        (Post, ["local", "config"]) => {
            let b = read_json(req)?;
            ok(json!({"settings": settings::update(&json!({"local": b})).map_err(bad)?}))
        }
        (Post, ["local", "install"]) => {
            let b = read_json(req)?;
            if b["cancel"].as_bool().unwrap_or(false) {
                local_server::cancel_install();
            } else {
                local_server::install(b["model"].as_str().unwrap_or("")).map_err(bad)?;
            }
            ok(local_server::install_status())
        }
        (Post, ["local", "delete"]) => {
            let b = read_json(req)?;
            local_server::delete_model(b["model"].as_str().unwrap_or("")).map_err(bad)?;
            ok(json!({"ok": true}))
        }
        (Get, ["local", "status"]) => ok(json!({"server": local_server::status(), "install": local_server::install_status(), "speech": voice::service_status()})),
        (Post, ["local", "start"]) => {
            let b = read_json(req)?;
            start_local(b["use_for_chat"].as_bool().unwrap_or(false)).map_err(bad)?;
            ok(json!({"server": local_server::status()}))
        }
        // Strata, the other engine for Qwen4 (strata.rs): its download, and what the monitor shows
        (Post, ["local", "strata", "install"]) => {
            let b = read_json(req)?;
            if b["cancel"].as_bool().unwrap_or(false) {
                crate::strata::cancel_install();
            } else {
                crate::strata::install().map_err(bad)?;
            }
            ok(crate::strata::install_status())
        }
        (Get, ["local", "strata", "metrics"]) => ok(crate::strata::metrics()),
        (Get, ["local", "strata", "log"]) => ok(crate::strata::logs()),
        (Post, ["local", "stop"]) => {
            local_server::stop();
            ok(json!({"server": local_server::status()}))
        }
        // ------------------------------------------------ the Browser tab's page pane (src/browser.rs)
        (Post, ["browser", "open"]) => {
            let b = read_json(req)?;
            let conv = b["conversation"].as_str().unwrap_or("");
            let url = b["url"].as_str().unwrap_or("");
            let (x, y, w, h) = (b["x"].as_u64().unwrap_or(0) as u32, b["y"].as_u64().unwrap_or(0) as u32,
                                b["w"].as_u64().unwrap_or(0) as u32, b["h"].as_u64().unwrap_or(0) as u32);
            crate::sys::log(&format!("browser: open conv={conv} url={url} {x}x{h}@{x},{y}"));
            ok(crate::browser::open(conv, url, x, y, w, h).map_err(|e| { crate::sys::log(&format!("browser: open FAILED: {e}")); bad(e) })?)
        }
        (Post, ["browser", "navigate"]) => {
            let b = read_json(req)?;
            let conv = b["conversation"].as_str().unwrap_or("");
            let url = b["url"].as_str().unwrap_or("");
            crate::sys::log(&format!("browser: navigate conv={conv} url={url}"));
            ok(crate::browser::navigate(conv, url).map_err(|e| { crate::sys::log(&format!("browser: navigate FAILED: {e}")); bad(e) })?)
        }
        (Post, ["browser", "history"]) => {
            let b = read_json(req)?;
            ok(crate::browser::history(b["conversation"].as_str().unwrap_or(""), b["delta"].as_i64().unwrap_or(0).clamp(-1, 1) as i32).map_err(bad)?)
        }
        (Post, ["browser", "newtab"]) => {
            let b = read_json(req)?;
            let conv = b["conversation"].as_str().unwrap_or("");
            let url = b["url"].as_str().unwrap_or("");
            crate::sys::log(&format!("browser: newtab conv={conv} url={url}"));
            ok(crate::browser::new_tab(conv, url).map_err(|e| { crate::sys::log(&format!("browser: newtab FAILED: {e}")); bad(e) })?)
        }
        (Post, ["browser", "selecttab"]) => {
            let b = read_json(req)?;
            ok(crate::browser::select_tab(b["conversation"].as_str().unwrap_or(""),
                b["tab"].as_str().unwrap_or("")).map_err(bad)?)
        }
        (Post, ["browser", "closetab"]) => {
            let b = read_json(req)?;
            ok(crate::browser::close_tab(b["conversation"].as_str().unwrap_or(""),
                b["tab"].as_str().unwrap_or("")).map_err(bad)?)
        }
        (Post, ["browser", "bounds"]) => {
            let b = read_json(req)?;
            ok(crate::browser::bounds(b["conversation"].as_str().unwrap_or(""),
                b["x"].as_u64().unwrap_or(0) as u32, b["y"].as_u64().unwrap_or(0) as u32,
                b["w"].as_u64().unwrap_or(0) as u32, b["h"].as_u64().unwrap_or(0) as u32,
                b["visible"].as_bool().unwrap_or(false), b["seq"].as_u64().unwrap_or(0)).map_err(bad)?)
        }
        (Post, ["browser", "close"]) => {
            let b = read_json(req)?;
            ok(crate::browser::close(b["conversation"].as_str().unwrap_or("")).map_err(bad)?)
        }
        (Get, ["browser", "state"]) => {
            let conv = q.get("conversation").map(String::as_str).unwrap_or("");
            ok(crate::browser::state(conv).map_err(bad)?)
        }
        (Post, ["browser", "touch"]) => {
            let b = read_json(req)?;
            crate::browser::note_user_input(b["conversation"].as_str().unwrap_or(""));
            ok(json!({"ok": true}))
        }
        // ------------------------------------------------ workspace & git
        (Post, ["workspace"]) => {
            let b = read_json(req)?;
            let raw = b["path"].as_str().unwrap_or("").trim().trim_matches('"').to_string();
            if !raw.is_empty() && !Path::new(&raw).is_dir() {
                return Err(bad("That folder doesn't exist."));
            }
            let path = if raw.is_empty() { String::new() } else { std::fs::canonicalize(&raw).map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or(raw) };
            let st = settings::load();
            let mut recent: Vec<String> = vec![];
            for p in std::iter::once(path.clone()).chain(st["recent_workspaces"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from))) {
                if !p.is_empty() && !recent.contains(&p) && recent.len() < 8 {
                    recent.push(p);
                }
            }
            settings::update(&json!({"workspace": path, "recent_workspaces": recent})).map_err(bad)?;
            // the folder belongs to the conversation being worked in; settings keeps a copy as the fallback
            conversations::set_workspace(&path);
            ok(state())
        }
        (Get, ["git", "status"]) => {
            let ws = conversations::effective();
            if !gitdrv::is_repo(&ws) {
                ok(json!({"repo": false}))
            } else {
                match (gitdrv::status(&ws), gitdrv::log(&ws, 8)) {
                    (Ok(st), Ok(lg)) => ok(json!({"repo": true, "status": st, "log": lg})),
                    (Err(e), _) | (_, Err(e)) => ok(json!({"repo": true, "error": e.chars().take(300).collect::<String>()})),
                }
            }
        }
        // ------------------------------------------------ chat
        (Post, ["chat"]) => {
            let b = read_json(req)?;
            let mut text = b["text"].as_str().unwrap_or("").trim().to_string();
            let ids: Vec<String> = match &b["attachments"] {
                Value::Null => vec![],
                Value::Array(a) if a.len() <= uploads::MAX_FILES => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
                _ => return Err(bad(format!("You can attach up to {} files.", uploads::MAX_FILES))),
            };
            if ids.iter().any(|i| uploads::path_for(i).is_none()) {
                return Err(bad("unknown attachment"));
            }
            if text.is_empty() && !ids.is_empty() {
                text = if ids.len() == 1 { "Have a look at this.".into() } else { "Have a look at these.".into() };
            }
            if text.is_empty() {
                return Err(bad("say something"));
            }
            if text.chars().count() > 20000 {
                return Err(bad("that message is too long"));
            }
            // the turn belongs to this character and conversation, and carries on if the window switches away
            let character = paths::window_character();
            let ws = conversations::effective();
            let turn = turns::begin(&character, &conversations::active_id(), &ws).map_err(bad)?;
            let t = turn.clone();
            std::thread::spawn(move || {
                turns::enter(Some(t.clone()));
                if let Err(e) = agent::run_turn(&text, &t, &ids) {
                    t.emit(json!({"type": "error", "message": e}));
                }
                t.finish();
                turns::enter(None);
            });
            Out::Turn(turn, 0)
        }
        // ------------------------------------------------ checkpoints: what a turn changed, and putting it back
        (Get, ["checkpoints", id]) => ok(checkpoints::changes(id).map_err(bad)?),
        (Post, ["checkpoints", id, "revert"]) => {
            if agent::busy() {
                return Err(bad("A reply is still running here. Press Stop first, then put the files back."));
            }
            let b = read_json(req).unwrap_or(Value::Null);
            let only: Option<Vec<String>> = b["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(String::from)).collect());
            ok(checkpoints::revert(id, only.as_deref()).map_err(bad)?)
        }
        // ------------------------------------------------ the code tab: open any workspace file
        (Get, ["file"]) => {
            let rel = q.get("path").map(String::as_str).unwrap_or("");
            let ws = conversations::effective();
            let content = tools::read_for_editor(&ws, rel).map_err(bad)?;
            ok(json!({"path": rel, "content": content}))
        }
        (Get, ["files"]) => {
            let ws = conversations::effective();
            ok(json!({"files": tools::workspace_files(&ws, 20_000)}))
        }
        // ------------------------------------------------ language servers: errors and type colours (lsp.rs)
        (Get, ["lsp", "state"]) => ok(lsp::state_for(q.get("path").map(String::as_str).unwrap_or(""))),
        (Get, ["lsp", "status"]) => ok(lsp::status()),
        (Get, ["lsp", "diagnostics"]) => ok(lsp::diagnostics(q.get("path").map(String::as_str).unwrap_or(""))),
        (Get, ["lsp", "tokens"]) => ok(lsp::tokens(q.get("path").map(String::as_str).unwrap_or("")).map_err(bad)?),
        (Post, ["lsp", "sync"]) => {
            let b = read_json(req)?;
            ok(lsp::sync(b["path"].as_str().unwrap_or(""), b["text"].as_str().unwrap_or("")))
        }
        (Post, ["lsp", "close"]) => {
            let b = read_json(req)?;
            lsp::close(b["path"].as_str().unwrap_or(""));
            ok(json!({"ok": true}))
        }
        (Post, ["lsp", "install"]) => {
            let b = read_json(req)?;
            lsp::install(b["id"].as_str().unwrap_or("")).map_err(bad)?;
            ok(json!({"ok": true}))
        }
        (Post, ["lsp", "restart"]) => {
            let b = read_json(req)?;
            lsp::restart(b["id"].as_str().unwrap_or(""));
            ok(json!({"ok": true}))
        }
        (Post, ["lsp", "unreal-db"]) => {
            lsp::unreal_compile_db().map_err(bad)?;
            ok(json!({"ok": true}))
        }
        // ------------------------------------------------ file editing from the code panel
        // Saves what the user typed in the code tab: their own edit, so no approval card (tools::save_from_editor
        // still keeps it inside the workspace and out of .git).
        (Post, ["file", "save"]) => {
            let b = read_json(req)?;
            let (rel, content) = (b["path"].as_str().unwrap_or(""), b["content"].as_str().unwrap_or(""));
            if rel.is_empty() {
                return Err(bad("no file"));
            }
            let ws = conversations::effective();
            if ws.is_empty() {
                return Err(bad("no workspace is open"));
            }
            tools::save_from_editor(&ws, rel, content).map_err(bad)?;
            lsp::saved(rel);
            ok(json!({"ok": true, "message": format!("Saved {rel}.")}))
        }
        // More from the user while a turn runs: it goes into the turn's inbox and the model takes it in at its next
        // step (turns.rs). {"queued": false} when the turn has stopped taking messages: send it as a new one after.
        (Post, ["chat", "add"]) => {
            let b = read_json(req)?;
            let text = b["text"].as_str().unwrap_or("").trim();
            if text.is_empty() {
                return Err(bad("say something"));
            }
            if text.chars().count() > 20000 {
                return Err(bad("that message is too long"));
            }
            let turn = match b["turn"].as_str().filter(|t| !t.is_empty()) {
                Some(id) => turns::get(id),
                None => turns::latest(&paths::window_character(), &conversations::active_id()),
            };
            match turn.and_then(|t| t.add_note(text)) {
                Some(id) => ok(json!({"queued": true, "id": id})),
                None => ok(json!({"queued": false})),
            }
        }
        // Stop: the turn named, else the one in the conversation the window shows
        (Post, ["chat", "stop"]) => {
            let b = read_json(req).unwrap_or(Value::Null);
            let turn = match b["turn"].as_str().filter(|t| !t.is_empty()) {
                Some(id) => turns::get(id),
                None => turns::latest(&paths::window_character(), &conversations::active_id()),
            };
            if let Some(t) = turn.filter(|t| !t.done()) {
                agent::cancel(&t);
            }
            ok(json!({"ok": true}))
        }
        // ------------------------------------------------ turns running in the background (turns.rs)
        (Get, ["turns"]) => ok(json!({"turns": turns_list()})),
        (Get, ["turns", id, "stream"]) => {
            let t = turns::get(id).ok_or_else(|| err(404, "that turn has ended"))?;
            Out::Turn(t, q.get("from").and_then(|v| v.parse().ok()).unwrap_or(0))
        }
        (Get, ["history"]) => {
            // a running turn's saved progress isn't shown: the window rejoins the turn itself. Progress left by a turn
            // that never finished (the app closed mid-turn) is shown, marked as interrupted.
            let h: Vec<Value> = mind_store::history()
                .into_iter()
                .filter_map(|mut m| {
                    // the turn's tool transcript is for the model (agent.rs work_of); the window has its own tool rows
                    if let Some(o) = m.as_object_mut() {
                        o.remove("work");
                    }
                    if let Some(t) = m["partial"].as_str() {
                        if crate::turns::get(t).is_some_and(|t| !t.done()) {
                            return None;
                        }
                        m["interrupted"] = json!(true);
                    }
                    Some(m)
                })
                .collect();
            ok(json!({"history": h[h.len().saturating_sub(200)..]}))
        }
        // ------------------------------------------------ conversations (the sidebar's sessions)
        (Get, ["conversations"]) => {
            let mut l = conversations::list();
            l["busy"] = json!(agent::busy());
            // every conversation of this character that is replying, and those waiting on an approval
            let me = paths::window_character();
            let mine: Vec<_> = turns::all().into_iter().filter(|t| t.character == me && !t.done()).collect();
            l["running"] = json!(mine.iter().map(|t| t.conversation.clone()).collect::<Vec<_>>());
            l["waiting"] = json!(mine.iter().filter(|t| approvals::MANAGER.waiting(&t.id) > 0).map(|t| t.conversation.clone()).collect::<Vec<_>>());
            ok(l)
        }
        // the chat's context meter, and its Compact button
        (Get, ["context"]) => ok(agent::context_info(&conversations::active_id())),
        (Post, ["context", "compact"]) => ok(agent::compact_now().map_err(bad)?),
        (Post, ["conversations"]) => {
            // a reply still coming in the open conversation carries on there
            ok(json!({"conversation": conversations::create()}))
        }
        (Post, ["conversations", id, "activate"]) => {
            // a turn running in the conversation left carries on in the background (turns.rs)
            let item = conversations::activate(id).ok_or_else(|| err(404, "no such conversation"))?;
            // back to the folder this conversation was working in, if it is still there (settings keeps the copy
            // so endpoints outside a conversation still fall back to something)
            let ws = item["workspace"].as_str().unwrap_or("");
            if !ws.is_empty() && Path::new(ws).is_dir() && ws != s(&settings::load(), &["workspace"]) {
                let _ = settings::update(&json!({"workspace": ws}));
            }
            ok(json!({"conversation": item, "state": state()}))
        }
        (Patch, ["conversations", id]) => {
            let b = read_json(req)?;
            ok(json!({"conversation": conversations::rename(id, b["title"].as_str().unwrap_or("")).map_err(bad)?}))
        }
        (Delete, ["conversations", id]) => {
            if turns::running(&paths::window_character(), id) {
                return Err(bad("This conversation is still replying. Press Stop first."));
            }
            ok(conversations::delete(id).map_err(bad)?)
        }
        (Post, ["history", "clear"]) => {
            if agent::busy() {
                return Err(bad("This conversation is still replying. Press Stop first."));
            }
            mind_store::clear_history();
            ok(json!({"ok": true}))
        }
        // ------------------------------------------------ approvals
        (Get, ["approvals"]) => ok(json!({"pending": approvals::MANAGER.pending()})),
        (Post, ["approvals", "always", "remove"]) => {
            let b = read_json(req)?;
            let key = b["key"].as_str().unwrap_or("");
            let st = settings::load();
            let keep: Vec<Value> = st["always_allow"].as_array().into_iter().flatten().filter(|k| k.as_str() != Some(key)).cloned().collect();
            ok(json!({"settings": settings::update(&json!({"always_allow": keep})).map_err(bad)?}))
        }
        (Post, ["approvals", rid]) => {
            let b = read_json(req)?;
            ok(json!({"ok": approvals::MANAGER.answer(rid, b["choice"].as_str().unwrap_or("")).map_err(bad)?}))
        }
        // ------------------------------------------------ the mind map
        // Lumi's own map comes from her server while she's the active character (lumi_link.rs)
        #[cfg(feature = "lumi")]
        (Get, ["mind", what @ ("nodes" | "graph" | "events")]) if crate::lumi_link::is_linked(&settings::load()) => {
            let since = q.get("since").map(|v| format!("since={}", v.parse::<u64>().unwrap_or(0))).unwrap_or_default();
            match crate::lumi_link::mind(&settings::load(), what, &since) {
                Some(Ok(v)) => ok(v),
                Some(Err(e)) => err(502, e),
                None => err(404, "not found"),
            }
        }
        #[cfg(feature = "lumi")]
        (Get, ["mind", "search"]) if crate::lumi_link::is_linked(&settings::load()) => {
            let words = q.get("q").map(String::as_str).unwrap_or("");
            let query = format!("q={}", url::form_urlencoded::byte_serialize(words.as_bytes()).collect::<String>());
            match crate::lumi_link::mind(&settings::load(), "search", &query) {
                Some(Ok(v)) => ok(v),
                Some(Err(e)) => err(502, e),
                None => err(404, "not found"),
            }
        }
        (Get, ["mind", "search"]) => ok(mindviz::search(q.get("q").map(String::as_str).unwrap_or(""))),
        (Get, ["mind", "nodes"]) => ok(mindviz::nodes()),
        (Get, ["mind", "graph"]) => ok(mindviz::graph()),
        (Get, ["mind", "events"]) => ok(events::since(q.get("since").and_then(|v| v.parse().ok()).unwrap_or(0), 200)),
        (Get, ["mind", "all"]) => {
            let th = mind_store::thoughts();
            ok(json!({"memories": mind_store::memories(true), "knowledge": mind_store::knowledge(true), "journal": mind_store::journal(),
                      "thoughts": th[th.len().saturating_sub(100)..], "personality": persona::load_sheet(), "seed": s(&settings::load(), &["personality_seed"])}))
        }
        (Post, ["memories"]) => {
            let b = read_json(req)?;
            ok(mind_store::add_memory(b["text"].as_str().unwrap_or(""), b["pinned"].as_bool().unwrap_or(false), b["secret"].as_bool().unwrap_or(false), "user").map_err(bad)?)
        }
        (Patch, ["memories", id]) => {
            let b = read_json(req)?;
            mind_store::update_memory(id, &b).map(ok).ok_or_else(|| err(404, "no such memory"))?
        }
        (Delete, ["memories", id]) => {
            if !mind_store::delete_memory(id) {
                return Err(err(404, "no such memory"));
            }
            ok(json!({"ok": true}))
        }
        (Post, ["knowledge"]) => {
            let b = read_json(req)?;
            ok(mind_store::add_knowledge(b["title"].as_str().unwrap_or(""), b["content"].as_str().unwrap_or(""), b["category"].as_str().unwrap_or(""), b["secret"].as_bool().unwrap_or(false), "user")
                .map_err(bad)?)
        }
        (Patch, ["knowledge", id]) => {
            let b = read_json(req)?;
            mind_store::update_knowledge(id, &b).map(ok).ok_or_else(|| err(404, "no such note"))?
        }
        (Delete, ["knowledge", id]) => {
            if !mind_store::delete_knowledge(id) {
                return Err(err(404, "no such note"));
            }
            ok(json!({"ok": true}))
        }
        (Delete, ["journal", date]) => {
            mind_store::delete_journal(date);
            ok(json!({"ok": true}))
        }
        (Delete, ["thoughts", id]) => {
            if !mind_store::delete_thought(id) {
                return Err(err(404, "no such thought"));
            }
            ok(json!({"ok": true}))
        }
        (Post, ["thoughts", "clear"]) => {
            mind_store::clear_thoughts();
            ok(json!({"ok": true}))
        }
        (Put, ["personality"]) => {
            let b = read_json(req)?;
            persona::save_sheet(b["text"].as_str().unwrap_or(""), true);
            ok(json!({"personality": persona::load_sheet()}))
        }
        (Post, ["personality", "undo"]) => ok(json!({"personality": persona::undo_sheet().map_err(bad)?})),
        (Post, ["personality", "reset"]) => ok(json!({"personality": persona::reset_sheet(s(&settings::load(), &["personality_seed"]))})),
        (Post, ["personality", "reflect"]) => ok(json!({"result": agent::reflect_now(), "personality": persona::load_sheet()})),
        (Post, ["personality", "preview"]) => {
            let b = read_json(req)?;
            let mut st = settings::load();
            st["personality_seed"] = json!(b["seed"].as_str().unwrap_or("").chars().take(1200).collect::<String>());
            let seed = s(&st, &["personality_seed"]).to_string();
            let mut system = format!("{}\n\n{}", persona::base_prompt(&st), persona::identity(&st, false));
            if !seed.is_empty() {
                system.push_str(&format!("\n\nYour personality (stay consistent with it):\n{seed}"));
            }
            let msgs = vec![json!({"role": "system", "content": system}), json!({"role": "user", "content": "Hi! Introduce yourself in two or three sentences."})];
            let never = AtomicBool::new(false);
            match llm::from_settings(&st).stream_max(&msgs, None, &mut |_| {}, &never, 300) {
                Ok(o) => ok(json!({"text": persona::extract_thought(&o.content).0.trim()})),
                Err(e) => ok(json!({"error": e.message})),
            }
        }
        // ------------------------------------------------ avatar
        (Post, ["avatar"]) => {
            let name = q.get("name").cloned().unwrap_or_else(|| "avatar.vrm".into());
            if !name.to_lowercase().ends_with(".vrm") {
                return Err(bad("expected a .vrm file"));
            }
            let data = read_body(req, MAX_AVATAR)?;
            if !data.starts_with(b"glTF") {
                return Err(bad("that doesn't look like a VRM (glTF binary) file"));
            }
            paths::write_atomic_bytes(&paths::char_sub("avatars").join("avatar.vrm"), &data).map_err(|e| err(500, e.to_string()))?;
            // rev: the window loads the avatar again only when this changes (a new file), not on every settings save
            settings::update(&json!({"avatar": {"file": "avatar.vrm", "enabled": true, "rev": chrono::Utc::now().timestamp_millis()}})).map_err(bad)?;
            ok(json!({"ok": true}))
        }
        // ------------------------------------------------ characters (characters.rs)
        (Get, ["characters"]) => ok(characters::list()),
        (Post, ["characters"]) => {
            let b = read_json(req)?;
            let id = characters::create(b["preset"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or("")).map_err(bad)?;
            ok(json!({"id": id, "list": characters::list()}))
        }
        (Post, ["characters", id, "activate"]) => {
            // her turns (and anyone else's) carry on in the background: each is pinned to its own character
            characters::activate(id).map_err(bad)?;
            ok(characters::list())
        }
        (Delete, ["characters", id]) => {
            if turns::character_busy(id) {
                return Err(bad("This character is still replying. Stop it first."));
            }
            characters::delete(id).map_err(bad)?;
            ok(characters::list())
        }
        // ------------------------------------------------ animations (animations.rs)
        (Get, ["animations"]) => ok(animations::list()),
        (Get, ["animations", "fbx", f]) => Out::File(animations::fbx_path(f).ok_or_else(|| err(404, "no such animation"))?, "application/octet-stream".into()),
        (Get, ["animations", "baked", f]) => ok(animations::baked(f).ok_or_else(|| err(404, "not baked yet"))?),
        (Post, ["animations", "baked", f]) => {
            let v = read_json(req)?;
            animations::save_baked(f, v).map_err(bad)?;
            ok(json!({"ok": true}))
        }
        (Post, ["animations", "import"]) => {
            let b = read_json(req)?;
            ok(animations::import(b["from"].as_str().unwrap_or("")).map_err(bad)?)
        }
        // ------------------------------------------------ the Git window (git_ui.rs)
        (Post, ["gitui"]) => {
            let b = read_json(req)?;
            ok(git_ui::handle(&b))
        }
        (Get, ["avatar"]) => {
            let p = paths::char_sub("avatars").join("avatar.vrm");
            if !p.is_file() {
                return Err(err(404, "no avatar"));
            }
            Out::File(p, "model/gltf-binary".into())
        }
        (Delete, ["avatar"]) => {
            let _ = std::fs::remove_file(paths::char_sub("avatars").join("avatar.vrm"));
            settings::update(&json!({"avatar": {"file": "", "enabled": false}})).map_err(bad)?;
            ok(json!({"ok": true}))
        }
        // ------------------------------------------------ attachments & screenshots
        (Post, ["uploads"]) => {
            let data = read_body(req, uploads::MAX_IMAGE_BYTES)?;
            let r = uploads::save(&data, q.get("name").map(String::as_str).unwrap_or("file"), q.get("type").map(String::as_str).unwrap_or("")).map_err(|e| err(415, e))?;
            ok(r)
        }
        (Get, ["uploads", id]) => {
            let info = uploads::describe(id).ok_or_else(|| err(404, "no such file"))?;
            Out::File(uploads::path_for(id).unwrap(), info["type"].as_str().unwrap_or("text/plain").into())
        }
        (Get, ["shots", id]) => Out::File(shots::path_for(id).ok_or_else(|| err(404, "no such screenshot"))?, shots::mime_of(id).into()),
        // ------------------------------------------------ voice
        (Post, ["voice", "design"]) => {
            let b = read_json(req)?;
            let prompt = b["prompt"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
            let n = prompt.chars().count();
            if !(8..=600).contains(&n) {
                return Err(bad("Describe the voice in a sentence or two (8-600 characters)."));
            }
            let st = settings::update(&json!({"voice": {"design_prompt": prompt}})).map_err(bad)?;
            voice::design_voice(&prompt, &SAMPLE_TEXT.replace("{name}", &settings::display_name(&st)), &candidate()).map_err(bad)?;
            ok(json!({"design": voice::design_status()}))
        }
        (Get, ["voice", "design"]) => ok(json!({"design": voice::design_status(), "candidate": candidate().is_file(), "reference": tts::reference_path(&settings::load()).is_some()})),
        (Get, ["voice", "setup"]) => {
            let mut out = voice::status();
            if q.get("hardware").is_some_and(|v| v == "true") {
                out["hardware"] = voice::hardware();
            }
            ok(out)
        }
        (Post, ["voice", "setup", action]) => {
            match *action {
                "start" => voice::start_setup().map_err(bad)?,
                "pause" => voice::pause_setup(),
                "repair" => voice::repair().map_err(bad)?,
                "remove" => {
                    voice::remove();
                    let _ = settings::update(&json!({"voice": {"engine": "none", "reference": ""}}));
                }
                _ => return Err(bad("start, pause, repair or remove")),
            }
            ok(voice::status())
        }
        (Get, ["voice", "candidate"]) => {
            if !candidate().is_file() {
                return Err(err(404, "no designed voice yet"));
            }
            Out::File(candidate(), "audio/wav".into())
        }
        (Post, ["voice", "keep"]) => {
            if !candidate().is_file() {
                return Err(bad("Design a voice first."));
            }
            voice_history::keep_current().map_err(|e| err(500, e))?;
            std::fs::rename(candidate(), paths::char_sub("voices").join("reference.wav")).map_err(|e| err(500, e.to_string()))?;
            let prompt = settings::load()["voice"]["design_prompt"].as_str().unwrap_or("").to_string();
            voice_history::record_current(&prompt);
            ok(json!({"settings": settings::update(&json!({"voice": {"reference": "reference.wav"}})).map_err(bad)?, "history": voice_history::list()}))
        }
        (Get, ["voice", "history"]) => ok(voice_history::list()),
        (Get, ["voice", "history", id]) => match voice_history::path(id) {
            Some(p) => Out::File(p, "audio/wav".into()),
            None => return Err(err(404, "no such voice")),
        },
        (Post, ["voice", "history", id, "use"]) => {
            voice_history::use_entry(id).map_err(bad)?;
            ok(json!({"settings": settings::update(&json!({"voice": {"reference": "reference.wav"}})).map_err(bad)?, "history": voice_history::list()}))
        }
        (Delete, ["voice", "history", id]) => {
            voice_history::delete(id).map_err(bad)?;
            ok(voice_history::list())
        }
        // a longer clip in the designed voice to upload to Fish Audio as a voice reference: made, then saved where the
        // user picks (the window can't download files itself)
        (Post, ["voice", "fish-reference"]) => {
            let st = settings::load();
            let mut probe = st.clone();
            probe["voice"]["engine"] = json!("chatterbox"); // made with the voice on this PC, whatever is chosen now
            let wav = tts::fish_reference_clip(&probe).map_err(bad)?;
            let name = format!("{} - voice reference for Fish Audio.wav", settings::display_name(&st));
            // LUMINITE_TEST_SAVE_DIR: tests save there instead of asking (a dialog nobody can answer would hang them)
            let picked = match std::env::var_os("LUMINITE_TEST_SAVE_DIR") {
                Some(d) => Some(PathBuf::from(d).join(&name)),
                #[cfg(feature = "ui")]
                None => rfd::FileDialog::new().set_title("Save the voice clip for Fish Audio").set_file_name(&name).add_filter("WAV audio", &["wav"]).save_file(),
                #[cfg(not(feature = "ui"))]
                // headless: no dialog -- the clip is saved next to the app's data, reported back in the response
                None => {
                    let p = crate::paths::sub("output").join(&name);
                    let _ = std::fs::create_dir_all(p.parent().unwrap());
                    Some(p)
                }
            };
            let Some(path) = picked else {
                return Ok(ok(json!({"saved": false})));
            };
            std::fs::write(&path, &wav).map_err(|e| err(500, e.to_string()))?;
            ok(json!({"saved": true, "path": path, "seconds": ((wav.len() as f64 - 44.0) / 48000.0 * 10.0).round() / 10.0}))
        }
        // ------------------------------------------------ the voice copied from a clip (zonos.rs)
        (Get, ["voice", "zonos3"]) => ok(zonos::status()),
        (Post, ["voice", "zonos3", action]) => {
            match *action {
                "setup" => zonos::start_setup().map_err(bad)?,
                "pause" => zonos::pause(),
                "remove" => {
                    zonos::remove(None);
                    if s(&settings::load(), &["voice", "engine"]) == "zonos3" {
                        let _ = settings::update(&json!({"voice": {"engine": "none"}}));
                    }
                }
                "remove-copier" => zonos::remove(Some("copy")),
                "make" => {
                    let b = read_json(req)?;
                    let source = b["source"].as_str().unwrap_or("fish");
                    let file = if source == "file" {
                        // LUMINITE_TEST_OPEN_FILE: tests name the file instead of a dialog nobody can answer
                        match std::env::var_os("LUMINITE_TEST_OPEN_FILE") {
                            Some(f) => Some(PathBuf::from(f)),
                            #[cfg(feature = "ui")]
                            None => rfd::FileDialog::new().set_title("Choose a clip of the voice (WAV, 20-60 seconds of one person speaking)").add_filter("WAV audio", &["wav"]).pick_file(),
                            #[cfg(not(feature = "ui"))]
                            // headless: no dialog -- the API takes the file path in the request body instead
                            None => b["file"].as_str().filter(|s| Path::new(s).is_file()).map(PathBuf::from),
                        }
                    } else {
                        None
                    };
                    if source == "file" && file.is_none() {
                        return Ok(ok(zonos::status()));
                    }
                    zonos::make_voice(source, file).map_err(bad)?
                }
                _ => return Err(bad("setup, pause, remove, remove-copier or make")),
            }
            ok(zonos::status())
        }
        (Post, ["tts"]) => {
            let b = read_json(req)?;
            match tts::synthesize(b["text"].as_str().unwrap_or(""), &settings::load()) {
                Ok((audio, mime)) => Out::Bytes(200, audio, mime.into()),
                Err(e) => Out::Json(409, json!({"error": e})),
            }
        }
        // ------------------------------------------------ components, discord, hermes
        (Get, ["components"]) => ok(json!({"tool": voice::uv_path().is_some(), "discord": {"installed": true, "built_in": true}})),
        (Get, ["discord"]) => ok(discord::status()),
        (Post, ["discord", action]) => match *action {
            "start" => ok(discord::start().map_err(bad)?),
            "stop" => ok(discord::stop()),
            _ => return Err(bad("start or stop")),
        },
        (Post, ["hermes", "check"]) => ok(hermes::check(&settings::load())),
        _ => err(404, "no such endpoint"),
    })
}

fn candidate() -> PathBuf {
    paths::char_sub("voices").join("candidate.wav")
}

pub fn state() -> Value {
    let st = settings::load();
    // the folder the window is working in belongs to the active conversation; settings only fills in when it has none
    let ws = conversations::effective();
    let mut st = st;
    st["workspace"] = json!(ws);
    let exists = !ws.is_empty() && Path::new(&ws).is_dir();
    let is_repo = exists && gitdrv::is_repo(&ws);
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "build": update::BUILD,
        "settings": st,
        "keys": keystore::status(),
        "setup_complete": settings::setup_complete(&st),
        "stages": settings::STAGES,
        "workspace": {"path": ws, "exists": exists, "git": is_repo, "branch": if is_repo { gitdrv::current_branch(&ws) } else { String::new() }},
        "active_conversation": conversations::active_id(),
        "git_installed": gitdrv::available(),
        "storage": {"chosen": paths::locations_chosen(), "data": paths::data_dir(), "components": paths::components_dir()},
        "windowed": WINDOWED.load(Ordering::Relaxed),
        "native": true,
        // where keys live: "windows" (Credential Manager) or "files" (the Pi: root-placed, read-only to the app)
        "key_store": if cfg!(windows) { "windows" } else { "files" },
        "lumi_link": crate::lumi_link::status(&st),
        "edition": crate::update::EDITION,
        "think": llm::think_choices(&st),
        // the model Lumilite runs itself (Settings -> This PC): provider.model stays empty for it, so the top bar
        // names it from here
        "local_model": local_plan::model(s(&st, &["local", "chat", "model"])).map(|m| m.name).unwrap_or(""),
    })
}

/// Can the brain be reached? For a model on this PC the test goes all the way: the model has to be there and answer
/// one short message, so "Working" means a reply will really come.
fn provider_test() -> Value {
    let st = settings::load();
    let kind = s(&st, &["provider", "kind"]).to_string();
    let client = llm::from_settings(&st);
    let models = match client.models() {
        Ok(m) => m,
        Err(e) => return json!({"ok": false, "error": e.message.chars().take(300).collect::<String>()}),
    };
    let out = json!({"ok": true, "models": models.iter().take(500).collect::<Vec<_>>()});
    if !local_models::is_local(&kind) {
        return out;
    }
    let model = if kind == "local" { client.model.clone() } else { s(&st, &["provider", "model"]).to_string() };
    if model.is_empty() {
        return json!({"ok": false, "error": "Connected, but no model is chosen yet. Pick one above."});
    }
    if kind != "llamacpp" && kind != "local" && !models.is_empty() && !models.contains(&model) && !models.contains(&format!("{model}:latest")) {
        let hint = if kind == "ollama" { "Download it above, or pick one that is." } else { "Load it in LM Studio, or pick one that is." };
        return json!({"ok": false, "error": format!("Connected, but {model} isn't there. {hint}")});
    }
    let t0 = std::time::Instant::now();
    match client.complete("Reply with the single word: ready", 200, 0.0) {
        Ok(said) => {
            let said: String = said.trim().chars().take(80).collect();
            let mut o = out;
            o["said"] = json!(if said.is_empty() { "(an empty reply)".to_string() } else { said });
            o["model"] = json!(model);
            o["seconds"] = json!((t0.elapsed().as_secs_f64() * 10.0).round() / 10.0);
            o
        }
        Err(e) => json!({"ok": false, "error": e.message.chars().take(300).collect::<String>()}),
    }
}

// ---------------------------------------------------------------- the chat stream (server-sent events)
/// Answer with a turn's events as server-sent events, from index `from` on: what has happened so far, then a `live`
/// marker, then each new event as it comes, each as its own HTTP chunk, flushed at once. Ends when the turn does or
/// the window stops listening (the turn carries on either way).
fn turn_stream(req: Request, turn: &turns::Turn, from: usize) {
    let mut w = req.into_writer();
    let mut head = String::from("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n");
    for (k, v) in security_headers("/api/chat") {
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
    let mut at = from;
    let mut caught_up = false;
    loop {
        let (evs, done) = turn.events_from(at, std::time::Duration::from_secs(15));
        at += evs.len();
        let mut out: String = evs.iter().map(|e| format!("data: {e}\n\n")).collect();
        if !caught_up {
            caught_up = true;
            out.push_str(&format!("data: {}\n\n", json!({"type": "live", "turn": turn.id, "at": at})));
        }
        // a quiet stretch (a long tool, an approval) still writes something, so a window that left is noticed
        if out.is_empty() {
            out = ": still working\n\n".into();
        }
        if !send(out) {
            return;
        }
        if done {
            let (rest, _) = turn.events_from(at, std::time::Duration::ZERO);
            let tail: String = rest.iter().map(|e| format!("data: {e}\n\n")).collect();
            if !tail.is_empty() && !send(tail) {
                return;
            }
            break;
        }
    }
    let _ = w.write_all(b"0\r\n\r\n").and_then(|_| w.flush());
}

/// Every turn running (or just ended), with whose it is, the conversation's title and whether it waits on you.
fn turns_list() -> Vec<Value> {
    let (me, conv) = (paths::window_character(), conversations::active_id());
    turns::all()
        .iter()
        .map(|t| {
            let mut v = t.info();
            v["here"] = json!(t.character == me && t.conversation == conv); // the conversation the window shows
            v["waiting"] = json!(approvals::MANAGER.waiting(&t.id));
            v["title"] = json!(paths::with_character(&t.character, || conversations::title(&t.conversation)));
            v["name"] = characters::read(&t.character)["name"].clone();
            v
        })
        .collect()
}
