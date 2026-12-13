//! The Browser tab's page pane: one real, native webview per conversation (wry's child webview), shown in the panel
//! next to Mind / Code / Notes / System. The user clicks and types in it natively; Lumi can later drive the same
//! page over its CDP debug port (with_additional_browser_args "--remote-debugging-port=<port>", a dedicated
//! WebContext per pane so its cookies and storage stay the pane's own, never the app's).
//!
//! The webview handle must be touched from the window's thread (the tao event loop), so every entry point here
//! queues a command for it and answers through a oneshot channel. The registry holds only plain data (url, bounds,
//! the debug port, visibility), which is what the HTTP endpoints read.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};

/// Check a URL for the browser pane. Returns Ok(url) for allowed URLs, or Err(message) for refused ones.
/// Localhost and workspace files are always allowed. Non-localhost http(s) URLs require approval.
/// The `needs_approval` return value is true when the URL is a non-localhost web address that should
/// be shown to the user before navigating.
pub fn check_url(ws: &str, url: &str) -> Result<(String, bool), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        return Ok(("about:blank".to_string(), false));
    }
    // workspace files and localhost are always allowed (same rule as screenshot)
    if let Ok(u) = crate::shots::target_url(ws, trimmed) {
        return Ok((u, false));
    }
    // try non-localhost http(s)
    let low = trimmed.to_lowercase();
    let has_scheme = trimmed.find("://").is_some_and(|i| trimmed[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) && i > 0);
    if has_scheme || low.starts_with("http://") || low.starts_with("https://") {
        if let Ok(parsed) = url::Url::parse(trimmed) {
            if matches!(parsed.scheme(), "http" | "https") {
                let host = parsed.host_str().unwrap_or("").trim_matches(['[', ']']).to_lowercase();
                // localhost is handled above; this is a real external site
                if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "") {
                    return Ok((trimmed.to_string(), true));
                }
            }
        }
    }
    // fall through: not a valid URL at all
    Err(format!("that doesn't look like a web address or a file in the workspace: {trimmed}"))
}

/// Check approval for a non-localhost URL. If approval is needed and not yet granted, shows an approval card.
/// Returns Ok(()) if allowed, Err(message) if refused.
fn check_url_approval(url: &str) -> Result<(), String> {
    let gate = crate::approvals::Gate {
        tool: "browser_navigate",
        summary: format!("open {url} in the browser pane"),
        detail: format!("This will navigate the browser pane to {url}, which is not on this computer. The page can run scripts and load external resources."),
        key: format!("browser:{url}"),
        dangerous: false,
        refuse: String::new(),
    };
    crate::approvals::MANAGER.check(&gate).map_err(|r| r.0)
}

/// One tab's plain state.
#[derive(Default, Clone, serde::Serialize)]
struct TabState {
    /// "t<timestamp>" -- what CDP calls a target id.
    id: String,
    url: String,
    title: String,
}

/// One conversation's plain state. The webviews themselves live on the window thread, behind a command queue.
#[derive(Default, Clone)]
struct PaneState {
    conversation: String,
    tabs: Vec<TabState>,
    active: usize,
    /// Physical pixels, relative to the window's client area (what the frontend sends after scaling).
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    visible: bool,
    /// The CDP port this conversation's browser process listens on (0 until the first tab is built).
    debug_port: u16,
    last_user_input: u64,
}

impl PaneState {
    fn active_url(&self) -> &str {
        self.tabs.get(self.active).map(|t| t.url.as_str()).unwrap_or("")
    }
    fn active_title(&self) -> &str {
        self.tabs.get(self.active).map(|t| t.title.as_str()).unwrap_or("")
    }
}

pub struct Browser {
    inner: Mutex<Inner>,
    /// Commands for the window thread. set by init() before anything else can run.
    queue: Mutex<Option<mpsc::Sender<Cmd>>>,
    /// Set once init() has queued the pump; endpoints refuse before that.
    ready: AtomicBool,
}

struct Inner {
    panes: HashMap<String, PaneState>,
    /// The conversation whose pane is on screen right now ("" for none).
    shown: String,
}

enum Cmd {
    /// Build the pane for this conversation (its WebContext) and its first tab.
    Open {
        conversation: String,
        url: String,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        debug_port: u16,
        reply: mpsc::Sender<Result<(), String>>,
    },
    /// Open a new tab in this conversation's context and show it.
    NewTab {
        conversation: String,
        url: String,
        reply: mpsc::Sender<Result<String, String>>,
    },
    /// Show the tab with this id (hiding the others).
    SelectTab {
        conversation: String,
        tab: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    /// Close this tab; the next surviving tab is shown, or the whole pane goes if it was the last.
    CloseTab {
        conversation: String,
        tab: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    Navigate {
        conversation: String,
        url: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    Bounds {
        conversation: String,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        visible: bool,
    },
    /// The active tab's current url, read on the window thread (WebView::url is thread-bound).
    Url {
        conversation: String,
        reply: mpsc::Sender<Result<String, String>>,
    },
    Close {
        conversation: String,
    },
}

static INSTANCE: OnceLock<Browser> = OnceLock::new();

pub fn instance() -> &'static Browser {
    INSTANCE.get().expect("browser::instance() before main() wired it")
}

/// main() calls this once, on the window thread's setup, before the event loop starts. The window handle is
/// installed here (tao::window::Window is Clone on Windows? no -- it isn't, so the handle is stored as a
/// HasWindowHandle proxy: see set_window, called from window::run with the real window).
pub fn init() -> Result<(), String> {
    let browser = Browser {
        inner: Mutex::new(Inner { panes: HashMap::new(), shown: String::new() }),
        queue: Mutex::new(None),
        ready: AtomicBool::new(false),
    };
    if INSTANCE.set(browser).is_err() {
        return Ok(());
    }
    let (tx, rx) = mpsc::channel::<Cmd>();
    std::thread::Builder::new()
        .name("browser-registry".into())
        .spawn(move || registry_pump(rx))
        .map_err(|e| e.to_string())?;
    instance().queue.lock().unwrap().replace(tx);
    instance().ready.store(true, Ordering::SeqCst);
    // the event loop drains webview commands through pump_webview()
    let (wtx, wrx) = mpsc::channel::<Cmd>();
    *WEBVIEW_QUEUE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(wrx);
    *WEBVIEW_SENDER.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(wtx);
    wire_signal();
    Ok(())
}

// The pump thread only keeps the registry HashMap updated for reads from HTTP; every WebView call goes through
// webview_sender to the event loop. Splitting them keeps the !Send WebView handle on its thread.
fn registry_pump(rx: mpsc::Receiver<Cmd>) {
    while let Ok(cmd) = rx.recv() {
        // registry-only commands are applied here; webview commands are re-sent by the caller's reply path
        match cmd {
            Cmd::Bounds { conversation, x, y, w, h, visible } => {
            crate::sys::log(&format!("browser: bounds cmd conv={conversation} {x},{y} {w}x{h} vis={visible}"));
                {
                    let mut inner = instance().inner.lock().unwrap();
                    if let Some(e) = inner.panes.get_mut(&conversation) {
                        e.x = x;
                        e.y = y;
                        e.w = w;
                        e.h = h;
                        e.visible = visible && w > 0 && h > 0;
                    }
                }
                // forward to the event loop too: it owns the native webview and must call set_bounds
                if let Some(tx) = WEBVIEW_SENDER.get().and_then(|s| s.lock().unwrap().clone()) {
                    let _ = tx.send(Cmd::Bounds { conversation, x, y, w, h, visible });
                }
            }
            other => {
                // hand back to the event loop through the webview queue (installed by window::run)
                if let Some(tx) = WEBVIEW_SENDER.get().and_then(|s| s.lock().unwrap().clone()) {
                    let _ = tx.send(other);
                }
            }
        }
    }
}

thread_local! {
    /// Every built tab, keyed "conv/tab". The active one is visible; the rest are hidden behind it.
    static PANES: std::cell::RefCell<HashMap<String, wry::WebView>> = std::cell::RefCell::new(HashMap::new());
    /// This thread's WebContexts, keyed by conversation -- one per conversation, shared by all its tabs
    /// (one WebView2 browser process, one debug port, so every tab of a conversation is one CDP endpoint).
    static CTXS: std::cell::RefCell<HashMap<String, wry::WebContext>> = std::cell::RefCell::new(HashMap::new());
}

/// The key a tab is stored under.
fn tab_key(conversation: &str, tab: &str) -> String {
    format!("{conversation}/{tab}")
}

fn with_webview<R>(key: &str, f: impl FnOnce(&wry::WebView) -> R) -> Result<R, String> {
    // only the event loop thread may touch WebView; pump_webview is called from there, so this is safe in practice
    PANES.with(|p| {
        let p = p.borrow();
        match p.get(key) {
            Some(wv) => Ok(f(wv)),
            None => Err("that browser tab is not open".into()),
        }
    })
}

/// Show exactly one tab (by key), hide every other built tab.
fn show_only(key: &str) {
    let all: Vec<String> = PANES.with(|p| p.borrow().keys().cloned().collect());
    for k in all {
        let vis = k == key;
        let _ = with_webview(&k, |wv| wv.set_visible(vis));
    }
}

/// The event loop calls this every iteration: webview commands meant for this thread are applied here.
pub fn pump_webview() {
    // drain the queue under its own lock: the receiver is !Clone, so it cannot leave the Mutex
    let q = WEBVIEW_QUEUE.get();
    let Some(guard) = q.and_then(|q| q.lock().ok()) else { return };
    let Some(rx) = guard.as_ref() else { return };
    while let Ok(cmd) = rx.try_recv() {
        pump_one(cmd);
    }
}

fn pump_one(cmd: Cmd) {
    let browser = instance();
    /// The active tab's registry key ("conv/tab"), from the registry (None when there is no pane).
    fn active_tab(browser: &Browser, conversation: &str) -> Option<String> {
        let inner = browser.inner.lock().unwrap();
        inner.panes.get(conversation).and_then(|e| e.tabs.get(e.active)).map(|t| tab_key(conversation, &t.id))
    }
    match cmd {
        Cmd::Open { conversation, url, x, y, w, h, debug_port, reply } => {
            let r = build_pane(&conversation, &url, x, y, w, h, debug_port);
            {
                let mut inner = browser.inner.lock().unwrap();
                if r.is_ok() {
                    let e = inner.panes.entry(conversation.clone()).or_default();
                    e.conversation = conversation;
                    e.debug_port = debug_port;
                    e.x = x;
                    e.y = y;
                    e.w = w;
                    e.h = h;
                    e.visible = w > 0 && h > 0;
                    inner.shown = e.conversation.clone();
                }
            }
            let _ = reply.send(r);
        }
        Cmd::NewTab { conversation, url, reply } => {
            let port = {
                let inner = browser.inner.lock().unwrap();
                inner.panes.get(&conversation).map(|e| e.debug_port).unwrap_or(0)
            };
            let (fx, fy, fw, fh) = {
                let inner = browser.inner.lock().unwrap();
                match inner.panes.get(&conversation) {
                    Some(e) => (e.x, e.y, e.w, e.h),
                    None => (0, 0, 0, 0),
                }
            };
            let r = build_tab(&conversation, &url, port, (fx, fy, fw, fh));
            if let Ok(tab) = &r {
                show_only(&tab_key(&conversation, tab));
                let mut inner = browser.inner.lock().unwrap();
                if let Some(e) = inner.panes.get_mut(&conversation) {
                    e.tabs.push(TabState { id: tab.clone(), url, title: String::new() });
                    e.active = e.tabs.len() - 1;
                }
            }
            let _ = reply.send(r);
        }
        Cmd::SelectTab { conversation, tab, reply } => {
            let key = tab_key(&conversation, &tab);
            let r = match PANES.with(|p| p.borrow().contains_key(&key)) {
                true => {
                    show_only(&key);
                    let mut inner = browser.inner.lock().unwrap();
                    if let Some(e) = inner.panes.get_mut(&conversation) {
                        if let Some(i) = e.tabs.iter().position(|t| t.id == tab) {
                            e.active = i;
                        }
                    }
                    Ok(())
                }
                false => Err("that tab is not open".into()),
            };
            let _ = reply.send(r);
        }
        Cmd::CloseTab { conversation, tab, reply } => {
            let key = tab_key(&conversation, &tab);
            let r = match PANES.with(|p| p.borrow_mut().remove(&key)) {
                Some(_) => {
                    let mut inner = browser.inner.lock().unwrap();
                    if let Some(e) = inner.panes.get_mut(&conversation) {
                        if let Some(i) = e.tabs.iter().position(|t| t.id == tab) {
                            e.tabs.remove(i);
                            if e.tabs.is_empty() {
                                // last tab: the whole pane goes
                                drop(inner);
                                CTXS.with(|c| c.borrow_mut().remove(&conversation));
                                let mut inner = browser.inner.lock().unwrap();
                                inner.panes.remove(&conversation);
                                if inner.shown == conversation {
                                    inner.shown = String::new();
                                }
                            } else {
                                e.active = e.active.min(e.tabs.len() - 1);
                                let next = e.tabs[e.active].id.clone();
                                drop(inner);
                                show_only(&tab_key(&conversation, &next));
                            }
                        }
                    }
                    Ok(())
                }
                None => Err("that tab is not open".into()),
            };
            let _ = reply.send(r);
        }
        Cmd::Navigate { conversation, url, reply } => {
            let r = match active_tab(&browser, &conversation) {
                Some(key) => with_webview(&key, |wv| wv.load_url(&url).map_err(|e| e.to_string())),
                None => Err("that conversation has no browser tab open".into()),
            }.and_then(|x| x);
            if r.is_ok() {
                let mut inner = browser.inner.lock().unwrap();
                if let Some(e) = inner.panes.get_mut(&conversation) {
                    if let Some(t) = e.tabs.get_mut(e.active) {
                        t.url = url;
                    }
                }
            }
            let _ = reply.send(r);
        }
        Cmd::Bounds { conversation, x, y, w, h, visible } => {
            crate::sys::log(&format!("browser: bounds cmd conv={conversation} {x},{y} {w}x{h} vis={visible}"));
            let key = active_tab(&browser, &conversation);
            let pane_keys: Vec<String> = browser.inner.lock().unwrap().panes.keys().cloned().collect();
            let pane_tabs = browser.inner.lock().unwrap().panes.get(&conversation).map(|e| (e.tabs.len(), e.active));
            crate::sys::log(&format!("browser: bounds apply key={key:?} panes={pane_keys:?} conv_tabs={pane_tabs:?}"));
            if let Some(key) = key {
                let r = with_webview(&key, |wv| -> Result<(), String> {
                    // set bounds first, then visibility: set_visible calls SetWindowPos before
                    // controller.SetIsVisible, so the order matters (wry webview2 set_visible)
                    wv.set_bounds(rect(x, y, w, h)).map_err(|e| e.to_string())?;
                    if visible && w > 0 && h > 0 {
                        wv.set_visible(true).map_err(|e| e.to_string())?;
                    }
                    Ok(())
                });
                crate::sys::log(&format!("browser: bounds apply result ok={}", r.is_ok()));
            }
        }
        Cmd::Url { conversation, reply } => {
            let r = match active_tab(&browser, &conversation) {
                Some(key) => with_webview(&key, |wv| wv.url().map_err(|e| e.to_string())),
                None => Err("that conversation has no browser tab open".into()),
            }.and_then(|x| x);
            let _ = reply.send(r);
        }
        Cmd::Close { conversation } => {
            let keys: Vec<String> = PANES.with(|p| p.borrow().keys().filter(|k| k.starts_with(&format!("{conversation}/"))).cloned().collect());
            for k in keys {
                PANES.with(|p| p.borrow_mut().remove(&k));
            }
            CTXS.with(|c| c.borrow_mut().remove(&conversation));
            let mut inner = browser.inner.lock().unwrap();
            inner.panes.remove(&conversation);
            if inner.shown == conversation {
                inner.shown = String::new();
            }
        }
    }
}


// webview queue plumbing (kept as statics so the Browser struct stays plain data)
static WEBVIEW_QUEUE: OnceLock<Mutex<Option<mpsc::Receiver<Cmd>>>> = OnceLock::new();
static WEBVIEW_SENDER: OnceLock<Mutex<Option<mpsc::Sender<Cmd>>>> = OnceLock::new();
/// Wakes the event loop when a command is queued: the loop pumps on a 20ms timer, but a signal makes an
/// open/navigate reply come back at once instead of after the tick. Without either, an idle loop never
/// pumps -- and the HTTP request that queued the command is blocked waiting for that very reply.
static WEBVIEW_SIGNAL: OnceLock<std::sync::mpsc::SyncSender<()>> = OnceLock::new();

/// Wire the wake-up channel (once, from init).
pub fn wire_signal() {
    WEBVIEW_SIGNAL.get_or_init(|| {
        let (tx, _rx) = std::sync::mpsc::sync_channel::<()>(64);
        tx
    });
}

/// Whether the event loop should wake itself soon (a pane exists and may still need pumping): a 20ms
/// tick while any pane is open, plain Wait otherwise -- so the Browser tab costs nothing when unused.
pub fn webview_control_flow() -> tao::event_loop::ControlFlow {
    // try_lock, not lock: the event loop thread must never block on this mutex -- WebView2 callbacks
    // (e.g. document_title_changed) run on this same thread and also need it. If the lock is held,
    // assume a pane exists and pump again next tick (worst case: one extra 20ms wake).
    let any = instance().inner.try_lock().map(|g| g.panes.values().any(|e| e.visible || e.debug_port > 0)).unwrap_or(true);
    if any { tao::event_loop::ControlFlow::WaitUntil(std::time::Instant::now() + std::time::Duration::from_millis(20)) } else { tao::event_loop::ControlFlow::Wait }
}

/// Nudge the event loop to pump now.
// WM_NULL posted to the app window: wakes tao's event loop with a no-op event (its WM_USER is 0x0400+;
// 0x0000 is safe -- tao ignores unknown messages).
unsafe extern "system" {
    fn PostMessageW(hwnd: *mut core::ffi::c_void, msg: u32, wParam: isize, lParam: isize) -> i32;
}

/// Wake the event loop with a real window event: the signal channel alone is only ever *checked* after
/// an event arrives, and try_send fails silently once its buffer is full -- with nothing arriving the
/// loop would sleep forever between ticks.
pub fn nudge() {
    #[cfg(windows)]
    {
        let hwnd = window_hwnd();
        if !hwnd.is_null() {
            unsafe { PostMessageW(hwnd, 0x0000, 0, 0); }
        }
    }
}

impl Browser {
    fn send(&self, cmd: Cmd) {
        let q = self.queue.lock().unwrap();
        if let Some(tx) = q.as_ref() {
            let _ = tx.send(cmd);
        }
        nudge();
    }
}

/// Build a wry::Rect from physical pixels. wry::set_bounds multiplies by the DPI scale factor,
/// so it expects logical pixels -- but we receive physical pixels from the frontend.
/// The webview is a child window, so its DPI scale matches the window it is parented to.
/// The parent window's DPI scale factor (physical / logical), for converting the physical pixels
/// the frontend sends into the logical units wry's set_bounds expects. wry runs every bound through
/// to_physical(scale), which multiplies -- so a Physical variant gets double-scaled; feeding it
/// Logical (physical / scale) lands on the physical pixels we were given.
fn parent_scale() -> f64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
        let hwnd = WINDOW_HWND.load(std::sync::atomic::Ordering::Relaxed) as *mut std::ffi::c_void;
        if hwnd.is_null() { return 1.0; }
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi == 0 { return 1.0; }
        dpi as f64 / 96.0
    }
    #[cfg(not(windows))]
    { 1.0 }
}

/// Build a wry::Rect from physical pixels, converted to the logical units wry expects.
fn rect(x: u32, y: u32, w: u32, h: u32) -> wry::Rect {
    // TEMP DIAGNOSTIC: log what we send and what the window thread thinks the scale is
    crate::sys::log(&format!("browser: rect({x},{y},{w},{h}) scale={}", parent_scale()));
    let scale = parent_scale();
    wry::Rect {
        position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition {
            x: x as f64 / scale,
            y: y as f64 / scale,
        }),
        size: wry::dpi::Size::Logical(wry::dpi::LogicalSize {
            width: w as f64 / scale,
            height: h as f64 / scale,
        }),
    }
}


/// The WebContext for this conversation, created on first use: one per conversation, so all its tabs share
/// one WebView2 browser process (and one debug port). On Windows a WebContext is just a data-directory
/// record, and different browser args need different data directories -- which each conversation gets anyway.
/// Returns a leaked reference: the context must outlive every tab built from it, and CTXS (a thread-local
/// RefCell) can't hand out a borrow that survives the call.
fn context_for(conversation: &str) -> Result<&'static wry::WebContext, String> {
    CTXS.with(|c| {
        let map = c.borrow();
        if let Some(ctx) = map.get(conversation) {
            // safe: the context lives in the thread-local for the process lifetime; we only hand out a shared
            // reference to build a webview from it, and CTXS is only ever mutated from this same thread
            return unsafe { Ok(&*(ctx as *const wry::WebContext)) };
        }
        Err("the browser context vanished".into())
    })
}

/// Create (or reuse) this conversation's WebContext, and return a leaked reference to it.
fn ensure_context(conversation: &str) -> Result<&'static mut wry::WebContext, String> {
    CTXS.with(|c| {
        let mut map = c.borrow_mut();
        if !map.contains_key(conversation) {
            let dir = crate::paths::sub("browser").join(sanitize(conversation));
            let _ = std::fs::create_dir_all(&dir);
            map.insert(conversation.to_string(), wry::WebContext::new(Some(dir)));
        }
        let ctx = map.get_mut(conversation).ok_or("the browser context vanished")?;
        // leak the reference: the context lives in the thread-local for the process lifetime
        unsafe { Ok(std::mem::transmute::<&mut wry::WebContext, &'static mut wry::WebContext>(ctx)) }
    })
}

/// Build (or reuse) the conversation's pane: its context and its first tab.
fn build_pane(conversation: &str, url: &str, x: u32, y: u32, w: u32, h: u32, debug_port: u16) -> Result<(), String> {
    let start = std::time::Instant::now();
    crate::sys::log(&format!("browser: build_pane starting for {conversation}"));
    {
        let inner = instance().inner.lock().unwrap();
        if let Some(e) = inner.panes.get(conversation) {
            if !e.tabs.is_empty() {
                return Ok(()); // already open
            }
        }
    }
    let tab = build_tab(conversation, url, debug_port, (x, y, w, h))?;
    {
        let mut inner = instance().inner.lock().unwrap();
        let e = inner.panes.entry(conversation.to_string()).or_default();
        e.tabs = vec![TabState { id: tab.clone(), url: url.to_string(), title: String::new() }];
        e.active = 0;
    }
    show_only(&tab_key(conversation, &tab));
    crate::sys::log(&format!("browser: build_pane completed in {:?}", start.elapsed()));
    Ok(())
}

/// Build one tab in the conversation's context and show it. Returns the new tab's id.
fn build_tab(conversation: &str, url: &str, debug_port: u16, fallback: (u32, u32, u32, u32)) -> Result<String, String> {
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let mut id = format!("t{millis}");
    // two tabs in the same millisecond would collide -- bump until free
    while PANES.with(|p| p.borrow().keys().any(|k| k == &tab_key(conversation, &id))) {
        id = format!("t{millis}x{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros()).unwrap_or(0) % 1000);
    }
    let (bounds, show) = {
        let inner = instance().inner.lock().unwrap();
        match inner.panes.get(conversation) {
            Some(e) => (rect(e.x, e.y, e.w, e.h), true),
            // no registry entry yet (first open): the caller passes x/y/w/h through the command -- take those
            None => (rect(fallback.0, fallback.1, fallback.2, fallback.3), true),
        }
    };
    let ctx = ensure_context(conversation)?;
    // the debug port rides on the first tab's browser args (one process per conversation); later tabs reuse it
    let args = if debug_port > 0 {
        format!("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required --remote-debugging-port={debug_port}")
    } else {
        String::new()
    };
    let builder = wry::WebViewBuilder::new_with_web_context(ctx)
        .with_url(url)
        .with_bounds(bounds)
        // show it right away: wry's set_visible does SetWindowPos BEFORE controller.SetIsVisible, and a
        // child window left hidden can never be shown again (the pane would hang forever)
        .with_visible(show)
        .with_clipboard(true)
        .with_devtools(false)
        // links open outside the pane (the app's own window pins navigation to its origin; this one must not)
        .with_new_window_req_handler(|to: String, _| {
            crate::sys::open_url(&to);
            wry::NewWindowResponse::Deny
        })
        .with_document_title_changed_handler({
            let conversation = conversation.to_string();
            let tab = id.clone();
            move |title: String| {
                // try_lock: this runs on the event loop thread (WebView2 callbacks dispatch there),
                // and the same thread may already hold the lock elsewhere in the pump cycle.
                if let Ok(mut inner) = instance().inner.try_lock() {
                    if let Some(e) = inner.panes.get_mut(&conversation) {
                        if let Some(t) = e.tabs.iter_mut().find(|t| t.id == tab) {
                            t.title = title;
                        }
                    }
                }
            }
        });
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        if args.is_empty() { builder } else { builder.with_additional_browser_args(args) }
    };
    let webview = builder.build_as_child(window_handle().ok_or("the window handle is not installed")?).map_err(|e| e.to_string())?;
    crate::sys::log(&format!("browser: build_tab {conversation}/{id} completed"));
    PANES.with(|p| p.borrow_mut().insert(tab_key(conversation, &id), webview));
    Ok(id)
}
// The window handle is shared across threads: nudge() (called from the HTTP server thread) needs it to
// post WM_NULL. The Window itself is !Sync, so only the raw HWND is stored globally -- safe because
// it is set once before the event loop starts and lives for the process lifetime.
static WINDOW_HWND: std::sync::atomic::AtomicPtr<std::ffi::c_void> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// window::run hands its window handle over once, before the loop starts.
pub fn set_window_handle(window: &tao::window::Window) {
    use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(h) = window.window_handle() {
        if let RawWindowHandle::Win32(h) = h.as_raw() {
            WINDOW_HWND.store(h.hwnd.get() as *mut _, std::sync::atomic::Ordering::Release);
        }
    }
    // also store the typed reference for build_pane (event loop thread only)
    WINDOW_REF.with(|h| *h.borrow_mut() = Some(window));
}

thread_local! {
    static WINDOW_REF: std::cell::RefCell<Option<*const tao::window::Window>> = const { std::cell::RefCell::new(None) };
}

fn window_handle() -> Option<&'static tao::window::Window> {
    // only called from the event loop thread (build_pane); set by set_window_handle
    WINDOW_REF.with(|h| unsafe { (*h.borrow()).as_ref().map(|w| &**w as *const _) }.map(|w| unsafe { &*w }))
}

fn window_hwnd() -> *mut std::ffi::c_void {
    WINDOW_HWND.load(std::sync::atomic::Ordering::Acquire)
}

// ---------------------------------------------------------------- the endpoints' view

/// Open (or reuse) the pane for a conversation. Returns its state.
pub fn open(conversation: &str, url: &str, x: u32, y: u32, w: u32, h: u32) -> Result<Value, String> {
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    let (url, needs_approval) = check_url("", url)?;
    if needs_approval {
        check_url_approval(&url)?;
    }
    let port = free_port()?;
    let (tx, rx) = mpsc::channel();
    instance().send(Cmd::Open {
        conversation: conversation.to_string(),
        url: url.clone(),
        x,
        y,
        w,
        h,
        debug_port: port,
        reply: tx,
    });
    rx.recv_timeout(std::time::Duration::from_secs(20))
        .map_err(|_| "the browser pane took too long to open.".to_string())??;
    Ok(state_of(conversation))
}

pub fn navigate(conversation: &str, url: &str) -> Result<Value, String> {
    crate::sys::log(&format!("browser::navigate: HTTP thread sending Navigate for {conversation}"));
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    let (url, needs_approval) = check_url("", url)?;
    if needs_approval {
        check_url_approval(&url)?;
    }
    let (tx, rx) = mpsc::channel();
    instance().send(Cmd::Navigate { conversation: conversation.to_string(), url, reply: tx });
    crate::sys::log("browser::navigate: HTTP thread waiting for Navigate reply");
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|_| "the page took too long to answer.".to_string())??;
    // let the window thread read the real url back (redirects, relative paths)
    let (tx2, rx2) = mpsc::channel();
    instance().send(Cmd::Url { conversation: conversation.to_string(), reply: tx2 });
    crate::sys::log("browser::navigate: HTTP thread waiting for Url reply");
    let url = match rx2.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Ok(u)) => u,
        _ => String::new(),
    };
    let mut inner = instance().inner.lock().unwrap();
    if let Some(e) = inner.panes.get_mut(conversation) {
        if let Some(t) = e.tabs.get_mut(e.active) {
            t.url = url;
        }
    }
    Ok(state_of(conversation))
}

/// Open a new tab in this conversation's pane (same browser process, same cookies).
pub fn new_tab(conversation: &str, url: &str) -> Result<Value, String> {
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    let (url, needs_approval) = check_url("", url)?;
    if needs_approval {
        check_url_approval(&url)?;
    }
    let (tx, rx) = mpsc::channel();
    instance().send(Cmd::NewTab { conversation: conversation.to_string(), url, reply: tx });
    rx.recv_timeout(std::time::Duration::from_secs(20))
        .map_err(|_| "the new tab took too long to open.".to_string())??;
    Ok(state_of(conversation))
}

/// Show this tab (hiding the others).
pub fn select_tab(conversation: &str, tab: &str) -> Result<Value, String> {
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    let (tx, rx) = mpsc::channel();
    instance().send(Cmd::SelectTab { conversation: conversation.to_string(), tab: tab.to_string(), reply: tx });
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|_| "the tab switch took too long.".to_string())??;
    Ok(state_of(conversation))
}

/// Close this tab; the pane goes with it when it was the last one.
pub fn close_tab(conversation: &str, tab: &str) -> Result<Value, String> {
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    let (tx, rx) = mpsc::channel();
    instance().send(Cmd::CloseTab { conversation: conversation.to_string(), tab: tab.to_string(), reply: tx });
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|_| "closing the tab took too long.".to_string())??;
    Ok(state_of(conversation))
}

/// The frontend reports the pane's rect (physical px, window client coordinates) on layout, resize and tab switch.
pub fn bounds(conversation: &str, x: u32, y: u32, w: u32, h: u32, visible: bool) -> Result<Value, String> {
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    instance().send(Cmd::Bounds { conversation: conversation.to_string(), x, y, w, h, visible });
    Ok(json!({"ok": true}))
}

pub fn close(conversation: &str) -> Result<Value, String> {
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    instance().send(Cmd::Close { conversation: conversation.to_string() });
    Ok(json!({"ok": true}))
}

/// Everything the frontend shows about one conversation's pane.
pub fn state(conversation: &str) -> Result<Value, String> {
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    // make sure the url is fresh (the window thread owns the truth)
    let (tx, rx) = mpsc::channel();
    instance().send(Cmd::Url { conversation: conversation.to_string(), reply: tx });
    if let Ok(Ok(u)) = rx.recv_timeout(std::time::Duration::from_secs(3)) {
        let mut inner = instance().inner.lock().unwrap();
        if let Some(e) = inner.panes.get_mut(conversation) {
            if let Some(t) = e.tabs.get_mut(e.active) {
                t.url = u;
            }
        }
    }
    Ok(state_of(conversation))
}

fn state_of(conversation: &str) -> Value {
    let inner = instance().inner.lock().unwrap();
    match inner.panes.get(conversation) {
        Some(e) => json!({
            "open": true,
            "conversation": e.conversation,
            "tabs": e.tabs,
            "active": e.active,
            "url": e.active_url(),
            "title": e.active_title(),
            "x": e.x, "y": e.y, "w": e.w, "h": e.h,
            "visible": e.visible,
            "debug_port": e.debug_port,
        }),
        None => json!({"open": false}),
    }
}

fn sanitize(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

fn valid_conversation(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn free_port() -> Result<u16, String> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .map(|l| l.local_addr().map(|a| a.port()).unwrap_or(0))
        .map_err(|e| e.to_string())
}

/// The pane's CDP endpoint, for Lumi's tools (step 2): http://127.0.0.1:<port>/json lists the page target.
pub fn cdp_endpoint(conversation: &str) -> Option<u16> {
    let inner = instance().inner.lock().unwrap();
    inner.panes.get(conversation).map(|e| e.debug_port).filter(|p| *p > 0)
}

/// Record that the user drove the pane (mouse or key in the pane's area) -- the one-driver rule for step 2 reads
/// this timestamp. The frontend posts it; the pane's own webview gets native input, so this is for Lumi's tools.
pub fn note_user_input(conversation: &str) {
    let mut inner = instance().inner.lock().unwrap();
    if let Some(e) = inner.panes.get_mut(conversation) {
        e.last_user_input = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    }
}

pub fn last_user_input(conversation: &str) -> u64 {
    let inner = instance().inner.lock().unwrap();
    inner.panes.get(conversation).map(|e| e.last_user_input).unwrap_or(0)
}

/// Close every pane (app exit).
pub fn shutdown() {
    let inner = instance().inner.lock().unwrap();
    for c in inner.panes.keys().cloned().collect::<Vec<_>>() {
        instance().send(Cmd::Close { conversation: c });
    }
}
