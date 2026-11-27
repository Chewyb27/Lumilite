//! Running the brain on this PC: find a local model server, say what is missing, and help get a model.
//!
//!     Ollama            http://127.0.0.1:11434/v1   easiest: one installer, models downloaded by name
//!     LM Studio         http://127.0.0.1:1234/v1    a desktop app with its own model browser
//!     llama.cpp server  http://127.0.0.1:8080/v1    one exe and a .gguf file, for people who want the controls
//!
//! scan() only ever talks to those three fixed addresses on this machine. For Ollama the app can also start the
//! server and download a model by name, with progress, so a first local reply needs no terminal. No keys are sent.

use crate::net::{self, Profile};
use crate::{settings, sys};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const OLLAMA: &str = "http://127.0.0.1:11434";
/// An agent turn carries the persona, the tool list and the files being read: far more than Ollama's small default
/// window. The app asks for this many tokens when it starts Ollama itself.
const OLLAMA_CONTEXT: u32 = 16384;

struct Server {
    kind: &'static str,
    name: &'static str,
    base_url: &'static str,
    get: &'static str,
}
const SERVERS: &[Server] = &[
    Server { kind: "ollama", name: "Ollama", base_url: "http://127.0.0.1:11434/v1", get: "https://ollama.com/download" },
    Server { kind: "lmstudio", name: "LM Studio", base_url: "http://127.0.0.1:1234/v1", get: "https://lmstudio.ai/download" },
    Server { kind: "llamacpp", name: "llama.cpp server", base_url: "http://127.0.0.1:8080/v1", get: "https://github.com/ggml-org/llama.cpp/releases" },
];

/// Starting points that can call tools, smallest first: (least graphics memory in GB, Ollama name, download in GB).
const SUGGESTIONS: &[(f64, &str, f64)] = &[(0.0, "qwen3:4b", 2.6), (7.0, "qwen3:8b", 5.2), (11.0, "qwen3:14b", 9.3), (22.0, "qwen3:30b", 19.0)];

pub fn hardware() -> Value {
    let cards = sys::gpus();
    let best = cards.iter().max_by_key(|c| c.total_mb);
    json!({
        "gpu": best.map(|b| b.name.clone()).unwrap_or_default(),
        "vram_gb": best.map(|b| (b.total_mb as f64 / 1024.0 * 10.0).round() / 10.0).unwrap_or(0.0),
        "ram_gb": (sys::ram_gb() * 10.0).round() / 10.0,
    })
}

pub fn suggest(hw: &Value) -> Value {
    let vram = hw["vram_gb"].as_f64().unwrap_or(0.0);
    let gpu = hw["gpu"].as_str().filter(|g| !g.is_empty()).unwrap_or("graphics card");
    let (mut name, mut size) = (SUGGESTIONS[0].1, SUGGESTIONS[0].2);
    for (need, model, gb) in SUGGESTIONS {
        if vram >= *need {
            name = model;
            size = *gb;
        }
    }
    let why = if vram >= 7.0 {
        format!("fits your {gpu} ({vram} GB)")
    } else if vram > 0.0 {
        format!("small enough for your {gpu} ({vram} GB)")
    } else {
        "small enough to run on the processor (slowly) -- no NVIDIA graphics card was found".into()
    };
    json!({"model": name, "download_gb": size, "why": why})
}

pub fn ollama_exe() -> Option<PathBuf> {
    sys::which("ollama").or_else(|| {
        let p = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Ollama").join("ollama.exe");
        p.is_file().then_some(p)
    })
}

fn models_at(srv: &Server) -> Option<Vec<String>> {
    let url = if srv.kind == "ollama" { format!("{OLLAMA}/api/tags") } else { format!("{}/models", srv.base_url) };
    let mut r = net::get(Profile::Probe, &url, &[]).ok()?;
    if net::status(&r) != 200 {
        return None;
    }
    let v = net::json(&mut r)?;
    let (list, key) = if srv.kind == "ollama" { (&v["models"], "name") } else { (&v["data"], "id") };
    let mut out: Vec<String> = list.as_array()?.iter().filter_map(|m| m[key].as_str().map(String::from)).filter(|s| !s.is_empty()).collect();
    out.sort();
    Some(out)
}

pub fn scan() -> Value {
    let hw = hardware();
    let servers: Vec<Value> = SERVERS
        .iter()
        .map(|srv| {
            let models = models_at(srv);
            let mut row = json!({"kind": srv.kind, "name": srv.name, "base_url": srv.base_url, "get": srv.get,
                                 "running": models.is_some(), "models": models.unwrap_or_default()});
            if srv.kind == "ollama" {
                row["installed"] = json!(ollama_exe().is_some() || row["running"].as_bool().unwrap_or(false));
            }
            row
        })
        .collect();
    json!({"hardware": hw, "suggestion": suggest(&hw), "servers": servers, "pull": pull_status()})
}

/// Start Ollama's server if it is installed and not answering. It keeps running after the app closes.
pub fn start_ollama() -> Value {
    if models_at(&SERVERS[0]).is_some() {
        return json!({"ok": true, "started": false});
    }
    let Some(exe) = ollama_exe() else {
        return json!({"ok": false, "error": "Ollama isn't installed on this PC yet. Get it from ollama.com/download, run the installer, then press Check again."});
    };
    let mut c = std::process::Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // no DETACHED_PROCESS: without any console at all Ollama accepts connections but never answers them
        c.creation_flags(sys::CREATE_NO_WINDOW | sys::CREATE_NEW_PROCESS_GROUP);
    }
    if std::env::var_os("OLLAMA_CONTEXT_LENGTH").is_none() {
        c.env("OLLAMA_CONTEXT_LENGTH", OLLAMA_CONTEXT.to_string());
    }
    c.arg("serve").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if let Err(e) = c.spawn() {
        return json!({"ok": false, "error": format!("Ollama wouldn't start ({e}). Open the Ollama app from the Start menu instead, then press Check again.")});
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if models_at(&SERVERS[0]).is_some() {
            return json!({"ok": true, "started": true});
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    json!({"ok": false, "error": "Ollama was started but isn't answering yet. Give it a few seconds and press Check again."})
}

static PULL: LazyLock<Mutex<Value>> =
    LazyLock::new(|| Mutex::new(json!({"state": "idle", "model": "", "status": "", "done": 0, "total": 0, "error": ""})));
static PULL_CANCEL: AtomicBool = AtomicBool::new(false);

pub fn pull_status() -> Value {
    PULL.lock().unwrap().clone()
}

fn set(patch: Value) {
    let mut p = PULL.lock().unwrap();
    *p = settings::merge(&p, &patch);
}

fn valid_model_name(m: &str) -> bool {
    let mut chars = m.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && m.len() <= 120
        && m.chars().all(|c| c.is_ascii_alphanumeric() || "_.-/:".contains(c))
}

/// Download a model into Ollama in the background. One at a time; poll pull_status() for progress.
pub fn pull(model: &str) -> Result<Value, String> {
    let model = model.trim().to_string();
    if !valid_model_name(&model) {
        return Err("that doesn't look like a model name (for example qwen3:8b)".into());
    }
    {
        let mut p = PULL.lock().unwrap();
        if p["state"] == "running" {
            return Err(format!("Still downloading {}.", p["model"].as_str().unwrap_or("")));
        }
        *p = json!({"state": "running", "model": model, "status": "starting", "done": 0, "total": 0, "error": ""});
    }
    PULL_CANCEL.store(false, Ordering::Relaxed);
    std::thread::spawn(move || pull_work(&model));
    Ok(pull_status())
}

pub fn cancel_pull() -> Value {
    PULL_CANCEL.store(true, Ordering::Relaxed);
    pull_status()
}

fn pull_work(model: &str) {
    let mut layers: std::collections::HashMap<String, (u64, u64)> = Default::default();
    let r = net::post_json(Profile::Download, &format!("{OLLAMA}/api/pull"), &[], &json!({"model": model, "stream": true}));
    let mut r = match r {
        Ok(r) => r,
        Err(e) => {
            set(json!({"state": "failed", "error": format!("Lost the connection to Ollama ({}). Press Download again: it carries on from where it stopped.", e.kind())}));
            return;
        }
    };
    if net::status(&r) >= 400 {
        let t = net::text(&mut r);
        set(json!({"state": "failed", "error": pull_error(&t, model)}));
        return;
    }
    for line in net::lines(r) {
        if PULL_CANCEL.load(Ordering::Relaxed) {
            set(json!({"state": "idle", "status": "stopped"})); // Ollama keeps what it has and resumes next time
            return;
        }
        let Ok(line) = line else {
            set(json!({"state": "failed", "error": "Lost the connection to Ollama. Press Download again: it carries on from where it stopped."}));
            return;
        };
        let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(e) = ev["error"].as_str() {
            set(json!({"state": "failed", "error": pull_error(e, model)}));
            return;
        }
        if let (Some(d), Some(t)) = (ev["digest"].as_str(), ev["total"].as_u64()) {
            layers.insert(d.to_string(), (ev["completed"].as_u64().unwrap_or(0), t));
        }
        let status: String = ev["status"].as_str().unwrap_or("").chars().take(80).collect();
        set(json!({"status": status, "done": layers.values().map(|x| x.0).sum::<u64>(), "total": layers.values().map(|x| x.1).sum::<u64>()}));
        if ev["status"] == "success" {
            set(json!({"state": "done", "status": "ready"}));
            return;
        }
    }
    set(json!({"state": "failed", "error": "The download stopped before it finished. Press Download again: it carries on from where it stopped."}));
}

fn pull_error(text: &str, model: &str) -> String {
    let low = text.to_lowercase();
    if low.contains("not found") || low.contains("manifest") {
        return format!("Ollama's library has no model called {model}. Check the spelling at ollama.com/search (the name and the part after the colon both matter).");
    }
    if low.contains("no space") {
        return "The disk is full. Free some space and press Download again.".into();
    }
    format!("Ollama couldn't download it: {}", text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect::<String>())
}

// ---------------------------------------------------------------- plain-words errors for local servers
pub fn is_local(kind: &str) -> bool {
    settings::LOCAL_PROVIDERS.contains(&kind)
}

pub fn server_name(kind: &str) -> String {
    if kind == "local" {
        return "model on this PC".into();
    }
    SERVERS.iter().find(|s| s.kind == kind).map(|s| s.name.to_string()).unwrap_or_else(|| kind.to_string())
}

pub fn unreachable(kind: &str, base_url: &str) -> String {
    match kind {
        "ollama" => format!("Ollama isn't answering at {base_url}. Start it (Settings -> Brain -> Start Ollama, or open the Ollama app), then try again."),
        "local" => crate::local_server::not_running(),
        "lmstudio" => format!("LM Studio's server isn't answering at {base_url}. In LM Studio open the Developer tab, load a model and switch the server on."),
        _ => format!("The {} isn't answering at {base_url}. Start llama-server (see docs/local_models.md) or check the address in Settings -> Brain.", server_name(kind)),
    }
}

/// A local server's error in plain words, or None to fall back to the general message.
pub fn explain(kind: &str, status: u16, body: &str, model: &str) -> Option<String> {
    let low = body.to_lowercase();
    if low.contains("does not support tools") {
        return Some(format!("{model} can't use tools, so it can't work in your files. Pick a model that can (Settings -> Brain shows a suggestion for this PC)."));
    }
    if low.contains("jinja") {
        return Some("llama-server was started without --jinja, which tool calling needs. Start it again with --jinja (see docs/local_models.md).".into());
    }
    if kind == "ollama" && status == 404 {
        let m = if model.is_empty() { "(none set)" } else { model };
        let n = if model.is_empty() { "<name>" } else { model };
        return Some(format!("Ollama doesn't have a model called {m} yet. Download it in Settings -> Brain, or run: ollama pull {n}"));
    }
    if kind == "lmstudio" && (status == 404 || low.contains("no models loaded") || low.contains("model_not_found")) {
        return Some("LM Studio has no model loaded. Load one in LM Studio, then press Check again in Settings -> Brain.".into());
    }
    if low.contains("context")
        && (low.contains("exceed") || low.contains("too long") || low.contains("too large") || low.contains("available context size"))
    {
        return Some("The conversation no longer fits in the model's context window. Give the model a larger one (16,000 tokens or more -- see docs/local_models.md), or clear the conversation in Settings -> About.".into());
    }
    None
}
