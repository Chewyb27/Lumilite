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
    // file:///C:/work/index.html for a file in the workspace is the same as the plain path (models often write it so)
    if target.to_lowercase().starts_with("file:") {
        if let Some(p) = url::Url::parse(target).ok().and_then(|u| u.to_file_path().ok()) {
            return target_url(ws, &p.to_string_lossy());
        }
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
    let mime = crate::uploads::image_mime(&data).unwrap_or("image/jpeg");
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(data))
}

/// The picture's type, from its bytes (pictures from other programs may be PNG; they keep the .jpg name).
pub fn mime_of(id: &str) -> &'static str {
    let head: Vec<u8> = path_for(id).and_then(|p| std::fs::read(p).ok()).map(|d| d.into_iter().take(16).collect()).unwrap_or_default();
    crate::uploads::image_mime(&head).unwrap_or("image/jpeg")
}

/// Keep a picture another program sent (an MCP tool result) so it can be shown like a screenshot. None if it isn't one.
pub fn save_image(data: &[u8]) -> Option<String> {
    if data.len() > MAX_SHOT_BYTES || crate::uploads::image_mime(data).is_none() {
        return None;
    }
    let _ = std::fs::create_dir_all(folder());
    let id = sys::hex_id(12);
    std::fs::write(folder().join(format!("{id}.jpg")), data).ok()?;
    Some(id)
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

// ---------------------------------------------------------------- driving a pane that is already open (the Browser tab)

/// What the pane is showing right now, read over its debug port.
#[derive(Default)]
pub struct PaneView {
    pub url: String,
    pub title: String,
    /// The page's visible text, squashed to one line.
    pub text: String,
    /// Script errors / failed loads seen since the connection opened, deduplicated.
    pub problems: Vec<String>,
}

/// Open a session with one conversation's live pane (the Browser tab), run `f` (any number of steps), and return
/// what the page shows. One connection per call: the pane stays open and untouched, so the user can be looking at
/// it at the same time. Returns Refused when the conversation has no pane or no browser answered on the port.
/// `want_url`: when given, drive the tab whose url contains this string (so the right tab is driven when there
/// are several); otherwise the first page target.
pub fn pane<F: FnOnce(&mut PaneDriver) -> Result<String, String>>(conversation: &str, want_url: &str, f: F) -> Result<String, Refused> {
    let port = crate::browser::cdp_endpoint(conversation).ok_or_else(|| Refused("No browser page is open for this conversation yet -- open one first (or ask your user to switch to the Browser tab).".into()))?;
    let deadline = Instant::now() + TIMEOUT;
    let mut page = None;
    while Instant::now() < deadline {
        if let Ok(mut r) = crate::net::get(crate::net::Profile::Probe, &format!("http://127.0.0.1:{port}/json"), &[]) {
            if let Some(tabs) = crate::net::json(&mut r) {
                if let Some(arr) = tabs.as_array() {
                    let mut chosen = None;
                    for t in arr {
                        if t["type"] != "page" { continue; }
                        if want_url.is_empty() {
                            if chosen.is_none() { chosen = Some(t.clone()); }
                        } else if t["url"].as_str().unwrap_or("").contains(want_url) {
                            chosen = Some(t.clone());
                            break;
                        }
                    }
                    if chosen.is_none() {
                        // fall back to the first page target
                        chosen = arr.iter().find(|t| t["type"] == "page").cloned();
                    }
                    page = chosen;
                }
                if page.is_some() {
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let page = page.ok_or_else(|| Refused("The pane didn't answer on its debug port -- try again, or open the page again.".into()))?;
    let ws_url = page["webSocketDebuggerUrl"].as_str().ok_or_else(|| Refused("The pane didn't answer on its debug port -- try again.".into()))?;
    let (ws, _) = tungstenite::connect(ws_url).map_err(|e| Refused(format!("The pane couldn't be driven ({e}).")))?;
    let mut d = PaneDriver { cdp: Cdp { ws, n: 0, events: vec![], deadline }, busy: false };
    for dom in ["Page", "Runtime", "Log", "Network"] {
        d.cdp.send(&format!("{dom}.enable"), json!({})).map_err(|e| Refused(e))?;
    }
    let out = f(&mut d).map_err(|e| Refused(e))?;
    let view = d.view();
    Ok(match (out.is_empty(), view.problems.is_empty()) {
        (true, true) => format!("ok -- showing {} {}", short_url(&view.url), if view.title.is_empty() { String::new() } else { format!("\"{}\"", view.title.chars().take(80).collect::<String>()) }),
        (true, false) => format!("ok, but: {}", view.problems.join("; ")),
        (false, _) => out,
    })
}

/// One session with the pane; steps run in order, then the page state comes back with the result.
pub struct PaneDriver {
    cdp: Cdp,
    busy: bool,
}

impl PaneDriver {
    /// The page's url, title and visible text, plus what went wrong while this session was open.
    pub fn view(&mut self) -> PaneView {
        let v = self.cdp
            .eval("(() => { const t = (document.body && document.body.innerText || '').replace(/\\s+/g, ' ').trim(); return {title: document.title, text: t.slice(0, 400), url: location.href}; })()")
            .unwrap_or(Value::Null);
        self.cdp.events.clear();
        PaneView { url: v["url"].as_str().unwrap_or("").to_string(), title: v["title"].as_str().unwrap_or("").to_string(), text: v["text"].as_str().unwrap_or("").to_string(), problems: problems(&std::mem::take(&mut self.cdp.events)) }
    }

    /// One step (the same shapes as screenshot's actions: click/hover/type/press/scroll/wait/eval).
    pub fn step(&mut self, a: &Value) -> Result<String, String> {
        self.cdp.step(a)
    }

    /// The one-driver rule: while your user is clicking and typing in the pane, don't reach for the mouse
    /// (the frontend posts a touch within 1.5s of their last input). Bounded: after 10s we drive the page
    /// anyway -- a missing touch post must not wedge every browser_page call forever.
    pub fn wait_for_user(&mut self) -> Result<(), String> {
        let conv = crate::conversations::active_id();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let last = crate::browser::last_user_input(&conv);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            if last == 0 || now.saturating_sub(last) > 1 {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        crate::sys::log("shots: wait_for_user gave up after 10s of reported user input -- driving anyway");
        Ok(())
    }
}

fn short_url(u: &str) -> String {
    let u = u.trim();
    if u.len() > 120 { format!("{}...", &u[..117]) } else { u.to_string() }
}

fn problems(events: &[Value]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut urls: std::collections::HashMap<String, String> = Default::default();
    for e in events {
        let p = &e["params"];
        let line = match e["method"].as_str() {
            Some("Network.requestWillBeSent") => {
                urls.insert(p["requestId"].as_str().unwrap_or("").into(), p["request"]["url"].as_str().unwrap_or("").into());
                None
            }
            Some("Network.responseReceived") if p["response"]["status"].as_u64().is_some_and(|s| s >= 400) => {
                Some(format!("HTTP {} for {}", p["response"]["status"], p["response"]["url"].as_str().unwrap_or("").chars().take(160).collect::<String>()))
            }
            Some("Network.loadingFailed") if p["canceled"] != true => {
                let url = urls.get(p["requestId"].as_str().unwrap_or("")).cloned().unwrap_or_default();
                Some(format!("failed to load {} ({})", url.chars().take(160).collect::<String>(), p["errorText"].as_str().unwrap_or("")))
            }
            Some("Runtime.exceptionThrown") => {
                let d = &p["exceptionDetails"];
                let desc = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("");
                Some(format!("script error: {}", desc.chars().take(200).collect::<String>()))
            }
            Some("Runtime.consoleAPICalled") if p["type"] == "error" => {
                let args: Vec<String> = p["args"].as_array().into_iter().flatten().map(|a| a.get("value").or(a.get("description")).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default()).collect();
                Some(format!("console error: {}", args.join(" ").chars().take(200).collect::<String>()))
            }
            // a resource that failed to load is already reported from the network events
            Some("Log.entryAdded") if p["entry"]["level"] == "error" && !p["entry"]["text"].as_str().unwrap_or("").starts_with("Failed to load resource") => {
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
        // bound the socket write too: a stalled page must not wedge the sending thread
        if let MaybeTlsStream::Plain(s) = self.ws.get_ref() {
            let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
        }
        self.ws.send(Message::Text(json!({"id": id, "method": method, "params": params}).to_string().into())).map_err(|e| format!("The browser couldn't be driven ({e})."))?;
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("The page took too long to answer, so the step was abandoned.".into());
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

/// What to do on the page before the picture, and what to take a picture of.
#[derive(Default)]
pub struct ShotOpts {
    pub width: u32,
    pub height: u32,
    pub wait_ms: u64,
    /// The whole page, not just the first screenful.
    pub full_page: bool,
    /// Only this element (a CSS selector).
    pub selector: String,
    /// Steps run in order after the page loads: {"action": "click"|"hover"|"type"|"press"|"scroll"|"wait"|"eval", ...}.
    pub actions: Vec<Value>,
}

pub struct Shot {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub problems: Vec<String>,
    /// What each step did, in order.
    pub steps: Vec<String>,
    pub title: String,
    /// The start of the page's visible text, and how long all of it is (None for an image).
    pub text: Option<(String, usize)>,
}

pub const MAX_ACTIONS: usize = 25;
const FULL_PAGE_MAX_H: f64 = 4000.0;

/// A one-line description of a step, for the approval card and the result.
pub fn describe_action(a: &Value) -> String {
    let s = |k: &str| a[k].as_str().unwrap_or("").chars().take(120).collect::<String>();
    match a["action"].as_str().unwrap_or("") {
        "click" => format!("click {}", s("selector")),
        "hover" => format!("hover {}", s("selector")),
        "type" => format!("type {:?} into {}", s("text"), if s("selector").is_empty() { "the focused field".into() } else { s("selector") }),
        "press" => format!("press {}", s("key")),
        "scroll" => if s("selector").is_empty() { format!("scroll by {}", a["y"].as_i64().unwrap_or(600)) } else { format!("scroll to {}", s("selector")) },
        "wait" => format!("wait {} ms", a["ms"].as_u64().unwrap_or(500)),
        "eval" => format!("run in the page: {}", s("js")),
        other => format!("{other} (unknown step)"),
    }
}

fn key_info(key: &str) -> (&'static str, &'static str, i64, &'static str) {
    match key.to_lowercase().as_str() {
        "enter" | "return" => ("Enter", "Enter", 13, "\r"),
        "tab" => ("Tab", "Tab", 9, ""),
        "escape" | "esc" => ("Escape", "Escape", 27, ""),
        "backspace" => ("Backspace", "Backspace", 8, ""),
        "delete" => ("Delete", "Delete", 46, ""),
        "space" | " " => (" ", "Space", 32, " "),
        "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, ""),
        "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, ""),
        "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, ""),
        "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, ""),
        "home" => ("Home", "Home", 36, ""),
        "end" => ("End", "End", 35, ""),
        "pagedown" => ("PageDown", "PageDown", 34, ""),
        "pageup" => ("PageUp", "PageUp", 33, ""),
        _ => ("", "", 0, ""),
    }
}

impl Cdp {
    /// Run JavaScript in the page and return its value (promises are awaited).
    fn eval(&mut self, js: &str) -> Result<Value, String> {
        let r = self.send("Runtime.evaluate", json!({"expression": js, "returnByValue": true, "awaitPromise": true, "userGesture": true}))?;
        if let Some(ex) = r.get("exceptionDetails") {
            let d = ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("error");
            return Err(format!("script error: {}", d.lines().next().unwrap_or(d).chars().take(200).collect::<String>()));
        }
        Ok(r["result"]["value"].clone())
    }

    /// An element's middle in the viewport (scrolled into view first), or why not.
    fn middle(&mut self, sel: &str) -> Result<(f64, f64), String> {
        let js = format!(
            "(() => {{ const e = document.querySelector({}); if (!e) return null; e.scrollIntoView({{block: 'center', inline: 'center'}}); \
             const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2, r.width, r.height]; }})()",
            json!(sel)
        );
        let v = self.eval(&js)?;
        let a = v.as_array().ok_or_else(|| format!("no element matches {sel}"))?;
        let n = |i: usize| a.get(i).and_then(Value::as_f64).unwrap_or(0.0);
        if n(2) <= 0.0 || n(3) <= 0.0 {
            return Err(format!("{sel} is there but not visible (zero size)"));
        }
        Ok((n(0), n(1)))
    }

    fn mouse(&mut self, kind: &str, x: f64, y: f64) -> Result<(), String> {
        let mut p = json!({"type": kind, "x": x, "y": y});
        if kind != "mouseMoved" {
            p["button"] = json!("left");
            p["clickCount"] = json!(1);
        }
        self.send("Input.dispatchMouseEvent", p).map(|_| ())
    }

    /// One step; returns what it found (eval's value), or why it couldn't.
    fn step(&mut self, a: &Value) -> Result<String, String> {
        let sel = a["selector"].as_str().unwrap_or("").trim();
        let out = match a["action"].as_str().unwrap_or("") {
            "click" => {
                let (x, y) = self.middle(sel)?;
                self.mouse("mouseMoved", x, y)?;
                self.mouse("mousePressed", x, y)?;
                self.mouse("mouseReleased", x, y)?;
                String::new()
            }
            "hover" => {
                let (x, y) = self.middle(sel)?;
                self.mouse("mouseMoved", x, y)?;
                String::new()
            }
            "type" => {
                if !sel.is_empty() {
                    let (x, y) = self.middle(sel)?;
                    self.mouse("mouseMoved", x, y)?;
                      self.mouse("mousePressed", x, y)?;
                    self.mouse("mouseReleased", x, y)?;
                }
                self.send("Input.insertText", json!({"text": a["text"].as_str().unwrap_or("")}))?;
                String::new()
            }
            "press" => {
                let (key, code, vk, text) = key_info(a["key"].as_str().unwrap_or(""));
                if key.is_empty() {
                    return Err("unknown key (use Enter, Tab, Escape, Backspace, Delete, Space, arrows, Home, End, PageUp, PageDown)".into());
                }
                self.send("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk, "text": text}))?;
                self.send("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk}))?;
                String::new()
            }
            "scroll" => {
                if sel.is_empty() {
                    self.eval(&format!("window.scrollBy(0, {})", a["y"].as_i64().unwrap_or(600)))?;
                } else {
                    self.middle(sel)?;
                }
                String::new()
            }
            "wait" => {
                self.drain(Duration::from_millis(a["ms"].as_u64().unwrap_or(500).min(5000)))?;
                return Ok(String::new());
            }
            "eval" => {
                let v = self.eval(a["js"].as_str().unwrap_or("undefined"))?;
                let text = if let Value::String(s) = &v { s.clone() } else { v.to_string() };
                format!("= {}", text.chars().take(800).collect::<String>())
            }
            other => return Err(format!("there's no step called {other:?}")),
        };
        self.drain(Duration::from_millis(150))?; // let the page react
        Ok(out)
    }
}

/// Open the target in a hidden browser, run the steps, wait, take one picture.
pub fn capture(ws_root: &str, target: &str, opts: &ShotOpts) -> Result<Shot, String> {
    let url = target_url(ws_root, target).map_err(|r| r.0)?;
    let exe = find_browser().ok_or("No Edge or Chrome was found on this PC, so I can't take screenshots.")?;
    let (width, height) = (opts.width.clamp(320, 2560), opts.height.clamp(200, 2000));
    let wait = Duration::from_millis(opts.wait_ms.min(5000));
    let is_page = url.starts_with("http") || url.to_lowercase().ends_with(".html") || url.to_lowercase().ends_with(".htm");
    sweep();
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())?;
    let profile = std::env::temp_dir().join(format!("lumilite-shot-{}", sys::hex_id(8)));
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
    type Got = (Vec<u8>, Vec<Value>, Vec<String>, String, Option<(String, usize)>, (u32, u32));
    let result = (|| -> Result<Got, String> {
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
            std::thread::sleep(Duration::from_millis(100));
        }
        let page = page.ok_or("The browser started but never answered. Try again.")?;
        let ws_url = page["webSocketDebuggerUrl"].as_str().ok_or("The browser started but never answered. Try again.")?;
        let (ws, _) = tungstenite::connect(ws_url).map_err(|e| format!("The browser couldn't be driven ({e})."))?;
        let mut cdp = Cdp { ws, n: 0, events: vec![], deadline };
        for d in ["Page", "Runtime", "Log", "Network"] {
            cdp.send(&format!("{d}.enable"), json!({}))?;
        }
        cdp.send("Emulation.setDeviceMetricsOverride", json!({"width": width, "height": height, "deviceScaleFactor": 1, "mobile": false}))?;
        cdp.send("Page.setInterceptFileChooserDialog", json!({"enabled": true}))?;
        let nav = cdp.send("Page.navigate", json!({"url": url}))?;
        if let Some(e) = nav["errorText"].as_str().filter(|e| !e.is_empty()) {
            return Err(format!("That page didn't open ({e}). Is the server running?"));
        }
        while Instant::now() + Duration::from_secs(5) < deadline && !cdp.events.iter().any(|e| e["method"] == "Page.loadEventFired") {
            cdp.drain(Duration::from_millis(50))?;
        }
        cdp.drain(wait)?;
        let mut steps = vec![];
        for a in opts.actions.iter().take(MAX_ACTIONS) {
            let what = describe_action(a);
            match cdp.step(a) {
                Ok(found) if found.is_empty() => steps.push(format!("{what}: ok")),
                Ok(found) => steps.push(format!("{what} {found}")),
                Err(e) => steps.push(format!("{what}: FAILED -- {e}")),
            }
            if Instant::now() + Duration::from_secs(4) > deadline {
                steps.push("(stopped: out of time)".into());
                break;
            }
        }
        if !opts.actions.is_empty() {
            cdp.drain(Duration::from_millis(300))?;
        }
        let (mut title, mut text) = (String::new(), None);
        if is_page {
            let v = cdp
                .eval("(() => { const t = (document.body && document.body.innerText || '').replace(/\\s+/g, ' ').trim(); return {title: document.title, text: t.slice(0, 600), n: t.length}; })()")
                .unwrap_or(Value::Null);
            title = v["title"].as_str().unwrap_or("").to_string();
            text = Some((v["text"].as_str().unwrap_or("").to_string(), v["n"].as_u64().unwrap_or(0) as usize));
        }
        // what to take: the screenful, the whole page, or one element
        let mut params = json!({"format": "jpeg", "quality": 75});
        let mut size = (width, height);
        if !opts.selector.trim().is_empty() {
            let js = format!(
                "(() => {{ const e = document.querySelector({}); if (!e) return null; e.scrollIntoView({{block: 'center'}}); const r = e.getBoundingClientRect(); \
                 return [r.left + window.scrollX, r.top + window.scrollY, r.width, r.height]; }})()",
                json!(opts.selector.trim())
            );
            let r = cdp.eval(&js)?;
            let a = r.as_array().ok_or_else(|| format!("No element matches {} -- no screenshot taken.", opts.selector.trim()))?;
            let n = |i: usize| a.get(i).and_then(Value::as_f64).unwrap_or(0.0);
            if n(2) < 1.0 || n(3) < 1.0 {
                return Err(format!("{} is there but has no size, so there's nothing to take a picture of.", opts.selector.trim()));
            }
            let (x, y) = ((n(0) - 8.0).max(0.0), (n(1) - 8.0).max(0.0));
            let (w, h) = (n(2) + 16.0, (n(3) + 16.0).min(FULL_PAGE_MAX_H));
            params["clip"] = json!({"x": x, "y": y, "width": w, "height": h, "scale": 1});
            params["captureBeyondViewport"] = json!(true);
            size = (w as u32, h as u32);
        } else if opts.full_page {
            let m = cdp.send("Page.getLayoutMetrics", json!({}))?;
            let cs = if m["cssContentSize"].is_object() { &m["cssContentSize"] } else { &m["contentSize"] };
            let h = cs["height"].as_f64().unwrap_or(height as f64).clamp(height as f64, FULL_PAGE_MAX_H);
            params["clip"] = json!({"x": 0, "y": 0, "width": width, "height": h, "scale": 1});
            params["captureBeyondViewport"] = json!(true);
            size = (width, h as u32);
        }
        let shot = cdp.send("Page.captureScreenshot", params)?;
        let data = base64::engine::general_purpose::STANDARD.decode(shot["data"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
        let _ = cdp.ws.close(None);
        Ok((data, cdp.events, steps, title, text, size))
    })();
    sys::kill_tree(&mut child);
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&profile);
    let (data, events, steps, title, text, (w, h)) = result?;
    if data.len() > MAX_SHOT_BYTES {
        return Err("The screenshot is too big. Try a smaller width or height.".into());
    }
    let id = sys::hex_id(12);
    std::fs::write(folder().join(format!("{id}.jpg")), &data).map_err(|e| e.to_string())?;
    Ok(Shot { id, width: w, height: h, problems: problems(&events), steps, title, text })
}
