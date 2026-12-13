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

/// One pane's plain state. The webview itself lives on the window thread, behind a command queue.
#[derive(Default, Clone)]
struct PaneState {
    conversation: String,
    url: String,
    title: String,
    /// Physical pixels, relative to the window's client area (what the frontend sends after scaling).
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    visible: bool,
    /// The CDP port this pane's browser process listens on (0 until the pane is built).
    debug_port: u16,
    last_user_input: u64,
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
    /// Build (or reuse) the pane for this conversation, then reply with the result.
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
    /// The pane's current url, read on the window thread (WebView::url is thread-bound).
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
                let mut inner = instance().inner.lock().unwrap();
                if let Some(e) = inner.panes.get_mut(&conversation) {
                    e.x = x;
                    e.y = y;
                    e.w = w;
                    e.h = h;
                    e.visible = visible && w > 0 && h > 0;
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
    static PANES: std::cell::RefCell<HashMap<String, wry::WebView>> = std::cell::RefCell::new(HashMap::new());
}

fn with_webview<R>(conversation: &str, f: impl FnOnce(&wry::WebView) -> R) -> Result<R, String> {
    // only the event loop thread may touch WebView; pump_webview is called from there, so this is safe in practice
    PANES.with(|p| {
        let p = p.borrow();
        match p.get(conversation) {
            Some(wv) => Ok(f(wv)),
            None => Err("that conversation has no browser pane open".into()),
        }
    })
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
    crate::sys::log("browser: pump_one starting");
    let browser = instance();
    match cmd {
        Cmd::Open { conversation, url, x, y, w, h, debug_port, reply } => {
            let r = build_pane(&conversation, &url, x, y, w, h, debug_port);
            {
                let mut inner = browser.inner.lock().unwrap();
                if r.is_ok() {
                    let e = inner.panes.entry(conversation.clone()).or_default();
                    e.conversation = conversation;
                    e.url = url;
                    e.x = x;
                    e.y = y;
                    e.w = w;
                    e.h = h;
                    e.debug_port = debug_port;
                    e.visible = w > 0 && h > 0;
                    inner.shown = e.conversation.clone();
                }
            }
            let _ = reply.send(r);
        }
        Cmd::Navigate { conversation, url, reply } => {
        crate::sys::log(&format!("browser: pump_one Navigate for {conversation} url={url}"));
            let r = match with_webview(&conversation, |wv| wv.load_url(&url).map_err(|e| e.to_string())) {
                Ok(inner) => inner,
                Err(e) => Err(e),
            };
            if r.is_ok() {
                let mut inner = browser.inner.lock().unwrap();
                if let Some(e) = inner.panes.get_mut(&conversation) {
                    e.url = url;
                }
            }
            let _ = reply.send(r);
        }
        Cmd::Bounds { conversation, x, y, w, h, visible } => {
            crate::sys::log(&format!("browser: bounds {conversation} {w}x{h}@{x},{y} visible={visible}"));
            let _ = with_webview(&conversation, |wv| -> Result<(), String> {
                // set bounds first, then visibility: set_visible calls SetWindowPos before
                // controller.SetIsVisible, so the order matters (wry webview2 set_visible)
                wv.set_bounds(rect(x, y, w, h)).map_err(|e| e.to_string())?;
                if visible && w > 0 && h > 0 {
                    wv.set_visible(true).map_err(|e| e.to_string())?;
                }
                Ok(())
            });
        }
        Cmd::Url { conversation, reply } => {
        crate::sys::log(&format!("browser: pump_one Url for {conversation}"));
            let r = match with_webview(&conversation, |wv| wv.url().map_err(|e| e.to_string())) {
                Ok(inner) => inner,
                Err(e) => Err(e),
            };
            let _ = reply.send(r);
        }
        Cmd::Close { conversation } => {
            PANES.with(|p| p.borrow_mut().remove(&conversation));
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

fn rect(x: u32, y: u32, w: u32, h: u32) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::PhysicalPosition { x: x as f64, y: y as f64 }.into(),
        size: wry::dpi::PhysicalSize { width: w as f64, height: h as f64 }.into(),
    }
}

fn build_pane(conversation: &str, url: &str, x: u32, y: u32, w: u32, h: u32, debug_port: u16) -> Result<(), String> {
    if PANES.with(|p| p.borrow().contains_key(conversation)) {
        return Ok(());
    }
    let start = std::time::Instant::now();
    crate::sys::log(&format!("browser: build_pane starting for {conversation}"));
    // a dedicated data directory per pane: clean cookies/storage (what Claude Code's pane gives) and wry's rule
    // that different browser args need different data directories
    let dir = crate::paths::sub("browser").join(sanitize(conversation));
    let _ = std::fs::create_dir_all(&dir);
    let mut ctx = wry::WebContext::new(Some(dir));
    // keep wry's own defaults (see WebViewBuilderExtWindows docs) and add the debug port
    let args = format!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required --remote-debugging-port={debug_port}"
    );
    let builder = wry::WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url(url)
        .with_bounds(rect(x, y, w, h))
        // show it right away: wry's set_visible does SetWindowPos BEFORE controller.SetIsVisible, and a
        // child window left hidden can never be shown again (the pane would hang forever)
        .with_visible(true)
        .with_clipboard(true)
        .with_devtools(false)
        // links open outside the pane (the app's own window pins navigation to its origin; this one must not)
        .with_new_window_req_handler(|to: String, _| {
            crate::sys::open_url(&to);
            wry::NewWindowResponse::Deny
        })
        .with_document_title_changed_handler({
            let conversation = conversation.to_string();
            move |title: String| {
                // try_lock: this runs on the event loop thread (WebView2 callbacks dispatch there),
                // and the same thread may already hold the lock elsewhere in the pump cycle.
                if let Ok(mut inner) = instance().inner.try_lock() {
                    if let Some(e) = inner.panes.get_mut(&conversation) {
                        e.title = title;
                    }
                }
            }
        });
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_additional_browser_args(args)
    };
    let webview = builder.build_as_child(window_handle().ok_or("the window handle is not installed")?).map_err(|e| e.to_string())?;
    crate::sys::log(&format!("browser: build_pane completed in {:?}", start.elapsed()));
    PANES.with(|p| p.borrow_mut().insert(conversation.to_string(), webview));
    Ok(())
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
    // the pane starts on about:blank: the URL rule (workspace files, localhost) is for navigation, and an
    // empty or blank start must not require a picked workspace
    let url = if url.trim().is_empty() || url.eq_ignore_ascii_case("about:blank") {
        "about:blank".to_string()
    } else {
        crate::shots::target_url("", url).map_err(|r| r.0)?
    };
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
    // the pane starts on about:blank: the URL rule (workspace files, localhost) is for navigation, and an
    // empty or blank start must not require a picked workspace
    let url = if url.trim().is_empty() || url.eq_ignore_ascii_case("about:blank") {
        "about:blank".to_string()
    } else {
        crate::shots::target_url("", url).map_err(|r| r.0)?
    };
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
        e.url = url;
    }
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
            e.url = u;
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
            "url": e.url,
            "title": e.title,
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
