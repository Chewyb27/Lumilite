//! Running a model from local_plan's catalog on this PC, with Lumi-Nite's own llama-server.
//!
//! The server is Prism ML's llama.cpp build (a superset of upstream that also runs Bonsai's ternary format), pinned
//! to one release and checked against its published SHA-256, in the folder for large things
//! (components\llama\bin). Models go to components\llama\models through model_fetch (resumable, checked). The
//! server listens on 127.0.0.1 only, on a port chosen at start, and it is tied to this app with a job object, so it
//! can't outlive it, even after a crash. Settings -> This PC is the place that configures it (local_config.js).

use crate::local_plan::{self, Config, Hw};
use crate::model_fetch::{self, FileInfo};
use crate::net::{self, Profile};
use crate::{paths, settings, sys, voice};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const TAG: &str = "prism-b12232-f702476";

struct Asset {
    name: &'static str,
    bytes: u64,
    sha256: &'static str,
}

/// Builds for each kind of PC: CUDA 13 needs an NVIDIA driver of 580 or newer, CUDA 12.4 one of 552 or newer.
const CUDA13: &[Asset] = &[
    Asset { name: "llama-prism-b12232-f702476-bin-win-cuda-13.3-x64.zip", bytes: 218_615_991, sha256: "20601cbf586ca4383b6c0cd9fc8020d24a45b5240da37b445bd01cf4676c5a6c" },
    Asset { name: "cudart-llama-bin-win-cuda-13.3-x64.zip", bytes: 390_970_417, sha256: "1462a050eb4c684921ba51dcc4cc488a036674c3e73e9945ee705b854808d03e" },
];
const CUDA12: &[Asset] = &[
    Asset { name: "llama-prism-b12232-f702476-bin-win-cuda-12.4-x64.zip", bytes: 345_008_231, sha256: "b8fc8ed66a77b946792c03d388df1f935acd292d59c8568468ea38d1f457b499" },
    Asset { name: "cudart-llama-bin-win-cuda-12.4-x64.zip", bytes: 391_443_627, sha256: "8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6" },
];
const CPU: &[Asset] = &[
    Asset { name: "llama-prism-b12232-f702476-bin-win-cpu-x64.zip", bytes: 21_709_114, sha256: "0d130c303efab5a3703695357ba92946024f97df91701616c56879fe7f50c022" },
];

pub fn root() -> PathBuf {
    paths::components_dir().join("llama")
}
fn bin_dir() -> PathBuf {
    root().join("bin")
}
fn models_dir() -> PathBuf {
    root().join("models")
}
fn exe() -> PathBuf {
    bin_dir().join("llama-server.exe")
}
fn model_path(m: &local_plan::Model) -> PathBuf {
    models_dir().join(m.file)
}

/// Which build suits this PC, from the NVIDIA driver's version ("cpu" with no NVIDIA card).
pub fn build_for(driver: &str, has_gpu: bool) -> &'static str {
    let major: u32 = driver.split('.').next().and_then(|x| x.parse().ok()).unwrap_or(0);
    match (has_gpu, major) {
        (true, m) if m >= 580 => "cuda13",
        (true, m) if m >= 552 => "cuda12",
        _ => "cpu",
    }
}
fn assets(build: &str) -> &'static [Asset] {
    match build {
        "cuda13" => CUDA13,
        "cuda12" => CUDA12,
        _ => CPU,
    }
}
fn installed_build() -> String {
    std::fs::read_to_string(bin_dir().join(".build")).unwrap_or_default().trim().to_string()
}
pub fn model_installed(m: &local_plan::Model) -> bool {
    model_path(m).metadata().map(|x| x.len() == m.bytes).unwrap_or(false)
}

// ---------------------------------------------------------------- hardware, as the estimate needs it
static HW: LazyLock<Mutex<Option<(Instant, Hw, String)>>> = LazyLock::new(|| Mutex::new(None));

/// The card, memory and processor right now (cached for two seconds: the sliders ask often). Also the build to use.
pub fn hardware() -> (Hw, String) {
    let mut g = HW.lock().unwrap();
    if let Some((t, hw, b)) = g.as_ref() {
        if t.elapsed() < Duration::from_secs(2) {
            return (hw.clone(), b.clone());
        }
    }
    let gpus = sys::gpus();
    let best = gpus.iter().max_by_key(|g| g.total_mb);
    let (speed, sticks) = sys::ram_speed();
    let total = sys::ram_gb() * 1024.0;
    let hw = Hw {
        gpu: best.map(|b| b.name.clone()).unwrap_or_default(),
        vram_total: best.map(|b| b.total_mb as f64).unwrap_or(0.0),
        vram_used: best.map(|b| if b.used_mb > 0 { b.used_mb } else { b.total_mb.saturating_sub(b.free_mb) } as f64).unwrap_or(0.0),
        ram_total: total,
        ram_used: (total - sys::ram_free_gb() * 1024.0).max(0.0),
        threads: sys::cpu_threads(),
        gpu_gbs: best.map(|b| local_plan::card_gbs(&b.name, b.total_mb as f64)).unwrap_or(0.0),
        ram_gbs: local_plan::ram_gbs(speed, sticks),
    };
    let build = build_for(best.map(|b| b.driver.as_str()).unwrap_or(""), best.is_some()).to_string();
    *g = Some((Instant::now(), hw.clone(), build.clone()));
    (hw, build)
}

/// For trying the configurator as another PC would see it: LUMINITE_FAKE_HW="vram_total,vram_used,ram_total,ram_used"
/// in MiB replaces those four readings in what Settings shows. Starting a model never uses it (see start()).
pub fn hardware_shown() -> (Hw, String) {
    let (mut hw, build) = hardware();
    if let Some(f) = std::env::var("LUMINITE_FAKE_HW").ok() {
        let n: Vec<f64> = f.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if n.len() == 4 {
            (hw.vram_total, hw.vram_used, hw.ram_total, hw.ram_used) = (n[0], n[1], n[2], n[3]);
        }
    }
    (hw, build)
}

/// What Lumi-Nite's own engines hold right now (MiB of graphics memory, MiB of memory): the running model's
/// estimate and the speech engine's, so the plan counts them as parts of the setup instead of "other programs".
pub fn own_usage() -> (f64, f64) {
    let mut v = 0.0;
    let mut r = 0.0;
    if let Some(run) = RUN.lock().unwrap().as_ref() {
        v += run.vram;
        r += run.ram;
    }
    match voice::service_status()["device"].as_str() {
        Some("cuda") => {
            v += local_plan::SPEECH_GPU_VRAM_MIB;
            r += local_plan::SPEECH_GPU_RAM_MIB;
        }
        Some("cpu") => r += local_plan::SPEECH_CPU_RAM_MIB,
        _ => {}
    }
    (v, r)
}

/// The estimate for a setup on this PC as it is now, plus what is downloaded and running.
pub fn plan(cfg: &Config) -> Value {
    let (hw, build) = hardware_shown();
    let (ov, or) = own_usage();
    let mut p = local_plan::plan(cfg, &hw, ov, or);
    let need_build = installed_build() != format!("{build} {TAG}");
    let build_mb: u64 = assets(&build).iter().map(|a| a.bytes).sum::<u64>() / 1_048_576;
    if let Some(opts) = p["options"].as_array_mut() {
        for o in opts {
            let m = local_plan::model(o["id"].as_str().unwrap_or("")).unwrap();
            // ready to start only when both the model and this PC's server build are here
            o["installed"] = json!(model_installed(m) && !need_build);
            let extra = if need_build { build_mb } else { 0 } as f64 / 1024.0;
            o["download_gb"] = json!(((if model_installed(m) { 0.0 } else { m.bytes as f64 / 1_073_741_824.0 } + extra) * 10.0).round() / 10.0);
        }
    }
    p["build"] = json!({"kind": build, "installed": !need_build});
    p["status"] = status();
    p["install"] = install_status();
    p["warning"] = json!(WARNING.lock().unwrap().clone());
    p
}

// ---------------------------------------------------------------- downloading the server and a model
static JOB: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({"state": "idle"})));
static CANCEL: AtomicBool = AtomicBool::new(false);

pub fn install_status() -> Value {
    JOB.lock().unwrap().clone()
}

pub fn cancel_install() {
    CANCEL.store(true, Ordering::Relaxed);
}

fn log(line: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(root());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(root().join("setup.log")) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line.trim_end());
    }
}

/// Download the server build (if this PC doesn't have it yet) and the model, in the background. Poll install_status().
pub fn install(model_id: &str) -> Result<(), String> {
    let m = local_plan::model(model_id).ok_or("That model isn't in the list.")?;
    {
        let j = JOB.lock().unwrap();
        if j["state"] == "running" {
            return Err("A download is already running.".into());
        }
    }
    let (_, build) = hardware();
    let need_build = installed_build() != format!("{build} {TAG}");
    let free = paths::free_bytes(&paths::components_dir());
    let need: u64 = if model_installed(m) { 0 } else { m.bytes } + if need_build { assets(&build).iter().map(|a| a.bytes * 2).sum() } else { 0 };
    if free > 0 && free < need + 1_073_741_824 {
        return Err(format!("This needs about {:.1} GB of free disk space on the drive that holds voice and models, and it has {:.1} GB. Free some space or choose another folder in Settings -> Storage.",
                           (need + 1_073_741_824) as f64 / 1_073_741_824.0, free as f64 / 1_073_741_824.0));
    }
    CANCEL.store(false, Ordering::Relaxed);
    let mut steps = vec![];
    if need_build {
        steps.push(json!({"id": "server", "label": "The model server (llama.cpp)", "done": 0, "total": assets(&build).iter().map(|a| a.bytes).sum::<u64>()}));
    }
    steps.push(json!({"id": "model", "label": m.name, "done": if model_installed(m) { m.bytes } else { 0 }, "total": m.bytes}));
    *JOB.lock().unwrap() = json!({"state": "running", "model": m.id, "steps": steps, "error": ""});
    let id = m.id;
    std::thread::spawn(move || {
        let r = run_install(id, &build, need_build);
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

fn set_done(step: &str, n: u64) {
    let mut j = JOB.lock().unwrap();
    if let Some(s) = j["steps"].as_array_mut().and_then(|a| a.iter_mut().find(|s| s["id"] == step)) {
        s["done"] = json!(n);
    }
}

fn run_install(id: &str, build: &str, need_build: bool) -> Result<(), String> {
    let m = local_plan::model(id).unwrap();
    if need_build {
        let dl = root().join("dl");
        let mut base = 0;
        for a in assets(build) {
            log(&format!("downloading {}", a.name));
            let url = format!("https://github.com/PrismML-Eng/llama.cpp/releases/download/{TAG}/{}", a.name);
            let info = FileInfo { name: a.name.into(), size: a.bytes, sha256: Some(a.sha256.into()) };
            let b = base;
            model_fetch::fetch(&url, &dl.join(a.name), &info, &|n| set_done("server", b + n), &|l| log(l), &CANCEL)?;
            base += a.bytes;
        }
        // a fresh folder, so files from another build never mix in
        let _ = std::fs::remove_dir_all(bin_dir());
        std::fs::create_dir_all(bin_dir()).map_err(|e| e.to_string())?;
        for a in assets(build) {
            let mut c = sys::command("tar");
            c.arg("-xf").arg(dl.join(a.name)).arg("-C").arg(bin_dir());
            let o = sys::run_capture(c, Duration::from_secs(300)).map_err(|e| format!("couldn't unpack {} ({e})", a.name))?;
            if o.code != Some(0) {
                return Err(format!("couldn't unpack {}: {}", a.name, o.stderr.trim().chars().take(200).collect::<String>()));
            }
        }
        if !exe().is_file() {
            return Err("the server build unpacked without llama-server.exe".into());
        }
        std::fs::write(bin_dir().join(".build"), format!("{build} {TAG}")).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&dl);
        log(&format!("server build {build} {TAG} installed"));
    }
    if !model_installed(m) {
        log(&format!("downloading {}", m.file));
        let url = format!("https://huggingface.co/{}/resolve/main/{}", m.repo, m.file);
        let info = FileInfo { name: m.file.into(), size: m.bytes, sha256: Some(m.sha256.into()) };
        model_fetch::fetch(&url, &model_path(m), &info, &|n| set_done("model", n), &|l| log(l), &CANCEL)?;
        log(&format!("{} downloaded", m.file));
    }
    Ok(())
}

// ---------------------------------------------------------------- running it
struct Running {
    child: Child,
    port: u16,
    model: &'static str,
    vram: f64,
    ram: f64,
}
static RUN: Mutex<Option<Running>> = Mutex::new(None);
static WARNING: Mutex<String> = Mutex::new(String::new());

/// llama-server's arguments for a setup (without the model path and port).
pub fn args(m: &local_plan::Model, cfg: &Config) -> Vec<String> {
    let mut a: Vec<String> = vec![];
    let mut push = |xs: &[&str]| a.extend(xs.iter().map(|s| s.to_string()));
    push(&["-c", &cfg.ctx.to_string(), "-ctk", &cfg.cache, "-ctv", &cfg.cache, "-np", "1", "--jinja", "--alias", m.api_name]);
    push(&["--temp", &m.temp.to_string(), "--top-p", &m.top_p.to_string(), "--top-k", &m.top_k.to_string(), "--min-p", "0",
           "--presence-penalty", &m.presence.to_string()]);
    match cfg.device.as_str() {
        "cpu" => push(&["--device", "none", "-ngl", "0"]),
        "split" if m.moe => push(&["-fa", "on", "-ngl", "999", "--n-cpu-moe", &cfg.offload.min(m.units).to_string()]),
        "split" => push(&["-fa", "on", "-ngl", &(m.units - cfg.offload.min(m.units)).to_string()]),
        _ => push(&["-fa", "on", "-ngl", "999"]),
    }
    a
}

/// Start the configured model (stopping one that is running). Returns at once; it loads in the background.
pub fn start(cfg: &Config) -> Result<(), String> {
    let m = local_plan::model(&cfg.model).ok_or("Choose a model first.")?;
    if !exe().is_file() || !model_installed(m) {
        return Err(format!("{} isn't downloaded yet. Press \"Download\" first.", m.name));
    }
    stop();
    // always measured afresh and for real (never LUMINITE_FAKE_HW): loading into a spill is what all this prevents
    *HW.lock().unwrap() = None;
    let (hw, _) = hardware();
    let device = if hw.vram_total > 0.0 { cfg.device.as_str() } else { "cpu" };
    let mut cfg = cfg.clone();
    cfg.device = device.into();
    let (ov, or) = own_usage();
    let real = local_plan::plan(&cfg, &hw, ov, or);
    if real["fits"] != true {
        let k = if real["vram"]["over"] == true { "vram" } else { "ram" };
        let part = |id: &str| real[k]["parts"].as_array().and_then(|a| a.iter().find(|p| p["id"] == id)).and_then(|p| p["mib"].as_f64()).unwrap_or(0.0);
        let free = (real[k]["limit"].as_f64().unwrap_or(0.0) - part("other")).max(0.0);
        return Err(format!(
            "{} wasn't started: with the voice it needs about {:.1} GB of {}, and only {:.1} GB is free right now (other programs are using the rest). Close some, or choose a smaller setup.",
            m.name, (part("chat") + part("speech")) / 1024.0, if k == "vram" { "graphics memory" } else { "memory" }, free / 1024.0
        ));
    }
    let cost = local_plan::chat_cost(m, device, cfg.ctx, &cfg.cache, cfg.offload);
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())?;
    let logf = std::fs::OpenOptions::new().create(true).write(true).truncate(true).open(root().join("server.log")).map_err(|e| e.to_string())?;
    let mut c = sys::command(exe());
    c.current_dir(bin_dir())
        .arg("-m")
        .arg(model_path(m))
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(args(m, &cfg))
        .stdin(Stdio::null())
        .stdout(Stdio::from(logf.try_clone().map_err(|e| e.to_string())?))
        .stderr(Stdio::from(logf));
    let child = c.spawn().map_err(|e| format!("The model server wouldn't start ({e})."))?;
    sys::end_with_app(&child);
    log(&format!("started {} on port {port}: {}", m.id, args(m, &cfg).join(" ")));
    *RUN.lock().unwrap() = Some(Running { child, port, model: m.id, vram: cost.vram, ram: cost.ram });
    WARNING.lock().unwrap().clear();
    Ok(())
}

pub fn stop() {
    if let Some(mut r) = RUN.lock().unwrap().take() {
        sys::kill_tree(&mut r.child);
        let _ = r.child.wait();
    }
}

fn alive() -> Option<(u16, &'static str)> {
    let mut g = RUN.lock().unwrap();
    let r = g.as_mut()?;
    match r.child.try_wait() {
        Ok(None) => Some((r.port, r.model)),
        _ => None,
    }
}

fn log_tail(n: usize) -> String {
    let t = std::fs::read_to_string(root().join("server.log")).unwrap_or_default();
    let lines: Vec<&str> = t.lines().filter(|l| l.contains(" E ") || l.to_lowercase().contains("error") || l.contains("failed")).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.trim().chars().take(200).collect::<String>()).collect::<Vec<_>>().join(" | ")
}

pub fn status() -> Value {
    let Some((port, model)) = alive() else {
        let had = RUN.lock().unwrap().is_some();
        return if had {
            json!({"state": "failed", "error": format!("The model server stopped. {}", log_tail(3))})
        } else {
            json!({"state": "stopped"})
        };
    };
    let ready = net::get(Profile::Normal, &format!("http://127.0.0.1:{port}/health"), &[]).map(|r| net::status(&r) == 200).unwrap_or(false);
    json!({"state": if ready { "ready" } else { "starting" }, "port": port, "model": model,
           "name": local_plan::model(model).map(|m| m.name).unwrap_or("")})
}

/// The address and model name for llm.rs (provider kind "local"), whether or not it has finished loading.
pub fn endpoint() -> Option<(String, String)> {
    let (port, model) = alive()?;
    Some((format!("http://127.0.0.1:{port}/v1"), local_plan::model(model)?.api_name.to_string()))
}

/// Why a reply can't come from the model on this PC, in plain words.
pub fn not_running() -> String {
    let w = WARNING.lock().unwrap().clone();
    if !w.is_empty() {
        return w;
    }
    match status()["state"].as_str() {
        Some("failed") => format!("{} Open Settings -> This PC to start it again.", status()["error"].as_str().unwrap_or("")),
        _ => "The model on this PC isn't running. Open Settings -> This PC and press Start.".into(),
    }
}

pub fn wait_ready(timeout: Duration) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < timeout {
        match status()["state"].as_str() {
            Some("ready") => return true,
            Some("starting") => std::thread::sleep(Duration::from_millis(500)),
            _ => return false,
        }
    }
    false
}

/// At launch: start the configured model if it's downloaded and the PC has room for the whole setup right now.
/// Then the speech engine, on the device the setup says. If something else took the room (a game, Blender), nothing
/// is loaded into a spill: a warning waits for the window instead.
pub fn autostart() {
    std::thread::spawn(|| {
        let st = settings::load();
        let cfg = Config::from_settings(&st);
        let wanted = local_plan::model(&cfg.model).filter(|m| model_installed(m) && exe().is_file());
        if let Some(m) = wanted {
            let p = plan(&cfg);
            if p["fits"] == true {
                if let Err(e) = start(&cfg) {
                    *WARNING.lock().unwrap() = e;
                } else {
                    wait_ready(Duration::from_secs(300));
                }
            } else {
                let what = if p["vram"]["over"] == true { "graphics memory" } else { "memory" };
                *WARNING.lock().unwrap() = format!(
                    "{} wasn't started: other programs are using the {what} it needs right now. Close them, or open Settings -> This PC to choose a setup that fits.",
                    m.name
                );
                log(&WARNING.lock().unwrap());
            }
        }
        if settings::s(&st, &["voice", "engine"]) == "chatterbox" {
            voice::warm_up();
        }
    });
}

pub fn shutdown() {
    cancel_install();
    stop();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_by_driver() {
        assert_eq!(build_for("610.88", true), "cuda13");
        assert_eq!(build_for("566.36", true), "cuda12");
        assert_eq!(build_for("537.13", true), "cpu");
        assert_eq!(build_for("", false), "cpu");
    }

    #[test]
    fn server_arguments() {
        let bonsai = local_plan::model("bonsai25-27b").unwrap();
        let qwen = local_plan::model("qwen36-35b-a3b").unwrap();
        let cfg = |device: &str, off: u32| Config { model: "".into(), device: device.into(), ctx: 16384, cache: "q4_0".into(), offload: off, speech: "cpu".into(), margin: 400.0 };
        let a = args(bonsai, &cfg("gpu", 0)).join(" ");
        assert!(a.contains("-ngl 999") && a.contains("-c 16384") && a.contains("-ctk q4_0") && a.contains("-np 1") && a.contains("--min-p 0"));
        assert!(args(qwen, &cfg("split", 36)).join(" ").contains("--n-cpu-moe 36"));
        assert!(args(bonsai, &cfg("split", 4)).join(" ").contains("-ngl 60"));
        assert!(args(bonsai, &cfg("cpu", 0)).join(" ").contains("--device none"));
        assert!(args(bonsai, &cfg("gpu", 0)).join(" ").contains(bonsai.api_name));
    }

    #[test]
    fn every_asset_is_pinned() {
        for a in CUDA13.iter().chain(CUDA12).chain(CPU) {
            assert_eq!(a.sha256.len(), 64);
            assert!(a.bytes > 1_000_000);
        }
        for m in local_plan::CATALOG {
            assert_eq!(m.sha256.len(), 64, "{}", m.id);
            assert!(m.api_name.contains("qwen3"), "{} must be recognised as a Qwen3 model by llm.rs", m.id);
        }
    }
}
