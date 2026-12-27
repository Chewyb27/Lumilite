#![recursion_limit = "256"]
//! Lumilite: a small, distributable coding companion with a personality of its own.
//!
//! One native process: the local API (a few threads, no runtime) and a WebView2 window showing the UI.
//!
//!     Lumilite.exe            the app
//!     Lumilite.exe --serve    API + UI only, URL printed (development in a normal browser)
//!     Lumilite.exe --debug    allow the window's developer tools

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod agent;
mod animations;
mod approvals;
mod browser;
mod characters;
mod checkpoints;
mod conversations;
mod discord;
mod embeddings;
mod estimate;
mod events;
mod git_ui;
mod gitdrv;
mod guard;
mod hermes;
mod keystore;
mod llm;
mod local_models;
mod local_plan;
mod local_server;
mod lsp;
#[cfg_attr(not(feature = "lumi"), path = "off/lumi_link.rs")]
mod lumi_link;
mod mcp;
mod mind_store;
mod mind_layout;
mod mindviz;
mod model_fetch;
#[cfg_attr(not(feature = "lumi"), path = "off/model_share.rs")]
mod model_share;
mod net;
mod paths;
mod persona;
mod reflect;
#[cfg(feature = "lumi")]
mod pi;
mod server;
mod settings;
mod shots;
mod storage;
mod strata;
#[cfg(feature = "lumi")]
mod strata_lumi;
mod sys;
mod sysmon;
mod think;
mod tools;
mod tts;
mod turns;
mod update;
mod uploads;
mod vision;
mod voice;
mod zonos;
mod voice_history;
mod websearch;
mod zip;
mod tool_trait;
mod jobs;
mod unity;

use std::sync::atomic::Ordering;

fn attach_console() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let serve = args.iter().any(|a| a == "--serve");
    let debug = args.iter().any(|a| a == "--debug");
    std::panic::set_hook(Box::new(|info| sys::log(&format!("panic: {info}"))));
    // characters first: everything after this reads the active character's folder
    characters::ensure();
    if args.iter().any(|a| a == "--bench-llm") {
        // how long the configured model takes to its first word, with each way of asking (for slow-reply reports)
        attach_console();
        llm::bench(&settings::load());
        return;
    }

    let port = match server::start() {
        Ok(p) => p,
        Err(e) => {
            sys::message_box(&format!("Lumilite couldn't start its local server ({e})."));
            return;
        }
    };
    let _ = port;
    #[cfg(feature = "lumi")]
    model_share::apply();   // this PC's model for the Pi, if sharing is on
    let url = format!("http://{}/#t={}", server::host(), *server::TOKEN);
    let st = settings::load();
    if settings::b(&st, &["discord", "autostart"], false) {
        let _ = discord::start();
    }
    // the model on this PC first (if one is set up and there's room for it), then the speech engine, both in the
    // background, so the first reply isn't kept waiting and speech never takes the card the model needs
    local_server::autostart();
    #[cfg(feature = "lumi")]
    lumi_link::socket::start(); // her link (dormant without LUMINITE_LUMI_LINK=1)

    // the headless build (the Pi) never opens a window: the server is the whole app
    #[cfg(not(feature = "ui"))]
    {
        attach_console();
        if let Err(e) = crate::browser::init_registry() {
            sys::message_box(&format!("Lumilite couldn't wire its browser registry ({e})."));
            return;
        }
        let line = format!("Lumilite (headless) is at {url}  (this link carries the window's token -- keep it to yourself)");
        println!("{line}");
        sys::log(&line);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }

    #[cfg(feature = "ui")]
    {
        if serve {
            attach_console();
            let line = format!("Lumilite is at {url}  (this link carries the window's token -- keep it to yourself)");
            println!("{line}");
            sys::log(&line);
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }

        server::WINDOWED.store(true, Ordering::Relaxed);
        if let Err(e) = window::run(&url, debug) {
            sys::log(&format!("the window could not open: {e}"));
            sys::message_box(&format!(
                "Lumilite could not open its window.\n\nThis usually means Microsoft Edge WebView2 is missing. Install it from\nhttps://go.microsoft.com/fwlink/p/?LinkId=2124703\nand start Lumilite again.\n\n({})",
                e.chars().take(200).collect::<String>()
            ));
        }
    }
    close_down();
}

/// Ends everything this app started. Called while the window is closing: the window's event loop never returns
/// (it ends the process itself), so nothing after `window::run` happens when it did open.
fn close_down() {
    discord::stop();
    voice::shutdown();
    local_server::shutdown();
    lsp::shutdown();
}

#[cfg(feature = "ui")]
mod window {
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::WindowBuilder;
    use wry::{NewWindowResponse, WebContext, WebViewBuilder};

    use crate::browser;

    pub fn run(url: &str, debug: bool) -> Result<(), String> {
        // user events: Some(title) when the page's title (the companion's name) changes, None to wake the loop for a
        // queued Browser tab command
        let event_loop = EventLoopBuilder::<Option<String>>::with_user_event().build();
        let proxy = event_loop.create_proxy();
        #[allow(unused_mut)]
        let mut wb = WindowBuilder::new()
            .with_title("Lumilite")
            .with_inner_size(LogicalSize::new(1440.0, 900.0))
            .with_min_inner_size(LogicalSize::new(900.0, 600.0));
        #[cfg(windows)]
        {
            use tao::platform::windows::IconExtWindows;
            if let Ok(icon) = tao::window::Icon::from_resource(1, None) {
                wb = wb.with_window_icon(Some(icon));
            }
        }
        // open in the middle of the main screen: left to itself, Windows can put the window on a screen that is off
        // or switched to another input, where Lumilite looks like it never opened
        if let Some(m) = event_loop.primary_monitor() {
            let (at, screen, scale) = (m.position(), m.size(), m.scale_factor());
            let x = at.x + ((screen.width as f64 - 1440.0 * scale) / 2.0).max(0.0) as i32;
            let y = at.y + ((screen.height as f64 - 900.0 * scale) / 2.0).max(0.0) as i32;
            wb = wb.with_position(tao::dpi::PhysicalPosition::new(x, y));
        }
        let window = wb.build(&event_loop).map_err(|e| e.to_string())?;
        // the window's own browser data (caches, storage) lives with the app's local data, never next to the exe
        let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let mut ctx = WebContext::new(Some(local.join("LumiNite").join("webview")));
        let origin = url.split("/#").next().unwrap_or("").to_string();
        // the Browser tab's pane: one native child webview per conversation (src/browser.rs). Built hidden, on
        // demand; the frontend reports its rect on every layout change.
        let waker = std::sync::Mutex::new(event_loop.create_proxy());
        browser::set_waker(move || {
            let _ = waker.lock().unwrap().send_event(None);
        });
        browser::init()?;
        // the pane's webview is built on this thread (build_as_child needs the window handle; WebView is !Send),
        // so window::run hands it over here rather than cloning it
        browser::set_window_handle(&window);
        let webview = WebViewBuilder::new_with_web_context(&mut ctx)
            .with_url(url)
            .with_background_color((8, 11, 16, 255))
            .with_devtools(debug)
            .with_clipboard(true)
            // the window holds the API token: it never navigates away from the app, and links open in the browser
            .with_navigation_handler(move |to: String| {
                if to.starts_with(&origin) || to.starts_with("about:") || to.starts_with("blob:") || to.starts_with("data:") {
                    true
                } else {
                    crate::sys::open_url(&to);
                    false
                }
            })
            .with_document_title_changed_handler(move |title: String| {
                let _ = proxy.send_event(Some(title));
            })
            .with_new_window_req_handler(|to: String, _features| {
                crate::sys::open_url(&to);
                NewWindowResponse::Deny
            })
            .build(&window)
            .map_err(|e| e.to_string())?;
        let mut webview = Some(webview);
        // the Browser tab's webview commands are applied on this thread (WebView is !Send). The loop pumps
        // on a 20ms timer while a pane is open, and a queued command wakes it at once (browser::set_waker).
        event_loop.run(move |event, _, control_flow| {
            *control_flow = ControlFlow::Wait;
            browser::pump_webview();
            *control_flow = browser::webview_control_flow();
            match event {
                Event::UserEvent(Some(title)) => window.set_title(&title),
                Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                    // out of sight first: stopping the model can take some seconds
                    window.set_visible(false);
                    browser::shutdown();
                    webview.take();
                    crate::close_down();
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            }
        });
    }
}
