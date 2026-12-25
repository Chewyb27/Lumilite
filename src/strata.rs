//! Strata (github.com/Niko1221/Strata, MIT): a second engine for Qwen4 35B-A3B, on the same model files.
//!
//! Strata keeps the experts that are read most on the graphics card and runs the rest on the processor with its own
//! kernels. On an RTX 3060 Ti + Ryzen 9 5950X it wrote 82 tokens/s where llama-server wrote 26, and 77 tokens/s with
//! 112K tokens in the context (2026-12-10).
//!
//! What gets installed: Strata's Control (its `strata` command, with a Python of its own) and one engine package,
//! both from the project's GitHub release, pinned here by size and SHA-256, into components\strata. Nothing else of
//! Strata's is used: no installer, no updater (STRATA_UPDATE_CHECK=0), no downloads of its own (STRATA_NO_ACQUIRE=1).
//! On the first start Strata writes a prepared copy of the model (about 16.4 GB) next to the model files.
//!
//! Starting is `strata launch ... --no-tui`, which prepares the model, starts Strata's server in the background and
//! returns once it serves. Stopping is `strata launch --stop`. The server outlives a `strata` command by design, so
//! the port is saved (run.json) and a running Strata is picked up again when Lumilite starts.
//!
//! CPU workers: Strata's default is one per physical core. On the PC it was tried on, that load hung the whole
//! machine (black screens, three times) as soon as it started writing; eight workers ran for hours at the same speed.
//! So Lumilite starts it with half the physical cores, eight at most, and Settings -> This PC can change that.

use crate::model_fetch::{self, FileInfo};
use crate::net::{self, Profile};
use crate::{local_plan, paths, settings, sys, zip};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const RELEASE: &str = "v0.2.29";

struct Asset {
    name: &'static str,
    bytes: u64,
    sha256: &'static str,
}

const CONTROL: Asset = Asset { name: "strata-control-0.1.77-windows-x86_64.zip", bytes: 63_651_130,
                               sha256: "3326137c8e8a575a9fba5e82ba214d36337b2c662e208d807297f619120aab12" };
/// CUDA 13 needs an NVIDIA driver of 580.65 or newer (the package's own minimum); older ones get the CUDA 12 build.
const ENGINE_CUDA13: Asset = Asset { name: "strata-q4-lite-0.1.77-windows-x86_64-cuda-cuda13.tar.gz", bytes: 694_765_674,
                                     sha256: "01fadbf3d2e33d00c9a1be936c80a99563525a59e82b1d6fd6141341fc52b808" };
const ENGINE_CUDA12: Asset = Asset { name: "strata-q4-lite-0.1.77-windows-x86_64-cuda-cuda12.tar.gz", bytes: 1_165_028_368,
                                     sha256: "7960a610a567d6cc3c3c14e5ca88edac75b2de9f51f4d9be1f95165d7638db8a" };
/// The folder Control looks in for the q4-lite engine package (strata_control/shape_engine.py).
const ENGINE_DIR: &str = "shapes/q4_lite/engine";

/// Whether Strata can run a catalog model (it reads Qwen4 35B-A3B whatever its quantisation file is).
const FAMILY: &str = "qwen4-35b-a3b";

pub fn supports(model_id: &str) -> bool {
    local_plan::model(model_id).is_some_and(|m| m.id.starts_with("qwen4-"))
}

/// The conversation memory formats `strata launch --kv` accepts (Strata's own choices; k8v8 is CUDA-only and is
/// left out — a bad choice just makes Strata say so at launch, which the log in Settings shows).
pub const KV_MODES: &[&str] = &["int8", "q4_0", "k8v4", "fp16"];

/// Whether the saved settings say Strata runs this model.
pub fn wanted(st: &Value, model_id: &str) -> bool {
    supports(model_id) && settings::s(st, &["local", "chat", "engine"]) == "strata"
}

pub fn root() -> PathBuf {
    paths::components_dir().join("strata")
}
fn control_dir() -> PathBuf {
    root().join("control")
}
fn components() -> PathBuf {
    root().join("components")
}
fn python() -> PathBuf {
    control_dir().join("python").join("python.exe")
}

fn engine_asset(build: &str) -> &'static Asset {
    if build == "cuda12" { &ENGINE_CUDA12 } else { &ENGINE_CUDA13 }
}
fn engine_folder(build: &str) -> PathBuf {
    let variant = if build == "cuda12" { "cuda12" } else { "cuda13" };
    components().join(ENGINE_DIR).join(format!("0.1.77-windows-x86_64-cuda-{variant}"))
}
fn stamp() -> PathBuf {
    root().join(".build")
}
/// The engine build this PC needs ("" when it has no NVIDIA card new enough: Strata isn't offered then).
fn build() -> String {
    let (_, b) = crate::local_server::hardware();
    if b == "cuda13" || b == "cuda12" { b } else { String::new() }
}

pub fn installed() -> bool {
    let b = build();
    !b.is_empty()
        && python().is_file()
        && control_dir().join("strata.py").is_file()
        && engine_folder(&b).join("strata.exe").is_file()
        && std::fs::read_to_string(stamp()).map(|s| s.trim() == format!("{b} {RELEASE}")).unwrap_or(false)
}

// ---------------------------------------------------------------- settings

/// Strata's own settings (local.strata), with this PC's defaults filled in.
#[derive(Clone, Debug, PartialEq)]
pub struct Opts {
    /// CPU workers for the experts that aren't on the card.
    pub workers: u32,
    /// Graphics memory Strata leaves free for Windows, the display and other programs.
    pub vram_reserve_mib: u32,
    /// Draft with Strata's separate MTP sidecar (3 tokens ahead, about 1 GB of graphics memory) instead of the MTP head
    /// inside the model file (2 ahead, next to no graphics memory). Off by default: on an 8 GB card the sidecar pushed
    /// 1.1 GB of experts off the card and replies fell from 81 to 60 tokens/s.
    pub mtp_sidecar: bool,
    /// The conversation memory format (`strata launch --kv`): "" means Strata's own default.
    pub kv_mode: String,
    /// Allocate the conversation memory as it grows (`--kv-grow`, a flag with no value).
    pub kv_grow: bool,
    /// Extra launch arguments typed in Settings -> This PC, appended to the command (for flags Lumilite has no control for).
    pub extra_args: String,
}

/// Physical cores, taken as half the logical processors on a PC with two threads a core.
pub fn physical_cores(threads: usize) -> u32 {
    (if threads >= 8 { threads / 2 } else { threads }).max(1) as u32
}

pub fn default_workers(threads: usize) -> u32 {
    (physical_cores(threads) / 2).clamp(2, 8)
}

impl Opts {
    pub fn from_settings(st: &Value) -> Opts {
        let s = &st["local"]["strata"];
        let threads = sys::cpu_threads();
        let max = physical_cores(threads).saturating_sub(1).max(1);
        Opts {
            workers: s["workers"].as_u64().map(|w| w as u32).unwrap_or_else(|| default_workers(threads)).clamp(1, max),
            vram_reserve_mib: s["vram_reserve_mib"].as_u64().map(|v| v as u32).unwrap_or(1024).clamp(512, 4096),
            mtp_sidecar: s["mtp_sidecar"].as_bool().unwrap_or(false),
            kv_mode: s["kv_mode"].as_str().unwrap_or("").trim().to_string(),
            kv_grow: s["kv_grow"].as_bool().unwrap_or(false),
            extra_args: s["extra_args"].as_str().unwrap_or("").trim().to_string(),
        }
    }
}

/// Which logical processors the workers go on: every other one from 2 (one a physical core; 0 is the host thread's,
/// 1 its twin) when the PC has two threads a core, else 1..n.
pub fn pool_cores(workers: u32, threads: usize) -> String {
    let w = workers.max(1) as usize;
    if threads >= 8 && threads >= 2 * w + 2 {
        format!("2-{}:2", 2 * w)
    } else {
        format!("1-{}", w.min(threads.saturating_sub(1).max(1)))
    }
}

/// Strata's way of writing a context size.
fn ctx_label(ctx: u32) -> String {
    format!("{}k", (ctx / 1024).max(4))
}

/// The size folder name under models\, e.g. "UD-Q4_K_XL". Strata names the size case-insensitively from this.
fn quant_folder(m: &local_plan::Model) -> String {
    let dir = std::path::Path::new(m.file).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    if dir.is_empty() { "main".into() } else { dir }
}
/// The name the quant is passed to Strata as. Q5_K_M is not one of Strata's sizes, but its PLE shard is byte-
/// identical to UD-Q5_K_XL's (same table, same bytes on disk), so it runs under that name.
fn strata_size(m: &local_plan::Model) -> String {
    match m.id {
        "qwen4-35b-a3b-q5km" | "qwen4-35b-a3b-uncensored-q5kxl" => "UD-Q5_K_XL".into(),
        _ => quant_folder(m).to_uppercase(),
    }
}

/// The name a model that isn't one of Strata's own builds is listed under. With it Strata gives the files a run config
/// and an expert table of their own, so they never mix with the official build of the same size.
fn custom_label(m: &local_plan::Model) -> Option<&'static str> {
    (m.id == "qwen4-35b-a3b-uncensored-q5kxl").then_some("Qwen4 35B-A3B Uncensored Q5_K_XL")
}

/// What Strata wrote for a model on its first start, under `data` (the llama folder): the prepared copy, which every
/// model run as the same size shares, and the expert table of its own.
pub fn prepared_dirs(m: &local_plan::Model, data: &Path) -> Option<(PathBuf, PathBuf)> {
    if !supports(m.id) {
        return None;
    }
    let size = strata_size(m);
    // Strata's own naming (strata_control/custom_models.py): a label becomes lower-case words joined by dashes, 40 at most
    let pack = match custom_label(m) {
        Some(l) => {
            let words: Vec<String> = l.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
            format!("{FAMILY}-custom-{}", words.join("-").chars().take(40).collect::<String>().trim_matches('-'))
        }
        None => format!("{FAMILY}-{}", size.to_lowercase()),
    };
    Some((data.join("models").join(FAMILY).join("prepared").join(size), data.join("packs").join(pack)))
}

/// Whether two models run as the same Strata size, so they share its prepared copy.
pub fn shares_prepared(a: &local_plan::Model, b: &local_plan::Model) -> bool {
    supports(a.id) && supports(b.id) && strata_size(a) == strata_size(b)
}

/// The names a model's files also have for Strata (alias_files), for deleting them with the files.
pub fn alias_name(m: &local_plan::Model, name: &str) -> Option<String> {
    let (folder, size) = (quant_folder(m), strata_size(m));
    (supports(m.id) && !folder.eq_ignore_ascii_case(&size) && name.contains(&format!("-{folder}-")))
        .then(|| name.replace(&format!("-{folder}-"), &format!("-{size}-")))
}

/// The model Strata is running or starting.
pub fn running_model() -> Option<&'static str> {
    let st = ST.lock().unwrap();
    matches!(st.phase, "starting" | "ready").then_some(st.model)
}

/// A quant that runs under another size's name (Q5_K_M as UD-Q5_K_XL) needs its shards under that name too: Strata
/// looks for `<model>-<size>-0000n-of-0000m.gguf`. Hard links in the same folder, so no space is used and the real
/// files stay where the downloader and its checks expect them.
fn alias_files(dir: &Path, folder: &str, size: &str) -> Result<(), String> {
    if folder.eq_ignore_ascii_case(size) {
        return Ok(());
    }
    let (from, to) = (format!("-{folder}-"), format!("-{size}-"));
    for e in std::fs::read_dir(dir).map_err(|e| format!("couldn't read {}: {e}", dir.display()))?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".gguf") || !name.contains(&from) {
            continue;
        }
        let alias = dir.join(name.replace(&from, &to));
        if alias.exists() {
            continue;
        }
        std::fs::hard_link(e.path(), &alias).map_err(|err| format!("couldn't link {name} as {} for Strata: {err}", alias.display()))?;
    }
    Ok(())
}

/// The arguments of `strata launch` for a setup.
/// `vision`: where the picture reader (strata-vision with the projector next to the model files) runs: "cpu", "gpu",
/// or None for no pictures. It is always named: for Qwen4 a bare `--vision on` leaves the device to the engine, which
/// put it on the card and took 0.9 GB from the experts on an 8 GB card (56 instead of 74 tokens/s).
pub fn launch_args(model_dir: &Path, model_id: &str, ctx: u32, port: u16, vision: Option<&str>, o: &Opts, threads: usize) -> Vec<String> {
    let m = local_plan::model(model_id).expect("catalog model");
    let size = strata_size(m);
    let mut a: Vec<String> = vec![];
    let mut push = |xs: &[&str]| a.extend(xs.iter().map(|s| s.to_string()));
    push(&["launch", "--model-path", &model_dir.to_string_lossy(), "--model", &size, "--family", FAMILY]);
    if let Some(label) = custom_label(m) {
        push(&["--custom-label", label]);
        // Strata names a launch after its size and context, so this one and the plain model of the same size would share
        // a name, and it refuses to start the second ("The saved launch ... belongs to ..."). Its message says "--name",
        // which `strata launch` doesn't take; --save-preset is what sets the name
        push(&["--save-preset", &format!("{}-{}", m.id, ctx_label(ctx))]);
    }
    push(&["--context", &ctx_label(ctx), "--vision", vision.unwrap_or("off"), "--tune", "skip", "--access", "local", "--port", &port.to_string()]);
    push(&["--pool-cores", &pool_cores(o.workers, threads), "--set", &format!("vram-reserve-mib={}", o.vram_reserve_mib)]);
    // For Qwen4 "--mtp" is only the sidecar: off still drafts, with the head inside the model file (--spec 2). Strata's
    // own default is the sidecar once it has made one, so it is always said.
    push(&["--mtp", if o.mtp_sidecar { "on" } else { "off" }]);
    if !o.kv_mode.is_empty() {
        push(&["--kv", &o.kv_mode]);
    }
    if o.kv_grow {
        push(&["--kv-grow"]);
    }
    push(&["--restart", "--yes", "--no-tui"]);
    // Whatever else was typed in Settings -> This PC, after Lumilite's own flags so it can be checked against them
    if !o.extra_args.is_empty() {
        a.extend(shell_words(&o.extra_args));
    }
    a
}

/// Splits a typed argument line the way `strata launch` would have been typed in a shell: runs of whitespace
/// separate arguments, and `"` or `'` group one (with `\` in front of one of them to keep it literal).
pub fn shell_words(s: &str) -> Vec<String> {
    let mut words: Vec<String> = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == '\\' && i + 1 < chars.len() && chars[i + 1] == q {
                cur.push(q); // the quote's own escape, literal inside its quotes
                i += 2;
                continue;
            }
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
            i += 1;
            continue;
        }
        quote = None;
        if ch == '\\' {
            if i + 1 < chars.len() {
                cur.push(chars[i + 1]);
                i += 2;
                continue;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            has = true;
            i += 1;
            continue;
        } else if ch.is_whitespace() {
            if has || !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
                has = false;
            }
            i += 1;
            continue;
        }
        cur.push(ch);
        has = true;
        i += 1;
    }
    if quote.is_some() {
        // an unclosed quote: the text gathered up to it, the stray quote dropped
        return if cur.is_empty() && !has { words } else { words.push(cur); words };
    }
    if !cur.is_empty() || has {
        words.push(cur);
    }
    words
}

/// A `strata` command, with Control's own Python and none of the user's, and nothing fetched or checked online.
fn command(args: &[String]) -> std::process::Command {
    let mut c = sys::command(python());
    c.arg(control_dir().join("strata.py")).args(args).current_dir(control_dir());
    c.env("STRATA_COMPONENTS_DIR", components())
        .env("STRATA_NO_ACQUIRE", "1")
        .env("STRATA_UPDATE_CHECK", "0")
        .env("PYTHONUTF8", "1")
        .env("PYTHONNOUSERSITE", "1")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH");
    c
}

// ---------------------------------------------------------------- installing

static JOB: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({"state": "idle"})));
static CANCEL_DL: AtomicBool = AtomicBool::new(false);

fn log(line: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(root());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(root().join("setup.log")) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line.trim_end());
    }
}

pub fn install_status() -> Value {
    JOB.lock().unwrap().clone()
}

pub fn cancel_install() {
    CANCEL_DL.store(true, Ordering::Relaxed);
}

/// Download and unpack Control and the engine for this PC, in the background. Poll install_status().
pub fn install() -> Result<(), String> {
    let b = build();
    if b.is_empty() {
        return Err("Strata needs an NVIDIA graphics card with driver 552 or newer.".into());
    }
    if JOB.lock().unwrap()["state"] == "running" {
        return Err("Strata is already downloading.".into());
    }
    let e = engine_asset(&b);
    let total = CONTROL.bytes + e.bytes;
    let free = paths::free_bytes(&paths::components_dir());
    // the downloads, their unpacked copies, and the prepared model Strata writes on its first start
    // (of the first file only: the lookup table is read where it is. The biggest Qwen4 variant's, whatever is chosen)
    let biggest = local_plan::CATALOG.iter().filter(|m| m.id.starts_with("qwen4-"))
        .map(|m| m.bytes + 1_073_741_824).max().unwrap_or(30 * 1_073_741_824);
    let need = total * 3 + biggest;
    if free > 0 && free < need {
        return Err(format!("Strata needs about {:.0} GB of free disk space (its download, and a prepared copy of the model it writes on the first start); the drive has {:.1} GB.",
                           need as f64 / 1_073_741_824.0, free as f64 / 1_073_741_824.0));
    }
    CANCEL_DL.store(false, Ordering::Relaxed);
    *JOB.lock().unwrap() = json!({"state": "running", "done": 0, "total": total, "error": ""});
    std::thread::spawn(move || {
        let r = run_install(&b);
        let mut j = JOB.lock().unwrap();
        match r {
            Ok(()) => j["state"] = json!("done"),
            Err(e) if e == "paused" => j["state"] = json!("paused"),
            Err(e) => {
                log(&format!("failed: {e}"));
                j["state"] = json!("failed");
                j["error"] = json!(e);
            }
        }
    });
    Ok(())
}

fn run_install(b: &str) -> Result<(), String> {
    let dl = root().join("dl");
    let e = engine_asset(b);
    let set = |n: u64| JOB.lock().unwrap()["done"] = json!(n);
    let mut base = 0;
    for a in [&CONTROL, e] {
        log(&format!("downloading {}", a.name));
        let url = format!("https://github.com/Niko1221/Strata/releases/download/{RELEASE}/{}", a.name);
        let info = FileInfo { name: a.name.into(), size: a.bytes, sha256: Some(a.sha256.into()) };
        let b0 = base;
        model_fetch::fetch(&url, &dl.join(a.name), &info, &|n| set(b0 + n), &|l| log(l), &CANCEL_DL)?;
        base += a.bytes;
    }
    // fresh folders, so nothing from another release mixes in
    let _ = std::fs::remove_file(stamp());
    let _ = std::fs::remove_dir_all(control_dir());
    let _ = std::fs::remove_dir_all(components().join("shapes"));
    std::fs::create_dir_all(control_dir()).map_err(|e| e.to_string())?;
    zip::unzip_into(&dl.join(CONTROL.name), &control_dir()).map_err(|e| format!("couldn't unpack {}: {e}", CONTROL.name))?;
    let into = engine_folder(b);
    std::fs::create_dir_all(&into).map_err(|e| e.to_string())?;
    untar(&dl.join(e.name), &into)?;
    if !python().is_file() || !into.join("strata.exe").is_file() {
        return Err("Strata unpacked without its Python or strata.exe".into());
    }
    std::fs::write(stamp(), format!("{b} {RELEASE}")).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&dl);
    log(&format!("Strata {RELEASE} ({b}) installed"));
    Ok(())
}

/// Unpack a .tar.gz with the tar that comes with Windows 10 and 11.
fn untar(archive: &Path, into: &Path) -> Result<(), String> {
    let tar = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe")).filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("tar"));
    let mut c = sys::command(tar);
    c.arg("-xzf").arg(archive).arg("-C").arg(into);
    let o = sys::run_capture(c, Duration::from_secs(600)).map_err(|e| format!("couldn't run tar: {e}"))?;
    if o.code != Some(0) {
        return Err(format!("couldn't unpack {}: {}", archive.display(), o.stderr.trim()));
    }
    Ok(())
}

// ---------------------------------------------------------------- running it

#[derive(Clone)]
struct State {
    /// stopped | starting | ready | failed
    phase: &'static str,
    port: u16,
    model: &'static str,
    /// What `strata launch` said last while it starts.
    progress: String,
    error: String,
    /// Started with its picture reader: images go to it directly.
    vision: bool,
}
static ST: Mutex<State> = Mutex::new(State { phase: "stopped", port: 0, model: "", progress: String::new(), error: String::new(), vision: false });
static CANCEL_START: AtomicBool = AtomicBool::new(false);
/// Bumped on every start and stop, so a start thread from before a stop leaves the state alone.
static GEN: AtomicU64 = AtomicU64::new(0);

fn run_file() -> PathBuf {
    root().join("run.json")
}
fn launch_log() -> PathBuf {
    root().join("launch.log")
}

fn get(port: u16, path: &str) -> Option<Value> {
    let mut r = net::get(Profile::Normal, &format!("http://127.0.0.1:{port}{path}"), &[]).ok()?;
    if net::status(&r) != 200 {
        return None;
    }
    serde_json::from_str(&net::text(&mut r)).ok()
}
fn loaded(port: u16) -> bool {
    port != 0 && get(port, "/v1/status").is_some_and(|v| v["loaded"] == true)
}

/// Whether Strata is the engine of record: starting, running, or stopped with an error to show.
pub fn engaged() -> bool {
    ST.lock().unwrap().phase != "stopped"
}

/// Start (or restart with new settings) Strata for this setup. Returns at once; it prepares and loads in the background.
pub fn start(model_id: &str, ctx: u32, vision: Option<&str>) -> Result<(), String> {
    if !supports(model_id) {
        return Err("Strata runs Qwen4 35B-A3B only.".into());
    }
    if !installed() {
        return Err("Strata isn't downloaded yet. Press \"Download Strata\" first.".into());
    }
    let m = local_plan::model(model_id).ok_or("That model isn't in the list.")?;
    if !crate::local_server::model_installed(m) {
        return Err(format!("{} isn't downloaded yet. Choose llama.cpp as the engine and press \"Download\" first.", m.name));
    }
    let model_dir = crate::local_server::model_dir(m);
    let o = Opts::from_settings(&settings::load());
    let threads = sys::cpu_threads();
    // the same port as last time when it is free (an app that was pointed at Strata keeps working), else a new one
    let saved = std::fs::read_to_string(run_file()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["port"].as_u64()).map(|p| p as u16).unwrap_or(0);
    let port = if saved != 0 && (std::net::TcpListener::bind(("127.0.0.1", saved)).is_ok() || loaded(saved)) {
        saved
    } else {
        std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())?
    };
    alias_files(&model_dir, &quant_folder(m), &strata_size(m))?;
    let args = launch_args(&model_dir, m.id, ctx, port, vision, &o, threads);
    let generation = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    CANCEL_START.store(false, Ordering::Relaxed);
    *ST.lock().unwrap() = State { phase: "starting", port, model: m.id, progress: "Starting Strata…".into(), error: String::new(), vision: vision.is_some() };
    let _ = std::fs::write(run_file(), json!({"port": port, "model": m.id, "vision": vision.is_some()}).to_string());
    let _ = std::fs::write(launch_log(), format!("$ strata {}\n", args.join(" ")));
    log(&format!("starting: strata {}", args.join(" ")));
    std::thread::spawn(move || run_launch(generation, args, port));
    Ok(())
}

/// The last line `strata launch` printed that says something (it redraws progress lines with carriage returns).
fn last_line(text: &str) -> Option<String> {
    text.split(['\r', '\n']).map(str::trim).filter(|l| !l.is_empty()).last().map(|l| l.chars().take(160).collect())
}

fn run_launch(generation: u64, args: Vec<String>, port: u16) {
    let current = || GEN.load(Ordering::SeqCst) == generation;
    let on_out = |t: &str| {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(launch_log()) {
            let _ = f.write_all(t.replace('\r', "\n").as_bytes());
        }
        if let Some(l) = last_line(t).filter(|_| current()) {
            ST.lock().unwrap().progress = l;
        }
    };
    // the first start prepares a 16 GB copy of the model: give it time
    let r = sys::run_capture_live(command(&args), Duration::from_secs(1800), &CANCEL_START, Some(&on_out));
    if !current() {
        return;
    }
    let mut st = ST.lock().unwrap();
    match r {
        Ok(o) if o.cancelled => st.phase = "stopped",
        Ok(o) if o.code == Some(0) && loaded(port) => {
            st.phase = "ready";
            st.progress.clear();
            log(&format!("ready on port {port}"));
        }
        Ok(o) => {
            let said = last_line(&o.stderr).or_else(|| last_line(&o.stdout)).unwrap_or_default();
            st.phase = "failed";
            st.error = if o.timed_out { "Strata didn't get ready within 30 minutes.".into() } else { format!("Strata didn't start. {said}") };
            log(&format!("failed: {}", st.error));
        }
        Err(e) => {
            st.phase = "failed";
            st.error = format!("Strata couldn't be run ({e}).");
        }
    }
}

/// Stop Strata if Lumilite started it (or found it running). Waits until it has stopped.
pub fn stop() {
    let was = ST.lock().unwrap().phase;
    if !run_file().is_file() && was == "stopped" {
        return;
    }
    GEN.fetch_add(1, Ordering::SeqCst);
    CANCEL_START.store(true, Ordering::Relaxed);
    if installed() {
        let o = sys::run_capture(command(&["launch".into(), "--stop".into()]), Duration::from_secs(90));
        log(&format!("stopped: {}", o.map(|o| last_line(&o.stdout).unwrap_or_default()).unwrap_or_else(|e| e.to_string())));
    }
    let _ = std::fs::remove_file(run_file());
    let mut st = ST.lock().unwrap();
    st.phase = "stopped";
    st.progress.clear();
    st.error.clear();
}

/// At launch: a Strata still serving from the last session (Lumilite closed without stopping it) is used again.
pub fn adopt() -> bool {
    let Some(v) = std::fs::read_to_string(run_file()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return false };
    let port = v["port"].as_u64().unwrap_or(0) as u16;
    let model = local_plan::CATALOG.iter().find(|m| m.id == v["model"].as_str().unwrap_or("")).map(|m| m.id).unwrap_or("qwen4-35b-a3b");
    if !loaded(port) {
        let _ = std::fs::remove_file(run_file());
        return false;
    }
    *ST.lock().unwrap() = State { phase: "ready", port, model, progress: String::new(), error: String::new(), vision: v["vision"] == true };
    log(&format!("found Strata serving on port {port}"));
    true
}

/// The same shape as local_server::status(), plus "engine": "strata" and what it is doing while it starts.
pub fn status() -> Value {
    let st = ST.lock().unwrap().clone();
    let name = local_plan::model(st.model).map(|m| m.name).unwrap_or("");
    match st.phase {
        "starting" => json!({"state": "starting", "engine": "strata", "port": st.port, "model": st.model, "name": name, "note": "", "progress": st.progress}),
        "ready" if loaded(st.port) => json!({"state": "ready", "engine": "strata", "port": st.port, "model": st.model, "name": name, "note": ram_short_note(), "vision": st.vision}),
        "ready" => json!({"state": "failed", "engine": "strata", "error": format!("Strata stopped. {}", engine_log_tail(3).join(" | ")), "note": ""}),
        "failed" => json!({"state": "failed", "engine": "strata", "error": st.error, "note": ""}),
        _ => json!({"state": "stopped", "engine": "strata"}),
    }
}

thread_local! { pub static PROBING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// Whether whatever answers at this model address is a Strata server, whatever its port or machine: Strata's /metrics
/// has an "engine" and a "hardware" section no other server sends. Probed in the background and remembered for a minute,
/// so the mind map never waits on it; until the first answer arrives it is "no".
pub fn is_strata_at(base_url: &str) -> bool {
    use std::collections::HashMap;
    use std::time::Instant;
    static SEEN: LazyLock<Mutex<HashMap<String, (Instant, bool, bool)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let origin = base_url.trim().trim_end_matches('/').trim_end_matches("/v1").to_string();
    if !origin.starts_with("http") {
        return false;
    }
    let mut seen = SEEN.lock().unwrap();
    let e = seen.entry(origin.clone()).or_insert((Instant::now(), false, false));
    let known = e.1;
    let stale = !e.2 || e.0.elapsed() > Duration::from_secs(60);
    if stale && !e.2 {
        e.2 = true;   // a probe is running
        e.0 = Instant::now();
        std::thread::spawn(move || {
            PROBING.with(|p| p.set(true));   // the probe itself isn't a call worth drawing on the map
            let yes = net::get(Profile::Normal, &format!("{origin}/metrics"), &[]).ok()
                .filter(|r| net::status(r) == 200)
                .and_then(|mut r| serde_json::from_str::<Value>(&net::text(&mut r)).ok())
                .is_some_and(|v| v["engine"].is_object() && v["hardware"].is_object());
            let mut seen = SEEN.lock().unwrap();
            seen.insert(origin, (Instant::now(), yes, false));
        });
    }
    known
}

/// Whether the running Strata was started with its picture reader (local_server::sees).
pub fn sees() -> bool {
    let st = ST.lock().unwrap();
    st.phase == "ready" && st.vision
}

/// The address and model name for llm.rs while Strata runs for Lumilite. The name is the catalog's: Strata answers to
/// any, and llm.rs and think.rs know the model by it.
pub fn endpoint() -> Option<(String, String)> {
    let st = ST.lock().unwrap();
    if !matches!(st.phase, "starting" | "ready") {
        return None;
    }
    Some((format!("http://127.0.0.1:{}/v1", st.port), local_plan::model(st.model)?.api_name.to_string()))
}

// ---------------------------------------------------------------- watching it

/// What the monitor in Settings -> This PC shows: Strata's /metrics, cut down to what is worth a glance.
pub fn metrics() -> Value {
    let st = ST.lock().unwrap().clone();
    let Some(m) = (st.port != 0).then(|| get(st.port, "/metrics")).flatten() else {
        return json!({"running": false, "status": status()});
    };
    let e = &m["engine"];
    let h = &m["hardware"];
    let last = m["requests"].as_array().and_then(|r| r.iter().find(|x| x["decode_tok_s"].is_number())).cloned().unwrap_or(Value::Null);
    let t = &m["totals"];
    let drafts = |o: &Value, a: &Value| match (o.as_f64(), a.as_f64()) {
        (Some(o), Some(a)) if o > 0.0 => json!((a / o * 100.0).round()),
        _ => Value::Null,
    };
    json!({
        "running": true,
        "status": status(),
        "engine": {"version": e["version"], "context": e["context"], "kv": e["kv"], "kv_resident": e["kv_resident"],
                   "pool_workers": e["pool_workers"], "expert_cache_mib": e["expert_cache_mib"], "expert_slots": e["expert_slots"],
                   "experts": e["experts"], "vram_free_mib": e["vram_free_mib"], "mtp_max": e["mtp_max"]},
        "live": m["live"],
        "last": if last.is_null() { Value::Null } else {
            json!({"decode_tok_s": last["decode_tok_s"], "prompt_tokens": last["prompt_tokens"], "reused": last["reused"],
                   "output_tokens": last["output_tokens"], "first_token_s": last["first_engine_token_s"], "prompt_ms": last["prompt_ms"],
                   "hit_rate": last["hit_rate"], "drafts_pct": drafts(&last["drafts_offered"], &last["drafts_accepted"]), "time": last["time"]})
        },
        "totals": {"requests": t["requests"], "output_tokens": t["output_tokens"], "prompt_tokens": t["prompt_tokens"],
                   "drafts_pct": drafts(&t["drafts_offered"], &t["drafts_accepted"])},
        "hardware": {"gpu_util": h["gpu_util"], "gpu_temp": h["gpu_temp"], "gpu_power": h["gpu_power"], "gpu_power_limit": h["gpu_power_limit"],
                     "gpu_mem_used": h["gpu_mem_used"], "gpu_mem_total": h["gpu_mem_total"], "cpu": h["cpu"],
                     "ram_used": h["ram_used"], "ram_total": h["ram_total"]},
        "history": {"tok_s": m["history"]["tok_s"], "gpu_temp": m["history"]["gpu_temp"], "gpu_power": m["history"]["gpu_power"], "cpu": m["history"]["cpu"]},
    })
}

/// Strata's own logs live under %LOCALAPPDATA%\Strata\launch (one engine log per setup): the newest one.
fn engine_log() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Strata").join("launch");
    std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".engine.log"))
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

fn tail(file: &Path, n: usize) -> Vec<String> {
    let t = std::fs::read(file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    // Strata pads progress lines with spaces and NULs; keep the words
    let lines: Vec<String> = t.split(['\r', '\n']).map(|l| l.replace('\0', "").trim().to_string()).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.chars().take(300).collect()).collect()
}

/// The engine log of the current run: from its last "engine started" line (the file holds earlier runs too).
fn current_run_log() -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Some(mut f) = engine_log().and_then(|p| std::fs::File::open(p).ok()) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(256 * 1024)));
    let mut b = vec![];
    let _ = f.read_to_end(&mut b);
    let t = String::from_utf8_lossy(&b).into_owned();
    t.rfind("engine started").map(|i| t[i..].to_string()).unwrap_or(t)
}

/// When Strata started without room in RAM for its copy of the experts, it reads them from the disk on every word:
/// the answers are the same but much slower (47 against 72 tokens/s, measured). Said plainly, with what fixes it.
fn ram_short_note() -> String {
    ram_short(&current_run_log())
}
pub fn ram_short(log: &str) -> String {
    let Some(i) = log.find("not enough RAM for the expert arena") else { return String::new() };
    let short = log[i..].split("GiB short").next().and_then(|x| x.rsplit(['(', ' ']).find(|w| w.parse::<f64>().is_ok())).unwrap_or("");
    format!("Strata started without enough free memory for its copy of the experts{}, so it reads them from the disk and writes              more slowly. Close some programs, then press Restart.", if short.is_empty() { String::new() } else { format!(" ({short} GB short)") })
}

fn engine_log_tail(n: usize) -> Vec<String> {
    engine_log().map(|p| tail(&p, n)).unwrap_or_default()
}

/// The ends of Lumilite's launch log and Strata's engine log, for the monitor.
pub fn logs() -> Value {
    json!({"launch": tail(&launch_log(), 40), "engine": engine_log_tail(60), "engine_file": engine_log().map(|p| p.to_string_lossy().into_owned())})
}

/// For Settings -> This PC: whether Strata can be offered, its settings and limits on this PC.
pub fn info() -> Value {
    let st = settings::load();
    let o = Opts::from_settings(&st);
    let threads = sys::cpu_threads();
    let b = build();
    json!({
        "available": !b.is_empty(),
        "models": local_plan::CATALOG.iter().filter(|m| supports(&m.id)).map(|m| m.id).collect::<Vec<_>>(),
        "engine": settings::s(&st, &["local", "chat", "engine"]),
        "installed": installed(),
        "download_mb": if b.is_empty() { 0 } else { (CONTROL.bytes + engine_asset(&b).bytes) / 1_048_576 },
        "install": install_status(),
        "opts": {"workers": o.workers, "vram_reserve_mib": o.vram_reserve_mib, "mtp_sidecar": o.mtp_sidecar,
                 "kv_mode": o.kv_mode, "kv_grow": o.kv_grow, "extra_args": o.extra_args},
        "cores": physical_cores(threads),
        "default_workers": default_workers(threads),
        "release": RELEASE,
    })
}

pub fn shutdown() {
    cancel_install();
    stop();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_default_to_half_the_cores_and_at_most_eight() {
        assert_eq!(physical_cores(32), 16);
        assert_eq!(default_workers(32), 8); // Ryzen 9 5950X
        assert_eq!(default_workers(16), 4);
        assert_eq!(default_workers(12), 3);
        assert_eq!(default_workers(4), 2);
        assert_eq!(default_workers(64), 8);
    }

    #[test]
    fn pool_cores_skip_the_host_thread_and_twins() {
        assert_eq!(pool_cores(8, 32), "2-16:2");
        assert_eq!(pool_cores(15, 32), "2-30:2");
        assert_eq!(pool_cores(4, 16), "2-8:2");
        // no room for one a core: plain numbers, never processor 0
        assert_eq!(pool_cores(8, 12), "1-8");
        assert_eq!(pool_cores(8, 4), "1-3");
    }

    #[test]
    fn launch_arguments() {
        let o = Opts { workers: 8, vram_reserve_mib: 1024, mtp_sidecar: false, kv_mode: String::new(), kv_grow: false, extra_args: String::new() };
        let a = launch_args(Path::new(r"C:\m\UD-IQ3_XXS"), "qwen4-35b-a3b", 131072, 8095, None, &o, 32).join(" ");
        assert!(a.starts_with(r"launch --model-path C:\m\UD-IQ3_XXS --model UD-IQ3_XXS --family qwen4-35b-a3b"), "{a}");
        assert!(a.contains("--context 128k") && a.contains("--port 8095") && a.contains("--access local"), "{a}");
        assert!(a.contains("--pool-cores 2-16:2") && a.contains("--set vram-reserve-mib=1024") && a.contains("--mtp off"), "{a}");
        assert!(a.ends_with("--restart --yes --no-tui") && a.contains("--vision off"), "{a}");
        assert!(!a.contains("--kv"), "{a}");
        // another quant of the same model runs under its own folder name; Q5_K_M under the XL name (its PLE shard
        // is byte-identical, so the engine reads it with the same table)
        let q4 = launch_args(Path::new(r"C:\m\UD-Q4_K_M"), "qwen4-35b-a3b-q4km", 65536, 1, None, &o, 32).join(" ");
        assert!(q4.starts_with(r"launch --model-path C:\m\UD-Q4_K_M --model UD-Q4_K_M --family qwen4-35b-a3b"), "{q4}");
        let q5 = launch_args(Path::new(r"C:\m\UD-Q5_K_M"), "qwen4-35b-a3b-q5km", 65536, 1, Some("cpu"), &o, 32).join(" ");
        let d = std::env::temp_dir().join(format!("ln-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Qwen4-35B-A3B-UD-Q5_K_M-00001-of-00002.gguf"), b"x").unwrap();
        std::fs::write(d.join("mmproj-BF16.gguf"), b"y").unwrap();
        alias_files(&d, "UD-Q5_K_M", "UD-Q5_K_XL").unwrap();
        alias_files(&d, "UD-Q5_K_M", "UD-Q5_K_XL").unwrap(); // a second start finds them there
        assert_eq!(std::fs::read(d.join("Qwen4-35B-A3B-UD-Q5_K_XL-00001-of-00002.gguf")).unwrap(), b"x");
        assert!(!d.join("mmproj-BF16.gguf").with_file_name("mmproj-BF16.gguf.gguf").exists());
        let _ = std::fs::remove_dir_all(&d);
        assert!(q5.starts_with(r"launch --model-path C:\m\UD-Q5_K_M --model UD-Q5_K_XL --family qwen4-35b-a3b"), "{q5}");
        // someone else's build of the same size: run as that size, under a name of its own
        let unc = launch_args(Path::new(r"C:\m\u"), "qwen4-35b-a3b-uncensored-q5kxl", 65536, 1, None, &o, 32);
        assert!(unc.windows(2).any(|w| w[0] == "--save-preset" && w[1] == "qwen4-35b-a3b-uncensored-q5kxl-64k"), "{unc:?}");
        assert!(!q5.contains("--save-preset"), "{q5}");
        assert!(unc.join(" ").contains("--model UD-Q5_K_XL --family qwen4-35b-a3b --custom-label"), "{unc:?}");
        assert!(unc.contains(&"Qwen4 35B-A3B Uncensored Q5_K_XL".to_string()), "one argument, spaces and all: {unc:?}");
        assert!(!a.contains("--custom-label") && !q5.contains("--custom-label"));
        let side = launch_args(Path::new("x"), "qwen4-35b-a3b", 16384, 1, Some("cpu"), &Opts { mtp_sidecar: true, ..o.clone() }, 32).join(" ");
        assert!(side.contains("--context 16k") && side.contains("--mtp on") && side.contains("--vision cpu"), "{side}");
        // the kv settings and the typed line come after Lumilite's own flags
        let kv = Opts { kv_mode: "k8v4".into(), kv_grow: true, extra_args: "--parallel 4".into(), ..o };
        let s2 = launch_args(Path::new("x"), "qwen4-35b-a3b", 16384, 1, None, &kv, 32).join(" ");
        assert!(s2.contains("--kv k8v4 --kv-grow --restart --yes --no-tui --parallel 4"), "{s2}");
    }

    #[test]
    fn extra_args_split_like_a_shell() {
        assert_eq!(shell_words(r"--kv k8v4"), vec!["--kv", "k8v4"]);
        assert_eq!(shell_words("  --set   ple-io=q8 \t"), vec!["--set", "ple-io=q8"]);
        assert_eq!(shell_words("--label \"two words\""), vec!["--label", "two words"]);
        assert_eq!(shell_words("--label 'two words'"), vec!["--label", "two words"]);
        assert_eq!(shell_words("--label \"a\\\"b\""), vec!["--label", "a\"b"]);
        assert_eq!(shell_words("bare\"quote"), vec!["barequote"]);
        assert!(shell_words("   ").is_empty());
    }

    #[test]
    fn settings_are_bounded() {
        let o = Opts::from_settings(&json!({"local": {"strata": {"workers": 999, "vram_reserve_mib": 1, "mtp_sidecar": true}}}));
        assert!(o.workers < 999 && o.workers >= 1);
        assert_eq!(o.vram_reserve_mib, 512);
        assert!(o.mtp_sidecar);
        assert_eq!(o.kv_mode, "");
        assert!(!o.kv_grow);
        assert_eq!(o.extra_args, "");
        let d = Opts::from_settings(&json!({}));
        assert_eq!(d.workers, default_workers(sys::cpu_threads()).min(physical_cores(sys::cpu_threads()).saturating_sub(1).max(1)));
        assert_eq!(d.vram_reserve_mib, 1024);
        assert!(!d.mtp_sidecar);
    }

    #[test]
    fn prepared_files_are_found_by_stratas_names() {
        let m = |id| local_plan::model(id).unwrap();
        let (q5, unc, q3) = (m("qwen4-35b-a3b-q5km"), m("qwen4-35b-a3b-uncensored-q5kxl"), m("qwen4-35b-a3b"));
        let d = Path::new("d");
        let (prep, pack) = prepared_dirs(q5, d).unwrap();
        assert_eq!(prep, d.join("models").join(FAMILY).join("prepared").join("UD-Q5_K_XL"));
        assert_eq!(pack, d.join("packs").join("qwen4-35b-a3b-ud-q5_k_xl"));
        // the custom build shares the prepared copy, not the expert table (the name Strata's own run_tag gives)
        let (prep2, pack2) = prepared_dirs(unc, d).unwrap();
        assert_eq!(prep2, prep);
        assert_eq!(pack2, d.join("packs").join("qwen4-35b-a3b-custom-qwen4-35b-a3b-uncensored-q5-k-xl"));
        assert!(shares_prepared(q5, unc) && !shares_prepared(q5, q3));
        assert!(prepared_dirs(m("bonsai25-27b"), d).is_none());
        assert_eq!(alias_name(q5, "Qwen4-35B-A3B-UD-Q5_K_M-00001-of-00002.gguf").as_deref(), Some("Qwen4-35B-A3B-UD-Q5_K_XL-00001-of-00002.gguf"));
        assert_eq!(alias_name(q3, "Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf"), None);
    }

    #[test]
    fn only_qwen4_and_only_when_chosen() {
        assert!(supports("qwen4-35b-a3b"));
        assert!(!supports("bonsai25-27b"));
        let st = json!({"local": {"chat": {"engine": "strata"}}});
        assert!(wanted(&st, "qwen4-35b-a3b"));
        assert!(!wanted(&st, "qwen36-35b-a3b"));
        assert!(!wanted(&json!({"local": {"chat": {"engine": "llama"}}}), "qwen4-35b-a3b"));
    }

    #[test]
    fn progress_lines() {
        assert_eq!(last_line("Loading the model… 15 s\rLoading the model… 30 s\r   \n").as_deref(), Some("Loading the model… 30 s"));
        assert_eq!(last_line("  \n "), None);
        assert_eq!(ctx_label(131072), "128k");
        assert_eq!(ctx_label(32768), "32k");
    }

    #[test]
    fn ram_short_is_noticed() {
        let log = "strata generate: not enough RAM for the expert arena (it needs 21.20 GiB, with the 8.00 GiB --ram-keep-gib asks to leave free and 17.19 GiB is available (4.01 GiB short, after waiting)): this run reads the experts from the file";
        let n = ram_short(log);
        assert!(n.contains("(4.01 GB short)") && n.contains("Restart"), "{n}");
        assert_eq!(ram_short("strata generate: resident RAM mode: 12.2 GiB of experts in RAM"), "");
    }

    #[test]
    fn assets_are_pinned() {
        for a in [&CONTROL, &ENGINE_CUDA13, &ENGINE_CUDA12] {
            assert_eq!(a.sha256.len(), 64);
            assert!(a.bytes > 10_000_000);
        }
    }
}
