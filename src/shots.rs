//! Screenshots the companion can look at: a page on this computer, or an HTML / SVG / image file in the workspace.
//!
//! A hidden Edge or Chrome is started for one picture and thrown away: its own empty profile, no extensions, and name
//! lookups for anything but localhost switched off, so a page being checked cannot call out to the internet. The
//! picture is a JPEG under <data>/shots/, kept for a day. Talking to the browser uses the DevTools protocol.
//!
//! Only two kinds of target are accepted (target_url): http(s) on localhost / 127.0.0.1 / [::1], and files inside
//! the workspace with a viewable suffix. Everything else is refused before a browser is started.

use crate::approvals::Refused;
use crate::{paths, sys, tools};
use base64::Engine;
use serde_json::{Value, json};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const MAX_SHOT_BYTES: usize = 4 * 1024 * 1024;
const KEEP_S: u64 = 24 * 3600;
const TIMEOUT: Duration = Duration::from_secs(30);
const VIEWABLE: &[&str] = &[".html", ".htm", ".svg", ".png", ".jpg", ".jpeg", ".gif", ".webp"];

pub fn find_browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LUMINITE_CHROME").map(PathBuf::from).filter(|p| p.exists()) {
        return Some(p);
    }
    for root in ["PROGRAMFILES(X86)", "PROGRAMFILES", "LOCALAPPDATA"] {
        if let Some(r) = std::env::var_os(root) {
            let r = PathBuf::from(r);
            for p in [r.join("Microsoft").join("Edge").join("Application").join("msedge.exe"), r.join("Google").join("Chrome").join("Application").join("chrome.exe")] {
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    ["msedge", "google-chrome", "chromium", "chrome"].iter().find_map(|n| sys::which(n))
}

/// The URL to open for a target, or Refused.
pub fn target_url(ws: &str, target: &str) -> Result<String, Refused> {
    let target = target.trim();
    if target.is_empty() {
        return Err(Refused("Say what to take a screenshot of: a localhost address or a file in the workspace.".into()));
    }
    let low = target.to_lowercase();
    let has_scheme = target.find("://").is_some_and(|i| target[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) && i > 0);
    if has_scheme || low.starts_with("file:") || low.starts_with("data:") || low.starts_with("javascript:") {
        if let Ok(u) = url::Url::parse(target) {
            let host = u.host_str().unwrap_or("").trim_matches(['[', ']']).to_lowercase();
            if matches!(u.scheme(), "http" | "https") && matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
                return Ok(target.to_string());
            }
        }
        return Err(Refused("I only take screenshots of pages on this computer (localhost) or files in the workspace.".into()));
    }
    let p = tools::resolve(ws, target, false).map_err(|e| match e {
        tools::PathErr::Refused(r) => Refused(r),
        tools::PathErr::Tool(t) => Refused(t),
    })?;
    if !p.is_file() {
        return Err(Refused(format!("{target} isn't a file in the workspace.")));
    }
    let sfx = p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    if !VIEWABLE.contains(&sfx.as_str()) {
        return Err(Refused(format!("{target} isn't something a browser can show (HTML, SVG or an image).")));
    }
    url::Url::from_file_path(&p).map(|u| u.to_string()).map_err(|_| Refused(format!("{target} can't be opened.")))
}

pub fn folder() -> PathBuf {
    paths::sub("shots")
}

pub fn path_for(id: &str) -> Option<PathBuf> {
    if id.len() != 12 || !id.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        return None;
    }
    let p = folder().join(format!("{id}.jpg"));
    p.is_file().then_some(p)
}

pub fn data_url(id: &str) -> String {
    let data = path_for(id).and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(data))
}

fn sweep() {
    let Ok(rd) = std::fs::read_dir(folder()) else { return };
    for e in rd.flatten() {
        if let Ok(m) = e.metadata() {
            if m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > KEEP_S) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn problems(events: &[Value]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in events {
        let p = &e["params"];
        let line = match e["method"].as_str() {
            Some("Runtime.exceptionThrown") => {
                let d = &p["exceptionDetails"];
                let desc = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("");
                Some(format!("script error: {}", desc.chars().take(200).collect::<String>()))
            }
            Some("Runtime.consoleAPICalled") if p["type"] == "error" => {
                let args: Vec<String> = p["args"].as_array().into_iter().flatten().map(|a| a.get("value").or(a.get("description")).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default()).collect();
                Some(format!("console error: {}", args.join(" ").chars().take(200).collect::<String>()))
            }
            Some("Log.entryAdded") if p["entry"]["level"] == "error" => {
                let url = p["entry"]["url"].as_str().filter(|u| !u.is_empty()).map(|u| format!(" ({u})")).unwrap_or_default();
                Some(format!("error: {}{url}", p["entry"]["text"].as_str().unwrap_or("").chars().take(160).collect::<String>()))
            }
            _ => None,
        };
        if let Some(l) = line {
            if !out.contains(&l) {
                out.push(l);
            }
        }
    }
    out.truncate(10);
    out
}

struct Cdp {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    n: u64,
    events: Vec<Value>,
    deadline: Instant,
}

impl Cdp {
    fn set_timeout(&mut self, d: Duration) {
        if let MaybeTlsStream::Plain(s) = self.ws.get_ref() {
            let _ = s.set_read_timeout(Some(d.max(Duration::from_millis(10))));
        }
    }

    fn recv(&mut self, wait: Duration) -> Result<Option<Value>, String> {
        self.set_timeout(wait);
        match self.ws.read() {
            Ok(Message::Text(t)) => Ok(serde_json::from_str(t.as_str()).ok()),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(format!("The browser couldn't be driven ({e}).")),
        }
    }

    fn send(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.n += 1;
        let id = self.n;
        self.ws.send(Message::Text(json!({"id": id, "method": method, "params": params}).to_string().into())).map_err(|e| format!("The browser couldn't be driven ({e})."))?;
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("The page took too long to load, so there is no screenshot.".into());
            }
            if let Some(msg) = self.recv(left.min(Duration::from_secs(1)))? {
                if msg["id"].as_u64() == Some(id) {
                    if let Some(err) = msg.get("error") {
                        return Err(format!("The browser refused {method}: {}", err["message"].as_str().unwrap_or("")));
                    }
                    return Ok(msg["result"].clone());
                }
                self.events.push(msg);
            }
        }
    }

    fn drain(&mut self, d: Duration) -> Result<(), String> {
        let end = Instant::now() + d;
        while Instant::now() < end {
            if let Some(msg) = self.recv(end.saturating_duration_since(Instant::now()))? {
                if msg["method"] == "Page.javascriptDialogOpening" {
                    self.send("Page.handleJavaScriptDialog", json!({"accept": false}))?;
                }
                self.events.push(msg);
            }
        }
        Ok(())
    }
}

pub struct Shot {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub problems: Vec<String>,
}

/// Open the target in a hidden browser, wait, take one picture.
pub fn capture(ws_root: &str, target: &str, width: u32, height: u32, wait_ms: u64) -> Result<Shot, String> {
    let url = target_url(ws_root, target).map_err(|r| r.0)?;
    let exe = find_browser().ok_or("No Edge or Chrome was found on this PC, so I can't take screenshots.")?;
    let (width, height) = (width.clamp(320, 2560), height.clamp(200, 2000));
    let wait = Duration::from_millis(wait_ms.min(5000));
    sweep();
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())?;
    let profile = std::env::temp_dir().join(format!("luminite-shot-{}", sys::hex_id(8)));
    let mut child = sys::command(&exe)
        .args([
            "--headless=new".to_string(),
            format!("--remote-debugging-port={port}"),
            format!("--user-data-dir={}", profile.display()),
            format!("--window-size={width},{height}"),
            "--no-first-run".into(),
            "--mute-audio".into(),
            "--hide-scrollbars".into(),
            "--disable-extensions".into(),
            "--disable-sync".into(),
            "--disable-background-networking".into(),
            "--no-default-browser-check".into(),
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost".into(),
            "about:blank".into(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("The browser wouldn't start ({e})."))?;
    let deadline = Instant::now() + TIMEOUT;
    let result = (|| -> Result<(Vec<u8>, Vec<Value>), String> {
        let mut page = None;
        while Instant::now() < deadline {
            if let Ok(mut r) = crate::net::get(crate::net::Profile::Probe, &format!("http://127.0.0.1:{port}/json"), &[]) {
                if let Some(tabs) = crate::net::json(&mut r) {
                    page = tabs.as_array().and_then(|a| a.iter().find(|t| t["type"] == "page").cloned());
                    if page.is_some() {
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let page = page.ok_or("The browser started but never answered. Try again.")?;
        let ws_url = page["webSocketDebuggerUrl"].as_str().ok_or("The browser started but never answered. Try again.")?;
        let (ws, _) = tungstenite::connect(ws_url).map_err(|e| format!("The browser couldn't be driven ({e})."))?;
        let mut cdp = Cdp { ws, n: 0, events: vec![], deadline };
        for d in ["Page", "Runtime", "Log"] {
            cdp.send(&format!("{d}.enable"), json!({}))?;
        }
        cdp.send("Page.setInterceptFileChooserDialog", json!({"enabled": true}))?;
        let nav = cdp.send("Page.navigate", json!({"url": url}))?;
        if let Some(e) = nav["errorText"].as_str().filter(|e| !e.is_empty()) {
            return Err(format!("That page didn't open ({e}). Is the server running?"));
        }
        while Instant::now() + Duration::from_secs(5) < deadline && !cdp.events.iter().any(|e| e["method"] == "Page.loadEventFired") {
            cdp.drain(Duration::from_millis(100))?;
        }
        cdp.drain(wait)?;
        let shot = cdp.send("Page.captureScreenshot", json!({"format": "jpeg", "quality": 75}))?;
        let data = base64::engine::general_purpose::STANDARD.decode(shot["data"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
        let _ = cdp.ws.close(None);
        Ok((data, cdp.events))
    })();
    sys::kill_tree(&mut child);
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&profile);
    let (data, events) = result?;
    if data.len() > MAX_SHOT_BYTES {
        return Err("The screenshot is too big. Try a smaller width or height.".into());
    }
    let id = sys::hex_id(12);
    std::fs::write(folder().join(format!("{id}.jpg")), &data).map_err(|e| e.to_string())?;
    Ok(Shot { id, width, height, problems: problems(&events) })
}
