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
    /// Sequence number of the newest bounds report applied. Each HTTP request runs on its own thread, so
    /// reports can reach us out of order; a stale "visible" landing after a "hide" would float the native
    /// pane over whatever panel the user moved to.
    bounds_seq: u64,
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
    /// A CDP target closed on its own (the user closed the tab from the webview's chrome): drop it from
    /// the registry so it doesn't stay selectable.
    TargetGone {
        conversation: String,
        tab: String,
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
        seq: u64,
    },
    /// Back (-1), forward (1) or reload (0) in the active tab.
    History {
        conversation: String,
        delta: i32,
        reply: mpsc::Sender<Result<(), String>>,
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

/// Wire the registry (once, from main()). The `headless` build calls this directly -- there is no window thread,
/// so commands are applied by the registry pump itself (see registry_pump's headless arm).
pub fn init_registry() -> Result<(), String> {
    let browser = Browser {
        inner: Mutex::new(Inner { panes: HashMap::new(), shown: String::new(), bounds_seq: 0 }),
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
    Ok(())
}

/// main() calls this once, on the window thread's setup, before the event loop starts. The window handle is
/// installed here (tao::window::Window is Clone on Windows? no -- it isn't, so the handle is stored as a
/// HasWindowHandle proxy: see set_window, called from window::run with the real window).
#[cfg(feature = "ui")]
pub fn init() -> Result<(), String> {
    init_registry()?;
    // the event loop drains webview commands through pump_webview()
    let (wtx, wrx) = mpsc::channel::<Cmd>();
    *WEBVIEW_QUEUE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(wrx);
    *WEBVIEW_SENDER.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(wtx);
    Ok(())
}

// The pump thread only keeps the registry HashMap updated for reads from HTTP; every WebView call goes through
// webview_sender to the event loop. Splitting them keeps the !Send WebView handle on its thread.
fn registry_pump(rx: mpsc::Receiver<Cmd>) {
    while let Ok(cmd) = rx.recv() {
        // the headless build has no event loop: the registry pump thread applies every command itself
        #[cfg(not(feature = "ui"))]
        {
            hl::pump_one(cmd);
            continue;
        }
        // registry-only commands are applied here; webview commands are re-sent by the caller's reply path
        #[cfg(feature = "ui")]
        match cmd {
            Cmd::Bounds { conversation, x, y, w, h, visible, seq } => {
                {
                    let mut inner = instance().inner.lock().unwrap();
                    if seq < inner.bounds_seq {
                        continue; // an older report that lost the race: the newer one already decided
                    }
                    inner.bounds_seq = seq;
                    if visible && w > 0 && h > 0 {
                        inner.shown = conversation.clone();
                        if let Some(e) = inner.panes.get_mut(&conversation) {
                            e.x = x;
                            e.y = y;
                            e.w = w;
                            e.h = h;
                            e.visible = true;
                        }
                    } else {
                        // hiding is never conversation-specific: whatever is on screen goes, so a hide
                        // sent after a conversation switch still takes the old pane down
                        inner.shown = String::new();
                        for e in inner.panes.values_mut() {
                            e.visible = false;
                        }
                    }
                }
                // forward to the event loop too: it owns the native webview
                if let Some(tx) = WEBVIEW_SENDER.get().and_then(|s| s.lock().unwrap().clone()) {
                    let _ = tx.send(Cmd::Bounds { conversation, x, y, w, h, visible, seq });
                }
                nudge();
            }
            other => {
                // hand back to the event loop through the webview queue (installed by window::run)
                if let Some(tx) = WEBVIEW_SENDER.get().and_then(|s| s.lock().unwrap().clone()) {
                    let _ = tx.send(other);
                }
                nudge();
            }
        }
    }
}

// The windowed build's native panes (wry WebView2 on the event loop thread). The headless build's pane
// backend is the `hl` module at the bottom of this file -- same registry, same commands.

thread_local! {
    /// Every built tab, keyed "conv/tab". The active one is visible; the rest are hidden behind it.
    #[cfg(feature = "ui")]
    static PANES: std::cell::RefCell<HashMap<String, wry::WebView>> = std::cell::RefCell::new(HashMap::new());
    /// This thread's WebContexts, keyed by conversation -- one per conversation, shared by all its tabs
    /// (one WebView2 browser process, one debug port, so every tab of a conversation is one CDP endpoint).
    #[cfg(feature = "ui")]
    static CTXS: std::cell::RefCell<HashMap<String, wry::WebContext>> = std::cell::RefCell::new(HashMap::new());
}

/// The key a tab is stored under.
#[cfg(feature = "ui")]
fn tab_key(conversation: &str, tab: &str) -> String {
    format!("{conversation}/{tab}")
}

#[cfg(feature = "ui")]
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

thread_local! {
    /// What the last reconcile left on screen: the tab key and its rect (physical px).
    #[cfg(feature = "ui")]
    static ON_SCREEN: std::cell::RefCell<Option<(String, (u32, u32, u32, u32))>> = const { std::cell::RefCell::new(None) };
}

/// Make the native webviews match the registry: exactly the shown conversation's active tab is visible, at
/// the registry's rect, and every other built tab is hidden. This is the ONE place visibility and bounds are
/// applied, so a stale pane (another conversation, a closed panel, a tab that was switched away from) can
/// never be left floating over the app, where it would swallow clicks and keystrokes. `force` re-applies
/// even when nothing changed (after a tab was built or switched).
///
/// A webview that fails is dropped: a dead child window left in the map is retried on every pass.
#[cfg(feature = "ui")]
fn reconcile(force: bool) {
    let want: Option<(String, (u32, u32, u32, u32))> = {
        let inner = instance().inner.lock().unwrap();
        inner.panes.get(&inner.shown).filter(|e| e.visible && e.w > 0 && e.h > 0).and_then(|e| {
            e.tabs.get(e.active).map(|t| (tab_key(&inner.shown, &t.id), (e.x, e.y, e.w, e.h)))
        })
    };
    let prev = ON_SCREEN.with(|o| o.borrow().clone());
    if !force && prev == want {
        return;
    }
    let all: Vec<String> = PANES.with(|p| p.borrow().keys().cloned().collect());
    // keyboard focus may be inside the pane that is about to go: hand it back to the app window first, or
    // typing in the composer does nothing (the app looks frozen) until something else takes the focus
    let leaving = prev.as_ref().map(|(k, _)| k.clone()).filter(|k| want.as_ref().map(|(w, _)| w != k).unwrap_or(true));
    if let Some(k) = leaving {
        let _ = with_webview(&k, |wv| wv.focus_parent());
    }
    let mut dead: Vec<String> = vec![];
    for k in all {
        let on = want.as_ref().map(|(w, _)| w == &k).unwrap_or(false);
        let r = with_webview(&k, |wv| -> Result<(), String> {
            if on {
                let (x, y, w, h) = want.as_ref().unwrap().1;
                // bounds first, then visibility
                wv.set_bounds(rect(x, y, w, h)).map_err(|e| e.to_string())?;
                wv.set_visible(true).map_err(|e| e.to_string())
            } else {
                wv.set_visible(false).map_err(|e| e.to_string())
            }
        });
        let failed = matches!(r, Err(_) | Ok(Err(_)));
        if failed {
            crate::sys::log(&format!("browser: reconcile {k} failed -- dropping it"));
            dead.push(k);
        }
    }
    if !dead.is_empty() {
        PANES.with(|p| {
            let mut p = p.borrow_mut();
            for k in &dead {
                p.remove(k);
            }
        });
    }
    ON_SCREEN.with(|o| *o.borrow_mut() = want.filter(|(k, _)| !dead.contains(k)));
}

/// The event loop calls this every iteration: webview commands meant for this thread are applied here.
#[cfg(feature = "ui")]
pub fn pump_webview() {
    // try_lock, never lock: building a webview (WebView2's environment start) pumps messages, which can
    // re-enter the event loop on this very thread -- a blocking lock there would deadlock the whole window
    let q = WEBVIEW_QUEUE.get();
    let Some(guard) = q.and_then(|q| q.try_lock().ok()) else { return };
    let Some(rx) = guard.as_ref() else { return };
    let mut cmds: Vec<Cmd> = vec![];
    while let Ok(cmd) = rx.try_recv() {
        cmds.push(cmd);
    }
    drop(guard);
    // a burst of bounds reports (a window drag) collapses to the newest one
    let last_bounds = cmds.iter().rposition(|c| matches!(c, Cmd::Bounds { .. }));
    for (i, cmd) in cmds.into_iter().enumerate() {
        if matches!(cmd, Cmd::Bounds { .. }) && Some(i) != last_bounds {
            continue;
        }
        pump_one(cmd);
    }
    reconcile(false);
}

#[cfg(feature = "ui")]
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
            reconcile(true);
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
                {
                    let mut inner = browser.inner.lock().unwrap();
                    if let Some(e) = inner.panes.get_mut(&conversation) {
                        e.tabs.push(TabState { id: tab.clone(), url, title: String::new() });
                        e.active = e.tabs.len() - 1;
                    }
                }
                reconcile(true);
            }
            let _ = reply.send(r);
        }
        Cmd::SelectTab { conversation, tab, reply } => {
            let key = tab_key(&conversation, &tab);
            let r = match PANES.with(|p| p.borrow().contains_key(&key)) {
                true => {
                    {
                        let mut inner = browser.inner.lock().unwrap();
                        if let Some(e) = inner.panes.get_mut(&conversation) {
                            if let Some(i) = e.tabs.iter().position(|t| t.id == tab) {
                                e.active = i;
                            }
                        }
                    }
                    reconcile(true);
                    Ok(())
                }
                false => Err("that tab is not open".into()),
            };
            let _ = reply.send(r);
        }
        Cmd::CloseTab { conversation, tab, reply } => {
            let key = tab_key(&conversation, &tab);
            let existed = PANES.with(|p| p.borrow_mut().remove(&key)).is_some();
            let r = {
                let mut inner = browser.inner.lock().unwrap();
                if let Some(e) = inner.panes.get_mut(&conversation) {
                    if let Some(i) = e.tabs.iter().position(|t| t.id == tab) {
                        e.tabs.remove(i);
                        if e.tabs.is_empty() {
                            // last tab: the whole pane goes
                            drop(inner);
                            let mut inner = browser.inner.lock().unwrap();
                            inner.panes.remove(&conversation);
                            if inner.shown == conversation {
                                inner.shown = String::new();
                            }
                        } else {
                            e.active = e.active.min(e.tabs.len() - 1);
                        }
                        Ok(())
                    } else if existed {
                        // the webview existed but the registry lost track of it (e.g. after TargetGone)
                        Ok(())
                    } else {
                        Err("that tab is not open".into())
                    }
                } else {
                    Err("that conversation has no browser open".into())
                }
            };
            // the last tab took the pane with it: its context (and browser process) goes too
            if !browser.inner.lock().unwrap().panes.contains_key(&conversation) {
                CTXS.with(|c| c.borrow_mut().remove(&conversation));
            }
            reconcile(true);
            let _ = reply.send(r);
        }
        Cmd::TargetGone { conversation, tab } => {
            // the user closed the tab in the webview itself (its chrome X / target destroyed): drop it from
            // the registry so it isn't selectable any more. The webview itself goes with CloseTab.
            let mut inner = browser.inner.lock().unwrap();
            if let Some(e) = inner.panes.get_mut(&conversation) {
                if let Some(i) = e.tabs.iter().position(|t| t.id == tab) {
                    e.tabs.remove(i);
                    if e.tabs.is_empty() {
                        drop(inner);
                        let mut inner = browser.inner.lock().unwrap();
                        inner.panes.remove(&conversation);
                        if inner.shown == conversation {
                            inner.shown = String::new();
                        }
                        drop(inner);
                        reconcile(true);
                        return;
                    }
                    e.active = e.active.min(e.tabs.len() - 1);
                }
            }
            drop(inner);
            reconcile(true);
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
        // the registry pump already recorded the rect and who is shown; reconcile() (end of the pump pass)
        // applies it to the native webviews
        Cmd::Bounds { .. } => {}
        Cmd::History { conversation, delta, reply } => {
            let js = match delta { d if d < 0 => "history.back()", d if d > 0 => "history.forward()", _ => "location.reload()" };
            let r = match active_tab(&browser, &conversation) {
                Some(key) => with_webview(&key, |wv| wv.evaluate_script(js).map_err(|e| e.to_string())),
                None => Err("that conversation has no browser tab open".into()),
            }.and_then(|x| x);
            let _ = reply.send(r);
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
            {
                let mut inner = browser.inner.lock().unwrap();
                inner.panes.remove(&conversation);
                if inner.shown == conversation {
                    inner.shown = String::new();
                }
            }
            reconcile(true);
        }
    }
}

/// Create (or reuse) this conversation's WebContext, and return a leaked reference to it.
#[cfg(feature = "ui")]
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
#[cfg(feature = "ui")]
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
    reconcile(true);
    crate::sys::log(&format!("browser: build_pane completed in {:?}", start.elapsed()));
    Ok(())
}

/// Build one tab in the conversation's context and show it. Returns the new tab's id.
#[cfg(feature = "ui")]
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

// ---------------------------------------------------------------- the headless build's pane backend
//
// No window, no wry: a conversation's "pane" is one Chromium process started with --headless=new, its own
// debug port and its own profile dir -- the same browser shots::capture uses for a throwaway picture, except
// it lives as long as its conversation. Tabs are real CDP targets in that one process: a tab is opened with
// Target.createTarget (so the registry's tab ids match what /json lists, and shots::pane's `tab` matching by
// url fragment works as usual). Every command runs on the registry thread.

#[cfg(not(feature = "ui"))]
mod hl {
    use super::*;

    /// One live Chromium process per conversation, keyed by conversation id.
    static PROCS: OnceLock<Mutex<HashMap<String, std::process::Child>>> = OnceLock::new();

    fn procs() -> &'static Mutex<HashMap<String, std::process::Child>> {
        PROCS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn pump_one(cmd: Cmd) {
        let browser = instance();
        match cmd {
            Cmd::Open { conversation, url, x, y, w, h, debug_port, reply } => {
                let r = start_chrome(&conversation, &url, debug_port).and_then(|()| {
                    wait_port(debug_port, std::time::Instant::now() + std::time::Duration::from_secs(20))?;
                    // the process was started on `url`: its first page target is this pane's first tab
                    let targets = list_targets(debug_port)?;
                    let id = targets.iter().find(|t| t["type"] == "page")
                        .and_then(|t| t["id"].as_str()).unwrap_or("").to_string();
                    if id.is_empty() {
                        return Err("the browser opened no page".to_string());
                    }
                    let mut inner = browser.inner.lock().unwrap();
                    let e = inner.panes.entry(conversation.clone()).or_default();
                    e.conversation = conversation.clone();
                    e.debug_port = debug_port;
                    e.x = x;
                    e.y = y;
                    e.w = w;
                    e.h = h;
                    e.visible = w > 0 && h > 0;
                    e.tabs = vec![TabState { id, url: url.to_string(), title: String::new() }];
                    e.active = 0;
                    inner.shown = conversation;
                    Ok(())
                });
                let _ = reply.send(r);
            }
            Cmd::NewTab { conversation, url, reply } => {
                let port = browser.inner.lock().unwrap().panes.get(&conversation).map(|e| e.debug_port).unwrap_or(0);
                let r = match (port, create_target(port, &url)) {
                    (0, _) => Err("this conversation has no browser open".into()),
                    (_, Err(e)) => Err(e),
                    (_, Ok(id)) => {
                        let mut inner = browser.inner.lock().unwrap();
                        if let Some(e) = inner.panes.get_mut(&conversation) {
                            e.tabs.push(TabState { id: id.clone(), url, title: String::new() });
                            e.active = e.tabs.len() - 1;
                        }
                        Ok(id)
                    }
                };
                let _ = reply.send(r);
            }
            Cmd::SelectTab { conversation, tab, reply } => {
                let r = {
                    let mut inner = browser.inner.lock().unwrap();
                    match inner.panes.get_mut(&conversation).and_then(|e| e.tabs.iter().position(|t| t.id == tab)) {
                        Some(i) => {
                            inner.panes.get_mut(&conversation).unwrap().active = i;
                            Ok(())
                        }
                        None => Err("that tab is not open".into()),
                    }
                };
                let _ = reply.send(r);
            }
            Cmd::CloseTab { conversation, tab, reply } => {
                let port = browser.inner.lock().unwrap().panes.get(&conversation).map(|e| e.debug_port).unwrap_or(0);
                let _ = close_target(port, &tab);
                let r = {
                    let mut inner = browser.inner.lock().unwrap();
                    if let Some(e) = inner.panes.get_mut(&conversation) {
                        if let Some(i) = e.tabs.iter().position(|t| t.id == tab) {
                            e.tabs.remove(i);
                            if e.tabs.is_empty() {
                                drop(inner);
                                stop_chrome(&conversation);
                                let mut inner = browser.inner.lock().unwrap();
                                inner.panes.remove(&conversation);
                                if inner.shown == conversation {
                                    inner.shown = String::new();
                                }
                            } else {
                                e.active = e.active.min(e.tabs.len() - 1);
                            }
                            Ok(())
                        } else {
                            Err("that tab is not open".into())
                        }
                    } else {
                        Err("that conversation has no browser open".into())
                    }
                };
                let _ = reply.send(r);
            }
            Cmd::Navigate { conversation, url, reply } => {
                let port = browser.inner.lock().unwrap().panes.get(&conversation).map(|e| e.debug_port).unwrap_or(0);
                let active = browser.inner.lock().unwrap().panes.get(&conversation).and_then(|e| e.tabs.get(e.active).cloned());
                let r = match (port, active) {
                    (0, _) => Err("that conversation has no browser open".into()),
                    (_, None) => Err("that conversation has no browser tab open".into()),
                    (_, Some(t)) => {
                        // navigate the target; the registry's url follows from the page itself
                        match cdp_send(port, &t.id, "Page.navigate", json!({"url": url})) {
                            Ok(_) => Ok(()),
                            Err(e) => Err(e),
                        }
                    }
                };
                let _ = reply.send(r);
            }
            Cmd::TargetGone { conversation, tab } => {
                // a CDP target closed on its own: drop it from the registry
                let mut inner = browser.inner.lock().unwrap();
                if let Some(e) = inner.panes.get_mut(&conversation) {
                    if let Some(i) = e.tabs.iter().position(|t| t.id == tab) {
                        e.tabs.remove(i);
                        if e.tabs.is_empty() {
                            drop(inner);
                            stop_chrome(&conversation);
                            let mut inner = browser.inner.lock().unwrap();
                            inner.panes.remove(&conversation);
                            if inner.shown == conversation {
                                inner.shown = String::new();
                            }
                        } else {
                            e.active = e.active.min(e.tabs.len() - 1);
                        }
                    }
                }
            }
            Cmd::Bounds { .. } => { /* no window: nothing to place */ }
            Cmd::History { conversation, delta, reply } => {
                let port = browser.inner.lock().unwrap().panes.get(&conversation).map(|e| e.debug_port).unwrap_or(0);
                let active = browser.inner.lock().unwrap().panes.get(&conversation).and_then(|e| e.tabs.get(e.active).cloned());
                let js = match delta { d if d < 0 => "history.back()", d if d > 0 => "history.forward()", _ => "location.reload()" };
                let r = match (port, active) {
                    (0, _) | (_, None) => Err("that conversation has no browser tab open".into()),
                    (_, Some(t)) => cdp_send(port, &t.id, "Runtime.evaluate", json!({"expression": js})).map(|_| ()),
                };
                let _ = reply.send(r);
            }
            Cmd::Url { conversation, reply } => {
                let port = browser.inner.lock().unwrap().panes.get(&conversation).map(|e| e.debug_port).unwrap_or(0);
                let active = browser.inner.lock().unwrap().panes.get(&conversation).and_then(|e| e.tabs.get(e.active).cloned());
                let r = match (port, active) {
                    (0, _) => Err("that conversation has no browser open".into()),
                    (_, None) => Err("that conversation has no browser tab open".into()),
                    (_, Some(t)) => {
                        let targets = list_targets(port).unwrap_or_default();
                        Ok(targets.iter().find(|v| v["id"].as_str() == Some(t.id.as_str()))
                            .and_then(|v| v["url"].as_str()).unwrap_or("").to_string())
                    }
                };
                let _ = reply.send(r);
            }
            Cmd::Close { conversation } => {
                stop_chrome(&conversation);
                let mut inner = browser.inner.lock().unwrap();
                inner.panes.remove(&conversation);
                if inner.shown == conversation {
                    inner.shown = String::new();
                }
            }
        }
    }

    /// Start the conversation's Chromium (if it is not already running). Its debug port is the pane's.
    fn start_chrome(conversation: &str, url: &str, debug_port: u16) -> Result<(), String> {
        let mut table = procs().lock().unwrap();
        if table.contains_key(conversation) {
            return Ok(());
        }
        let exe = crate::shots::find_browser().ok_or("No Chromium-family browser is installed, so the headless build can't open pages.")?;
        let dir = crate::paths::sub("browser").join(sanitize(conversation));
        let _ = std::fs::create_dir_all(&dir);
        let mut child = crate::sys::command(&exe)
            .args([
                "--headless=new",
                &format!("--remote-debugging-port={debug_port}"),
                &format!("--user-data-dir={}", dir.display()),
                "--no-first-run",
                "--mute-audio",
                "--disable-extensions",
                "--disable-sync",
                "--disable-background-networking",
                "--no-default-browser-check",
                url,
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("the browser wouldn't start ({e})."))?;
        table.insert(conversation.to_string(), child);
        Ok(())
    }

    fn stop_chrome(conversation: &str) {
        if let Some(mut child) = procs().lock().unwrap().remove(conversation) {
            crate::sys::kill_tree(&mut child);
            let _ = child.wait();
        }
    }

    /// Wait until the browser's debug port answers (it takes a moment after spawn), with the deadline the
    /// pane APIs promise their callers: 20s for open/new-tab, 10s for navigate.
    fn wait_port(port: u16, deadline: std::time::Instant) -> Result<(), String> {
        while std::time::Instant::now() < deadline {
            if let Ok(mut r) = crate::net::get(crate::net::Profile::Probe, &format!("http://127.0.0.1:{port}/json/list"), &[]) {
                if crate::net::json(&mut r).is_some() {
                    return Ok(());
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err("the browser started but never answered on its debug port -- try again.".into())
    }

    /// The page targets this conversation's browser lists right now.
    fn list_targets(port: u16) -> Result<Vec<Value>, String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if let Ok(mut r) = crate::net::get(crate::net::Profile::Probe, &format!("http://127.0.0.1:{port}/json/list"), &[]) {
                if let Some(arr) = crate::net::json(&mut r).and_then(|v| v.as_array().cloned()) {
                    return Ok(arr);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err("the browser didn't answer on its debug port".into())
    }

    /// Open a new page target; returns its CDP target id. Newer Chromium only accepts PUT on /json/new.
    fn create_target(port: u16, url: &str) -> Result<String, String> {
        let opened = |m: &str| cdp_http(port, m, &format!("/json/new?{url}"))
            .and_then(|v| v["id"].as_str().map(str::to_string));
        opened("PUT").or_else(|| opened("GET"))
            .ok_or_else(|| "the browser refused to open a new page".to_string())
    }

    fn close_target(port: u16, id: &str) -> Result<(), String> {
        cdp_http(port, "GET", &format!("/json/close/{id}")).map(|_| ()).ok_or_else(|| "closing the page failed".to_string())
    }

    /// One HTTP call against the debug port (the /json* family uses the browser's own REST API, not CDP).
    fn cdp_http(port: u16, method: &str, path: &str) -> Option<Value> {
        crate::net::request(crate::net::Profile::Probe, method, &format!("http://127.0.0.1:{port}{path}"), &[], None)
            .ok()
            .and_then(|mut r| crate::net::json(&mut r))
    }

    /// Send one CDP command to a target over its websocket (the same wire shots::pane speaks).
    fn cdp_send(port: u16, target_id: &str, method: &str, params: Value) -> Result<Value, String> {
        let targets = list_targets(port)?;
        let t = targets.iter().find(|t| t["id"].as_str() == Some(target_id))
            .ok_or_else(|| "that page is gone".to_string())?;
        let ws_url = t["webSocketDebuggerUrl"].as_str().ok_or_else(|| "that page didn't give us a debug socket".to_string())?;
        let (mut ws, _) = tungstenite::connect(ws_url).map_err(|e| e.to_string())?;
        let id = 1u64;
        ws.send(tungstenite::Message::Text(serde_json::to_string(&json!({"id": id, "method": method, "params": params})).unwrap().into()))
            .map_err(|e| e.to_string())?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let msg = ws.read().map_err(|e| e.to_string())?;
            let v: Value = match msg {
                tungstenite::Message::Text(t) => serde_json::from_str(&t).map_err(|e| e.to_string())?,
                tungstenite::Message::Binary(b) => serde_json::from_slice(&b).map_err(|e| e.to_string())?,
                tungstenite::Message::Close(_) => break,
                _ => continue,
            };
            if v["id"].as_u64() == Some(id) {
                if let Some(e) = v["error"].as_object() {
                    return Err(e.get("message").and_then(Value::as_str).unwrap_or("cdp error").to_string());
                }
                return Ok(v["result"].clone());
            }
            if std::time::Instant::now() > deadline {
                return Err("the page didn't answer".into());
            }
        }
        Err("the connection closed".into())
    }
}


// webview queue plumbing (kept as statics so the Browser struct stays plain data)
static WEBVIEW_QUEUE: OnceLock<Mutex<Option<mpsc::Receiver<Cmd>>>> = OnceLock::new();
static WEBVIEW_SENDER: OnceLock<Mutex<Option<mpsc::Sender<Cmd>>>> = OnceLock::new();
/// Wakes the event loop (installed by window::run). With no pane open the loop has no 20ms tick and sleeps until an
/// event arrives, while the HTTP request that queued a command waits for its reply.
#[cfg(feature = "ui")]
static WAKER: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

#[cfg(feature = "ui")]
pub fn set_waker(wake: impl Fn() + Send + Sync + 'static) {
    let _ = WAKER.set(Box::new(wake));
}

/// Whether the event loop should wake itself soon (a pane exists and may still need pumping): a 20ms
/// tick while any pane is open, plain Wait otherwise -- so the Browser tab costs nothing when unused.
#[cfg(feature = "ui")]
pub fn webview_control_flow() -> tao::event_loop::ControlFlow {
    // try_lock, not lock: the event loop thread must never block on this mutex -- WebView2 callbacks
    // (e.g. document_title_changed) run on this same thread and also need it. If the lock is held,
    // assume a pane exists and pump again next tick (worst case: one extra 20ms wake).
    let any = instance().inner.try_lock().map(|g| g.panes.values().any(|e| e.visible || e.debug_port > 0)).unwrap_or(true);
    if any { tao::event_loop::ControlFlow::WaitUntil(std::time::Instant::now() + std::time::Duration::from_millis(20)) } else { tao::event_loop::ControlFlow::Wait }
}

/// Make the event loop pump now. A real tao user event: a posted WM_NULL does not wake its callback.
#[cfg(feature = "ui")]
fn nudge() {
    if let Some(wake) = WAKER.get() {
        wake();
    }
}

impl Browser {
    fn send(&self, cmd: Cmd) {
        let q = self.queue.lock().unwrap();
        if let Some(tx) = q.as_ref() {
            let _ = tx.send(cmd); // registry_pump wakes the event loop once it has forwarded this
        }
    }
}
/// Build a wry::Rect from physical pixels. Physical on purpose: the frontend already measured in physical
/// pixels, and converting through a DPI factor read from another window (the app's, not the pane's) put the
/// pane off its panel whenever the two disagreed -- a monitor change, a zoomed page.
#[cfg(feature = "ui")]
fn rect(x: u32, y: u32, w: u32, h: u32) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::Position::Physical(wry::dpi::PhysicalPosition { x: x as i32, y: y as i32 }),
        size: wry::dpi::Size::Physical(wry::dpi::PhysicalSize { width: w, height: h }),
    }
}

/// window::run hands its window handle over once, before the loop starts.
#[cfg(feature = "ui")]
pub fn set_window_handle(window: &tao::window::Window) {
    // for build_tab (event loop thread only)
    WINDOW_REF.with(|h| *h.borrow_mut() = Some(window));
}

#[cfg(feature = "ui")]
thread_local! {
    static WINDOW_REF: std::cell::RefCell<Option<*const tao::window::Window>> = const { std::cell::RefCell::new(None) };
}

#[cfg(feature = "ui")]
fn window_handle() -> Option<&'static tao::window::Window> {
    // only called from the event loop thread (build_pane); set by set_window_handle
    WINDOW_REF.with(|h| unsafe { (*h.borrow()).as_ref().map(|w| &**w as *const _) }.map(|w| unsafe { &*w }))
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
    set_active_url(conversation, url);
    Ok(state_of(conversation))
}

/// Back, forward or reload (delta -1, 1, 0) in the active tab.
pub fn history(conversation: &str, delta: i32) -> Result<Value, String> {
    if !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    let (tx, rx) = mpsc::channel();
    instance().send(Cmd::History { conversation: conversation.to_string(), delta, reply: tx });
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| "the page took too long to answer.".to_string())??;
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
pub fn bounds(conversation: &str, x: u32, y: u32, w: u32, h: u32, visible: bool, seq: u64) -> Result<Value, String> {
    // a hide needs no conversation (nothing is shown for "none"); a show does
    if visible && !valid_conversation(conversation) {
        return Err("that is not a conversation id.".into());
    }
    instance().send(Cmd::Bounds { conversation: conversation.to_string(), x, y, w, h, visible, seq });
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
        set_active_url(conversation, u);
    }
    Ok(state_of(conversation))
}

/// Record the active tab's url. The registry lock is released on return: state_of() takes it again, and holding
/// it across that call would hang this thread for good, then the event loop (the whole window) behind it.
fn set_active_url(conversation: &str, url: String) {
    let mut inner = instance().inner.lock().unwrap();
    if let Some(e) = inner.panes.get_mut(conversation) {
        if let Some(t) = e.tabs.get_mut(e.active) {
            t.url = url;
        }
    }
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

#[cfg(all(test, feature = "ui"))]
mod tests {
    use super::*;
    use std::time::Duration;

    /// navigate() must return and leave the registry unlocked: the event loop takes the same lock on every pass,
    /// so a request that keeps it freezes the window.
    #[test]
    fn navigate_releases_the_registry() {
        const URL: &str = "http://localhost:8767/";
        init_registry().unwrap();
        // stands in for the event loop: answers the commands navigate() waits on
        let (wtx, wrx) = mpsc::channel::<Cmd>();
        *WEBVIEW_SENDER.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(wtx);
        std::thread::spawn(move || {
            while let Ok(cmd) = wrx.recv() {
                match cmd {
                    Cmd::Navigate { reply, .. } => { let _ = reply.send(Ok(())); }
                    Cmd::Url { reply, .. } => { let _ = reply.send(Ok(URL.into())); }
                    _ => {}
                }
            }
        });
        instance().inner.lock().unwrap().panes.insert("navtest".into(), PaneState {
            conversation: "navtest".into(),
            tabs: vec![TabState { id: "t1".into(), url: "about:blank".into(), title: String::new() }],
            ..Default::default()
        });
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || { let _ = tx.send(navigate("navtest", URL)); });
        let st = rx.recv_timeout(Duration::from_secs(5)).expect("navigate() never returned: it deadlocked").unwrap();
        assert_eq!(st["url"], URL);
        assert!(instance().inner.try_lock().is_ok());
    }
}
