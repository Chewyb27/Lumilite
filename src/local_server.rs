//! Running a model from local_plan's catalog on this PC, with Lumilite's own llama-server.
//!
//! The server is Prism ML's llama.cpp build (a superset of upstream that also runs Bonsai's ternary format), pinned
//! to one release and checked against its published SHA-256, in the folder for large things
//! (components\llama\bin). Models go to components\llama\models through model_fetch (resumable, checked). The
//! server listens on 127.0.0.1 only, on a port chosen at start, and it is tied to this app with a job object, so it
//! can't outlive it, even after a crash. Settings -> This PC is the place that configures it (local_config.js).

use crate::local_plan::{self, Config, Hw};
use crate::model_fetch::{self, FileInfo};
use crate::net::{self, Profile};
use crate::{paths, settings, strata, sys, voice, zip};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const TAG: &str = "prism-b12303-ba8becb";

struct Asset {
    name: &'static str,
    bytes: u64,
    sha256: &'static str,
}

/// Builds for each kind of PC: CUDA 13 needs an NVIDIA driver of 580 or newer, CUDA 12.4 one of 552 or newer.
const CUDA13: &[Asset] = &[
    Asset { name: "llama-prism-b12303-ba8becb-bin-win-cuda-13.3-x64.zip", bytes: 224_460_694, sha256: "42839b464a59ad81faa21b239d4ca4ef2106ec342031d341a76c885dbe4e8915" },
    Asset { name: "cudart-llama-bin-win-cuda-13.3-x64.zip", bytes: 390_970_417, sha256: "1462a050eb4c684921ba51dcc4cc488a036674c3e73e9945ee705b854808d03e" },
];
const CUDA12: &[Asset] = &[
    Asset { name: "llama-prism-b12303-ba8becb-bin-win-cuda-12.4-x64.zip", bytes: 354_978_850, sha256: "bdb165beaef64b4361acf64e52e68c5f1d642e20d101aa49a88fcce57fa13151" },
    Asset { name: "cudart-llama-bin-win-cuda-12.4-x64.zip", bytes: 391_443_627, sha256: "8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6" },
];
const CPU: &[Asset] = &[
    Asset { name: "llama-prism-b12303-ba8becb-bin-win-cpu-x64.zip", bytes: 21_717_679, sha256: "495f37680dd4e462391a8ef7feddb1354b743f0eda028448dd56ca8c639b21c5" },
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
/// The llama-server to run: the downloaded build, or LUMINITE_LLAMA_SERVER (another build, for trying an older or
/// self-built server; nothing in the UI sets it).
fn server_exe() -> PathBuf {
    std::env::var_os("LUMINITE_LLAMA_SERVER").map(PathBuf::from).filter(|p| p.is_file()).unwrap_or_else(exe)
}
/// The model's files: the paths the repo-relative names of `file` and `extra` land at. The catalog entries keep the
/// names as repo paths; the download puts them under the model's own folder (the engine looks there too).
pub fn model_file(m: &local_plan::Model) -> PathBuf {
    in_models_dir(m, m.file)
}
fn in_models_dir(m: &local_plan::Model, name: &str) -> PathBuf {
    match m.folder {
        Some(f) => models_dir().join(f).join(name),
        None => models_dir().join(name),
    }
}
pub fn extra_file(m: &local_plan::Model) -> Option<PathBuf> {
    m.extra.map(|(name, _, _)| in_models_dir(m, name))
}
fn model_path(m: &local_plan::Model) -> PathBuf {
    model_file(m)
}
/// The folder that holds a model's files (Strata is given the folder and finds the shards in it).
pub fn model_dir(m: &local_plan::Model) -> PathBuf {
    model_file(m).parent().map(Path::to_path_buf).unwrap_or_else(models_dir)
}
/// The chat template inside the downloaded file of the catalog model with this server name (think.rs reads the
/// thinking levels it takes from it).
pub fn chat_template(api_name: &str) -> Option<String> {
    let m = local_plan::CATALOG.iter().find(|m| m.api_name == api_name)?;
    crate::think::gguf_template(&model_file(m))
}

/// The model's picture reader, if it has one: next to its files, where Strata looks for it too.
pub fn vision_path(m: &local_plan::Model) -> Option<PathBuf> {
    m.vision.as_ref().map(|(name, _, _)| model_dir(m).join(name))
}
pub fn vision_installed(m: &local_plan::Model) -> bool {
    m.vision.as_ref().is_some_and(|&(_, bytes, _)| vision_path(m).and_then(|p| p.metadata().ok()).is_some_and(|x| x.len() == bytes))
}
/// The setup wants pictures, the model can see, and its picture reader isn't downloaded yet.
fn vision_missing(m: &local_plan::Model, want: bool) -> bool {
    want && m.vision.is_some() && !vision_installed(m)
}
fn vision_bytes(m: &local_plan::Model) -> u64 {
    m.vision.as_ref().map(|&(_, b, _)| b).unwrap_or(0)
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
/// The model's files are here (whatever their version): enough to start it.
pub fn model_installed(m: &local_plan::Model) -> bool {
    let main = model_path(m).metadata().map(|x| x.len() == m.bytes).unwrap_or(false);
    let extra = m.extra.as_ref().map(|&(_, bytes, _)| {
        extra_file(m).and_then(|p| p.metadata().ok()).map(|x| x.len() == bytes).unwrap_or(false)
    }).unwrap_or(true);
    main && extra
}

/// Next to each downloaded file: the checksum it was verified against, so a file replaced upstream with one of the
/// same size (a new MTP head) is noticed.
fn stamp_path(p: &Path) -> PathBuf {
    p.with_file_name(format!("{}.sha256", p.file_name().unwrap().to_string_lossy()))
}

/// The checksum the file on disk has: its stamp, or for a copy from before stamps, the one it was downloaded against.
fn on_disk_sha(m: &local_plan::Model) -> String {
    std::fs::read_to_string(stamp_path(&model_path(m))).map(|s| s.trim().to_string())
        .unwrap_or_else(|_| m.old_sha256.unwrap_or(m.sha256).to_string())
}

/// Downloaded, but a newer version of its main file is out: it still runs, and Download fetches the new one.
pub fn model_outdated(m: &local_plan::Model) -> bool {
    model_installed(m) && on_disk_sha(m) != m.sha256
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

/// What Lumilite's own engines hold right now (MiB of graphics memory, MiB of memory): the running model's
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
    let here = downloaded_models();
    if let Some(opts) = p["options"].as_array_mut() {
        for o in opts {
            let m = local_plan::model(o["id"].as_str().unwrap_or("")).unwrap();
            // what its Delete button frees (0: nothing of it is here), and whether it is in use
            o["disk_gb"] = json!((disk_bytes(m, &root(), &here) as f64 / 1_073_741_824.0 * 10.0).ceil() / 10.0);
            o["in_use"] = json!(in_use(m.id));
            // ready to start only when both the model and this PC's server build are here
            // (and its picture reader, when "Let it see images" is on)
            let pictures = vision_missing(m, cfg.vision);
            o["installed"] = json!(model_installed(m) && !need_build && !pictures);
            o["only_vision"] = json!(model_installed(m) && !need_build && pictures);
            let total = (m.bytes + m.extra.as_ref().map(|&(_, b, _)| b).unwrap_or(0)) as f64;
            let extra = (if need_build { build_mb } else { 0 } as f64 + if pictures { vision_bytes(m) / 1_048_576 } else { 0 } as f64) / 1024.0;
            o["download_gb"] = json!(((if model_installed(m) { 0.0 } else { total / 1_073_741_824.0 } + extra) * 10.0).round() / 10.0);
            if m.vision.is_some() {
                o["vision_gb"] = json!((vision_bytes(m) as f64 / 1_073_741_824.0 * 10.0).round() / 10.0);
                o["vision_installed"] = json!(vision_installed(m));
            }
            if model_outdated(m) {
                o["update_gb"] = json!((m.bytes as f64 / 1_073_741_824.0 * 10.0).round() / 10.0);
            }
        }
    }
    p["build"] = json!({"kind": build, "installed": !need_build});
    p["strata"] = strata::info();
    p["status"] = status();
    p["install"] = install_status();
    p["warning"] = json!(WARNING.lock().unwrap().clone());
    p
}

// ---------------------------------------------------------------- deleting a downloaded model

/// Everything on disk that belongs to one model, under `data` (the llama folder): its files with their stamps, a
/// download that stopped halfway, their second names for Strata, and the folders Strata prepared from it. The prepared
/// copy is left out while another downloaded model (`others`) uses it. Files are named one by one, so anything else
/// the user keeps in the folder stays.
fn belongings(m: &local_plan::Model, data: &Path, others: &[&local_plan::Model]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let at = |name: &str| match m.folder {
        Some(f) => data.join("models").join(f).join(name),
        None => data.join("models").join(name),
    };
    let main = at(m.file);
    let mut files = vec![];
    let mut add = |p: PathBuf| {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if let Some(alias) = strata::alias_name(m, &name) {
            files.push(p.with_file_name(alias));
        }
        files.push(stamp_path(&p));
        files.push(p.with_file_name(format!("{name}.part")));
        files.push(p);
    };
    add(main.clone());
    if let Some((name, _, _)) = m.extra {
        add(at(name));
    }
    if let Some((name, _, _)) = m.vision {
        add(main.with_file_name(name));
    }
    let mut dirs = vec![];
    let (made, made_dirs) = strata::prepared_to_delete(m, data, others);
    files.extend(made);
    dirs.extend(made_dirs);
    (files.into_iter().filter(|p| p.is_file()).collect(), dirs.into_iter().filter(|p| p.is_dir()).collect())
}

fn downloaded_models() -> Vec<&'static local_plan::Model> {
    local_plan::CATALOG.iter().filter(|m| model_installed(m)).collect()
}

fn dir_bytes(d: &Path) -> u64 {
    std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| match e.metadata() {
        Ok(x) if x.is_dir() => dir_bytes(&e.path()),
        Ok(x) => x.len(),
        _ => 0,
    }).sum()
}

/// What deleting a model takes off the disk (a file's second name for Strata is the same bytes: counted once).
fn disk_bytes(m: &local_plan::Model, data: &Path, others: &[&local_plan::Model]) -> u64 {
    let (files, dirs) = belongings(m, data, others);
    let aliases: Vec<PathBuf> = files.iter().filter_map(|p| Some(p.with_file_name(strata::alias_name(m, &p.file_name()?.to_string_lossy())?))).collect();
    files.iter().filter(|p| !aliases.contains(p)).filter_map(|p| p.metadata().ok()).map(|x| x.len()).sum::<u64>()
        + dirs.iter().map(|d| dir_bytes(d)).sum::<u64>()
}

/// Running, starting, or about to be started again: its files are in use.
fn in_use(id: &str) -> bool {
    strata::running_model() == Some(id) || alive().is_some_and(|(_, m)| m == id)
        || RUN.lock().unwrap().as_ref().is_some_and(|r| r.retry_armed && r.model == id)
}

fn delete_files(m: &local_plan::Model, data: &Path, others: &[&local_plan::Model]) -> Result<(), String> {
    let (files, dirs) = belongings(m, data, others);
    for p in &files {
        std::fs::remove_file(p).map_err(|e| format!("Couldn't delete {}: {e}. Another program may be using it.", p.display()))?;
    }
    for d in &dirs {
        std::fs::remove_dir_all(d).map_err(|e| format!("Couldn't delete {}: {e}. Another program may be using it.", d.display()))?;
    }
    // its own folder goes too once nothing else is in it (remove_dir refuses a folder that isn't empty)
    let models = data.join("models");
    for p in files.iter().filter_map(|p| p.parent()).filter(|p| *p != models) {
        let _ = std::fs::remove_dir(p);
    }
    Ok(())
}

/// Delete a downloaded model from this PC, for good.
pub fn delete_model(id: &str) -> Result<(), String> {
    let m = local_plan::model(id).ok_or("That model isn't in the list.")?;
    if in_use(m.id) {
        return Err(format!("{} is running. Stop it first, then delete it.", m.name));
    }
    // held to the end, so a download can't start in the middle
    let job = JOB.lock().unwrap();
    if job["state"] == "running" && job["model"] == m.id {
        return Err(format!("{} is still downloading. Pause it first, then delete it.", m.name));
    }
    let others = downloaded_models();
    let bytes = disk_bytes(m, &root(), &others);
    if bytes == 0 {
        return Err(format!("{} isn't on this PC.", m.name));
    }
    delete_files(m, &root(), &others)?;
    log(&format!("deleted {} ({:.1} GB)", m.id, bytes as f64 / 1_073_741_824.0));
    Ok(())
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
    let _ = std::fs::create_dir_all(root());
    log_to(&root().join("setup.log"), line);
}
fn log_to(file: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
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
    let pictures = vision_missing(m, local_plan::Config::from_settings(&settings::load()).vision);
    let free = paths::free_bytes(&paths::components_dir());
    let need: u64 = if pictures { vision_bytes(m) } else { 0 } + if model_outdated(m) { m.bytes } else if model_installed(m) { 0 } else { m.bytes + m.extra.as_ref().map(|&(_, b, _)| b).unwrap_or(0) } + if need_build { assets(&build).iter().map(|a| a.bytes * 2).sum() } else { 0 };
    if free > 0 && free < need + 1_073_741_824 {
        return Err(format!("This needs about {:.1} GB of free disk space on the drive that holds voice and models, and it has {:.1} GB. Free some space or choose another folder in Settings -> Storage.",
                           (need + 1_073_741_824) as f64 / 1_073_741_824.0, free as f64 / 1_073_741_824.0));
    }
    CANCEL.store(false, Ordering::Relaxed);
    let mut steps = vec![];
    if need_build {
        steps.push(json!({"id": "server", "label": "The model server (llama.cpp)", "done": 0, "total": assets(&build).iter().map(|a| a.bytes).sum::<u64>()}));
    }
    steps.push(json!({"id": "model", "label": m.name, "done": if model_installed(m) && !model_outdated(m) { m.bytes + m.extra.as_ref().map(|&(_, b, _)| b).unwrap_or(0) } else { 0 }, "total": m.bytes + m.extra.as_ref().map(|&(_, b, _)| b).unwrap_or(0)}));
    if pictures {
        steps.push(json!({"id": "vision", "label": "Its picture reader", "done": 0, "total": vision_bytes(m)}));
    }
    *JOB.lock().unwrap() = json!({"state": "running", "model": m.id, "steps": steps, "error": ""});
    let id = m.id;
    std::thread::spawn(move || {
        let r = run_install(id, &build, need_build, pictures);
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

fn run_install(id: &str, build: &str, need_build: bool, pictures: bool) -> Result<(), String> {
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
            zip::unzip_into(&dl.join(a.name), &bin_dir()).map_err(|e| format!("couldn't unpack {}: {e}", a.name))?;
        }
        if !exe().is_file() {
            return Err("the server build unpacked without llama-server.exe".into());
        }
        std::fs::write(bin_dir().join(".build"), format!("{build} {TAG}")).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&dl);
        log(&format!("server build {build} {TAG} installed"));
    }
    if model_outdated(m) {
        // same size as the new file, so fetch() would take it for done: the old copy goes (it is replaced by the
        // download; the running model, if any, keeps its handle until it is restarted)
        if RUN.lock().unwrap().as_ref().is_some_and(|r| r.model == m.id) {
            return Err(format!("Stop {} first: its file is the one being replaced.", m.name));
        }
        log(&format!("{} was updated upstream: downloading the new version", m.file));
        std::fs::remove_file(model_path(m)).map_err(|e| format!("couldn't replace the old {}: {e}", m.file))?;
        let _ = std::fs::remove_file(stamp_path(&model_path(m)));
    }
    if !model_installed(m) {
        log(&format!("downloading {}", m.file));
        let url = format!("https://huggingface.co/{}/resolve/main/{}", m.repo, m.file);
        let info = FileInfo { name: m.file.into(), size: m.bytes, sha256: Some(m.sha256.into()) };
        model_fetch::fetch(&url, &model_path(m), &info, &|n| set_done("model", n), &|l| log(l), &CANCEL)?;
        let _ = std::fs::write(stamp_path(&model_path(m)), m.sha256);
        log(&format!("{} downloaded", m.file));
        if let Some((name, bytes, sha)) = m.extra {
            log(&format!("downloading {name}"));
            let url = format!("https://huggingface.co/{}/resolve/main/{}", m.repo, name);
            let info = FileInfo { name: name.into(), size: bytes, sha256: Some(sha.into()) };
            model_fetch::fetch(&url, &extra_file(m).unwrap(), &info, &|n| set_done("model", m.bytes + n), &|l| log(l), &CANCEL)?;
            log(&format!("{name} downloaded"));
        }
    }
    if let (true, Some((name, bytes, sha))) = (pictures, m.vision) {
        log(&format!("downloading {name}"));
        let url = format!("https://huggingface.co/{}/resolve/main/{}", m.vision_repo.unwrap_or(m.repo), name);
        let info = FileInfo { name: name.into(), size: bytes, sha256: Some(sha.into()) };
        let path = vision_path(m).unwrap();
        model_fetch::fetch(&url, &path, &info, &|n| set_done("vision", n), &|l| log(l), &CANCEL)?;
        let _ = std::fs::write(stamp_path(&path), sha);
        log(&format!("{name} downloaded"));
    }
    Ok(())
}

// ---------------------------------------------------------------- running it
//
// Model loading (Settings -> This PC, local.chat.load). By default llama-server memory-maps the model file, and on
// Windows the mapped pages stay in its working set even when every layer has been copied to the card: a 5.6 GB
// model held ~5.9 GB of memory for nothing (RTX 3060 Ti, Bonsai 27B). "-lm none" (--load-mode, this build's --no-mmap)
// reads the file instead and lets it go once it's on the card: 0.8 GB, same graphics memory, same speed. The costs:
// it commits the model's full size, so a PC with a small or no page file can fail to start it; a cold start reads
// the whole file; and layers kept on the processor become fixed memory the OS can't drop. Hence:
//   auto     "-lm none" when every layer is on the card, memory-mapped otherwise; if a "-lm none" start stops or
//            never gets healthy, it is started again memory-mapped, once, with a note for the user
//   low_ram  always "-lm none"; a failure is shown as it is
//   mmap     never (the old behaviour)
// The flag only goes to builds whose --help mentions --load-mode.
struct Running {
    child: Child,
    port: u16,
    model: &'static str,
    vram: f64,
    ram: f64,
    /// Started with "-lm none" on Auto and not seen healthy yet: if it stops, the watcher starts it again
    /// memory-mapped, so until then status() says "starting" rather than "failed".
    retry_armed: bool,
    /// Started with "-lm none" (a failure then says so).
    no_mmap: bool,
    /// Started with its picture reader (--mmproj): images go to it directly.
    vision: bool,
}
static RUN: Mutex<Option<Running>> = Mutex::new(None);
static WARNING: Mutex<String> = Mutex::new(String::new());
/// Something the user should know about the running model (it fell back to memory-mapped loading).
static NOTE: Mutex<String> = Mutex::new(String::new());
/// Bumped on every start and stop (under RUN's lock), so a watcher from an earlier start leaves a newer one alone.
static GEN: AtomicU64 = AtomicU64::new(0);
/// How long a "-lm none" start may take to get healthy before Auto gives up on it. Reading 6 GB from a slow disk
/// takes a minute or two; past this something is wrong.
const LOW_RAM_TIMEOUT: Duration = Duration::from_secs(240);

/// Whether every layer goes to the card in this setup.
pub fn all_on_gpu(m: &local_plan::Model, cfg: &Config) -> bool {
    match cfg.device.as_str() {
        "cpu" => false,
        "split" => cfg.offload.min(m.units) == 0,
        _ => true,
    }
}

/// Whether to load the model without memory-mapping it ("-lm none"), for a model-loading setting, whether every
/// layer is on the card, and whether the server build knows the flag. Never for a model with an engram table:
/// lazy-loading it depends on memory-mapping.
pub fn no_mmap(m: &local_plan::Model, load: &str, all_on_gpu: bool, supported: bool) -> bool {
    m.extra.is_none()
        && supported
        && match load {
            "low_ram" => true,
            "mmap" => false,
            _ => all_on_gpu,
        }
}

/// Whether a failed "-lm none" start is tried again memory-mapped: only on Auto (Low RAM shows the error).
fn falls_back(load: &str, no_mmap: bool) -> bool {
    no_mmap && load == "auto"
}

/// Whether a llama-server knows --load-mode, from its --help; asked once per binary (path, size and date).
pub fn supports_load_mode(exe: &Path) -> bool {
    type Key = (PathBuf, u64, Option<std::time::SystemTime>);
    static SEEN: LazyLock<Mutex<HashMap<Key, bool>>> = LazyLock::new(Default::default);
    let meta = exe.metadata().ok();
    let key = (exe.to_path_buf(), meta.as_ref().map(|m| m.len()).unwrap_or(0), meta.and_then(|m| m.modified().ok()));
    if let Some(&yes) = SEEN.lock().unwrap().get(&key) {
        return yes;
    }
    let mut c = sys::command(exe);
    c.arg("--help");
    if let Some(d) = exe.parent() {
        c.current_dir(d);
    }
    let yes = sys::run_capture(c, Duration::from_secs(30))
        .map(|o| o.stdout.contains("--load-mode") || o.stderr.contains("--load-mode"))
        .unwrap_or(false);
    SEEN.lock().unwrap().insert(key, yes);
    yes
}

/// The pinned build has --load-mode; any other binary is asked.
fn load_mode_ok(bin: &Path) -> bool {
    (bin == exe() && installed_build().ends_with(TAG)) || supports_load_mode(bin)
}

/// Everything needed to start the server, and to start it again without "-lm none".
struct Launch {
    exe: PathBuf,
    model: &'static local_plan::Model,
    model_file: PathBuf,
    cfg: Config,
    port: u16,
    server_log: PathBuf,
    setup_log: PathBuf,
    /// The picture reader to load, and whether it goes on the card (only on large ones: local_plan::vision_on_gpu).
    vision: Option<PathBuf>,
    vision_gpu: bool,
}

/// Start the server process; `append` keeps the earlier attempt's output in the log.
fn spawn(l: &Launch, no_mmap: bool, append: bool) -> Result<Child, String> {
    let logf = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&l.server_log).map_err(|e| e.to_string())?;
    let mut c = sys::command(&l.exe);
    if let Some(d) = l.exe.parent() {
        c.current_dir(d);
    }
    c.arg("-m")
        .arg(&l.model_file)
        .args(["--host", "127.0.0.1", "--port", &l.port.to_string()])
        .args(args(l.model, &l.cfg, no_mmap))
        .args(vision_args(l))
        .stdin(Stdio::null())
        .stdout(Stdio::from(logf.try_clone().map_err(|e| e.to_string())?))
        .stderr(Stdio::from(logf));
    let child = c.spawn().map_err(|e| format!("The model server wouldn't start ({e})."))?;
    sys::end_with_app(&child);
    log_to(&l.setup_log, &format!("started {} on port {}: {} {}", l.model.id, l.port, args(l.model, &l.cfg, no_mmap).join(" "), vision_args(l).join(" ")));
    Ok(child)
}

/// The picture reader's arguments: the projector, kept on the processor unless the card is large.
fn vision_args(l: &Launch) -> Vec<String> {
    let Some(p) = &l.vision else { return vec![] };
    let mut a = vec!["--mmproj".to_string(), p.display().to_string()];
    if !l.vision_gpu {
        a.push("--no-mmproj-offload".into());
    }
    a
}

const FELL_BACK: &str = "Loading the model the low-RAM way didn't work on this PC, so it was started memory-mapped instead \
    (it holds a few GB more memory). A larger Windows page file usually fixes this; or set Model loading to Memory-mapped.";

/// After an Auto start with "-lm none": wait until the server is healthy. If it stops first, or isn't healthy within
/// `timeout`, start it again memory-mapped, once, and leave a note for the user.
fn watch_low_ram(generation: u64, l: Launch, healthy: impl Fn(u16) -> bool, timeout: Duration) {
    let current = || GEN.load(Ordering::SeqCst) == generation;
    let t0 = Instant::now();
    let reason = loop {
        std::thread::sleep(Duration::from_millis(250));
        {
            let mut g = RUN.lock().unwrap();
            let Some(r) = g.as_mut().filter(|_| current()) else { return };
            match r.child.try_wait() {
                Ok(Some(st)) => break format!("it stopped ({st})"),
                Err(e) => break format!("it couldn't be checked ({e})"),
                Ok(None) => {}
            }
        }
        if healthy(l.port) {
            if let Some(r) = RUN.lock().unwrap().as_mut().filter(|_| current()) {
                r.retry_armed = false;
            }
            return;
        }
        if t0.elapsed() > timeout {
            break format!("it wasn't ready after {} s", timeout.as_secs());
        }
    };
    let mut g = RUN.lock().unwrap();
    let Some(r) = g.as_mut().filter(|_| current()) else { return };
    sys::kill_tree(&mut r.child);
    let _ = r.child.wait();
    r.retry_armed = false;
    log_to(&l.setup_log, &format!("loading without memory-mapping (-lm none) failed: {reason}. {} Starting it again memory-mapped.",
                                  log_tail(&l.server_log, 3)));
    match spawn(&l, false, true) {
        Ok(child) => {
            r.child = child;
            r.no_mmap = false;
            *NOTE.lock().unwrap() = FELL_BACK.into();
        }
        Err(e) => log_to(&l.setup_log, &format!("starting it again memory-mapped failed too: {e}")),
    }
}

fn healthy(port: u16) -> bool {
    net::get(Profile::Normal, &format!("http://127.0.0.1:{port}/health"), &[]).map(|r| net::status(&r) == 200).unwrap_or(false)
}

/// llama-server's arguments for a setup (without the model path and port).
pub fn args(m: &local_plan::Model, cfg: &Config, no_mmap: bool) -> Vec<String> {
    let mut a: Vec<String> = vec![];
    let mut push = |xs: &[&str]| a.extend(xs.iter().map(|s| s.to_string()));
    push(&["-c", &cfg.ctx.to_string(), "-ctk", &cfg.cache, "-ctv", &cfg.cache, "-np", "1", "--jinja", "--alias", m.api_name]);
    push(&["--temp", &m.temp.to_string(), "--top-p", &m.top_p.to_string(), "--top-k", &m.top_k.to_string(), "--min-p", "0",
           "--presence-penalty", &m.presence.to_string()]);
    push(m.overrides);
    if let Some(n) = mtp_drafts(m, cfg) {
        push(&["--spec-type", "draft-mtp", "--spec-draft-n-max", &n.to_string()]);
    }
    match cfg.device.as_str() {
        "cpu" => push(&["--device", "none", "-ngl", "0"]),
        // The MTP head is one more expert layer after the last: with every other layer's experts in memory, its go
        // too (392 MiB less on the card, the same speed).
        "split" if m.moe => {
            let all = cfg.offload >= m.units && mtp_drafts(m, cfg).is_some();
            push(&["-fa", "on", "-ngl", "999", "--n-cpu-moe", &if all { m.units + 1 } else { cfg.offload.min(m.units) }.to_string()])
        }
        "split" => push(&["-fa", "on", "-ngl", &(m.units - cfg.offload.min(m.units)).to_string()]),
        _ => push(&["-fa", "on", "-ngl", "999"]),
    }
    if no_mmap {
        push(&["-lm", "none"]);
    }
    a
}

/// How many tokens the model's MTP head drafts ahead, if it has one and runs on the card (on the processor the
/// checking pass costs about what it saves). Two measured best on an RTX 3060 Ti with Qwen4's experts in memory:
/// 30.6 tokens/s against 29.6 with one and 29.5 with three; Unsloth found two best on cards that hold it all.
/// LUMINITE_NO_MTP switches it off, for comparing.
const MTP_DRAFTS: u32 = 2;
pub fn mtp_drafts(m: &local_plan::Model, cfg: &Config) -> Option<u32> {
    if m.mtp_mib <= 0.0 || cfg.device == "cpu" || std::env::var_os("LUMINITE_NO_MTP").is_some() {
        return None;
    }
    Some(MTP_DRAFTS)
}

/// Start the configured model (stopping one that is running). Returns at once; it loads in the background.
pub fn start(cfg: &Config) -> Result<(), String> {
    let m = local_plan::model(&cfg.model).ok_or("Choose a model first.")?;
    if vision_missing(m, cfg.vision) {
        return Err(format!("{}'s picture reader isn't downloaded yet. Press \"Download\" first, or turn off \"Let it see images\".", m.name));
    }
    let pictures = cfg.vision && m.vision.is_some();
    // Strata, when it is the chosen engine for this model: it measures and places the model itself
    if strata::wanted(&settings::load(), m.id) {
        stop_llama();
        NOTE.lock().unwrap().clear();
        WARNING.lock().unwrap().clear();
        let on_gpu = local_plan::vision_on_gpu(hardware().0.vram_total);
        return strata::start(m.id, cfg.ctx, pictures.then_some(if on_gpu { "gpu" } else { "cpu" }));
    }
    let bin = server_exe();
    if !bin.is_file() || !model_installed(m) {
        return Err(format!("{} isn't downloaded yet. Press \"Download\" first.", m.name));
    }
    stop();
    NOTE.lock().unwrap().clear();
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
    let mut cost = local_plan::chat_cost(m, device, cfg.ctx, &cfg.cache, cfg.offload);
    let vision_gpu = device != "cpu" && local_plan::vision_on_gpu(hw.vram_total);
    if pictures {
        if vision_gpu { cost.vram += local_plan::VISION_MIB } else { cost.ram += local_plan::VISION_MIB }
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())?;
    let supported = load_mode_ok(&bin);
    if cfg.load != "mmap" && !supported {
        log(&format!("{} doesn't know --load-mode: loading memory-mapped", bin.display()));
    }
    let low = no_mmap(m, &cfg.load, all_on_gpu(m, &cfg), supported);
    let _ = std::fs::create_dir_all(root());
    let l = Launch { exe: bin, model: m, model_file: model_path(m), cfg: cfg.clone(), port,
                     server_log: root().join("server.log"), setup_log: root().join("setup.log"),
                     vision: if pictures { vision_path(m) } else { None }, vision_gpu };
    let retry_armed = falls_back(&cfg.load, low);
    let generation = launch(&l, low, retry_armed, cost.vram, cost.ram)?;
    WARNING.lock().unwrap().clear();
    if retry_armed {
        std::thread::spawn(move || watch_low_ram(generation, l, healthy, LOW_RAM_TIMEOUT));
    }
    Ok(())
}

/// Spawn and record the server; returns its generation for watch_low_ram.
fn launch(l: &Launch, low: bool, retry_armed: bool, vram: f64, ram: f64) -> Result<u64, String> {
    let child = spawn(l, low, false)?;
    let mut g = RUN.lock().unwrap();
    *g = Some(Running { child, port: l.port, model: l.model.id, vram, ram, retry_armed, no_mmap: low, vision: l.vision.is_some() });
    Ok(GEN.fetch_add(1, Ordering::SeqCst) + 1)
}

/// Stop whichever engine runs the model (llama-server or Strata).
pub fn stop() {
    stop_llama();
    strata::stop();
}

fn stop_llama() {
    let mut g = RUN.lock().unwrap();
    GEN.fetch_add(1, Ordering::SeqCst);
    if let Some(mut r) = g.take() {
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

fn log_tail(file: &Path, n: usize) -> String {
    let t = std::fs::read_to_string(file).unwrap_or_default();
    let lines: Vec<&str> = t.lines().filter(|l| l.contains(" E ") || l.to_lowercase().contains("error") || l.contains("failed")).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.trim().chars().take(200).collect::<String>()).collect::<Vec<_>>().join(" | ")
}

pub fn status() -> Value {
    if strata::engaged() {
        return strata::status();
    }
    let note = NOTE.lock().unwrap().clone();
    let name = |id: &str| local_plan::model(id).map(|m| m.name).unwrap_or("");
    let Some((port, model)) = alive() else {
        let run = RUN.lock().unwrap();
        return match run.as_ref() {
            // about to be started again memory-mapped (watch_low_ram)
            Some(r) if r.retry_armed => json!({"state": "starting", "port": r.port, "model": r.model, "name": name(r.model), "note": note}),
            Some(r) => {
                let hint = if r.no_mmap {
                    " It was loaded with Model loading set to Low RAM, which needs a Windows page file at least as large as the model: enlarge the page file, or choose Auto or Memory-mapped."
                } else {
                    ""
                };
                json!({"state": "failed", "error": format!("The model server stopped. {}{hint}", log_tail(&root().join("server.log"), 3)), "note": note})
            }
            None => json!({"state": "stopped"}),
        };
    };
    let vision = RUN.lock().unwrap().as_ref().is_some_and(|r| r.vision);
    json!({"state": if healthy(port) { "ready" } else { "starting" }, "port": port, "model": model, "name": name(model), "note": note, "vision": vision})
}

/// Whether the model running here was started with its picture reader, so images can go to it directly (vision.rs).
pub fn sees() -> bool {
    if strata::engaged() {
        return strata::sees();
    }
    alive().is_some() && RUN.lock().unwrap().as_ref().is_some_and(|r| r.vision)
}

/// The address and model name for llm.rs (provider kind "local"), whether or not it has finished loading.
pub fn endpoint() -> Option<(String, String)> {
    if let Some(e) = strata::endpoint() {
        return Some(e);
    }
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
        // A cloud brain loads nothing here, even if a model is still named in the setup.
        let wanted = if cfg.local_chat {
            local_plan::model(&cfg.model).filter(|m| model_installed(m) && (server_exe().is_file() || strata::wanted(&st, m.id)))
        } else {
            None
        };
        if wanted.is_some_and(|m| strata::wanted(&st, m.id)) {
            // Strata: one still serving from the last session is used as it is; otherwise it is started when downloaded
            if !strata::adopt() && strata::installed() {
                if let Err(e) = start(&cfg) {
                    *WARNING.lock().unwrap() = e;
                } else {
                    wait_ready(Duration::from_secs(1800));
                }
            }
        } else if let Some(m) = wanted {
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
        match settings::s(&st, &["voice", "engine"]) {
            "chatterbox" => voice::warm_up(),
            "zonos3" => crate::zonos::warm_up(),
            _ => {}
        }
    });
}

pub fn shutdown() {
    cancel_install();
    // Strata is its own background server and can outlive the app (the next launch adopts it); llama-server
    // is tied to the app by a job object and always ends with it
    if settings::b(&settings::load(), &["local", "stop_on_exit"], true) {
        strata::shutdown();
    } else {
        sys::log("local model: leaving Strata running (Settings -> This PC)");
    }
    stop_llama();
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
        let cfg = |device: &str, off: u32| Config { model: "".into(), device: device.into(), ctx: 16384, cache: "q4_0".into(), offload: off,
                                                     speech: "cpu".into(), margin: 400.0, load: "auto".into(), local_chat: true, local_speech: true, vision: false };
        let a = args(bonsai, &cfg("gpu", 0), false).join(" ");
        assert!(a.contains("-ngl 999") && a.contains("-c 16384") && a.contains("-ctk q4_0") && a.contains("-np 1") && a.contains("--min-p 0"));
        assert!(!a.contains("-lm"));
        assert!(args(qwen, &cfg("split", 36), false).join(" ").contains("--n-cpu-moe 36"));
        assert!(args(bonsai, &cfg("split", 4), false).join(" ").contains("-ngl 60"));
        assert!(args(bonsai, &cfg("cpu", 0), false).join(" ").contains("--device none"));
        assert!(args(bonsai, &cfg("gpu", 0), false).join(" ").contains(bonsai.api_name));
        assert!(args(bonsai, &cfg("gpu", 0), true).join(" ").ends_with("-ngl 999 -lm none"));
        // the pinned Prism build needs the qwen4 pre-tokenizer pointed at qwen35 rules
        let q4 = local_plan::model("qwen4-35b-a3b").unwrap();
        let a = args(q4, &cfg("split", 30), false).join(" ");
        assert!(a.contains("--override-kv tokenizer.ggml.pre=str:qwen35"), "{}", a);
        assert!(!args(bonsai, &cfg("gpu", 0), false).join(" ").contains("override-kv"));
        // Qwen4 drafts with its MTP head on the card; none on the processor
        assert!(a.contains(&format!("--spec-type draft-mtp --spec-draft-n-max {MTP_DRAFTS}")), "{}", a);
        assert!(a.contains("--n-cpu-moe 30"), "{}", a);
        assert!(args(q4, &cfg("gpu", 0), false).join(" ").contains("--spec-type draft-mtp"));
        // every expert layer in memory: the MTP head's experts too
        assert!(args(q4, &cfg("split", 40), false).join(" ").contains("--n-cpu-moe 41"));
        assert!(args(q4, &cfg("split", 99), false).join(" ").contains("--n-cpu-moe 41"));
        assert!(!args(q4, &cfg("cpu", 0), false).join(" ").contains("--spec-type"));
        assert!(!args(bonsai, &cfg("gpu", 0), false).join(" ").contains("--spec-type"));
    }

    #[test]
    fn model_loading_flag() {
        let bonsai = local_plan::model("bonsai25-27b").unwrap();
        let qwen = local_plan::model("qwen36-35b-a3b").unwrap();
        let cfg = |device: &str, off: u32, load: &str| Config { model: "".into(), device: device.into(), ctx: 4096, cache: "q4_0".into(), offload: off,
                                                                 speech: "cpu".into(), margin: 400.0, load: load.into(), local_chat: true, local_speech: true, vision: false };
        // every setting x full / partial / no offload x a build that knows --load-mode or not
        let setups = [(bonsai, "gpu", 0, true), (bonsai, "split", 0, true), (qwen, "split", 0, true),
                      (bonsai, "split", 4, false), (qwen, "split", 36, false), (bonsai, "cpu", 0, false)];
        for (m, dev, off, full) in setups {
            for load in ["auto", "low_ram", "mmap"] {
                for supported in [true, false] {
                    let c = cfg(dev, off, load);
                    assert_eq!(all_on_gpu(m, &c), full, "{} {dev} {off}", m.id);
                    let low = no_mmap(m, load, all_on_gpu(m, &c), supported);
                    let want = supported && (load == "low_ram" || (load == "auto" && full));
                    assert_eq!(low, want, "{} {dev} {off} {load} {supported}", m.id);
                    let a = args(m, &c, low);
                    let has = a.windows(2).any(|w| w[0] == "-lm" && w[1] == "none");
                    assert_eq!(has, want, "{} {dev} {off} {load} {supported}: {}", m.id, a.join(" "));
                    assert_eq!(falls_back(load, low), want && load == "auto");
                }
            }
        }
        // a saved file from before the setting means Auto
        assert_eq!(Config::from_settings(&json!({"local": {"chat": {"device": "gpu"}}})).load, "auto");
    }

    /// A fake llama-server (a batch file) in a fresh folder. `with_lm`: what it does when given "-lm none":
    /// "exit" stops at once, "hang" never gets ready, "ok" works. `help` is what --help prints. Once it's "ready" it
    /// writes a file named ready next to itself, which the tests use as /health.
    #[cfg(windows)]
    fn fake_server(name: &str, with_lm: &str, help: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumilite-fake-llama-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let on_lm = match with_lm {
            "exit" => "echo error: failed to allocate the model buffer & exit /b 1",
            "hang" => "ping -n 120 127.0.0.1 >nul & exit /b 0",
            _ => "echo ok> \"%~dp0ready\" & ping -n 120 127.0.0.1 >nul & exit /b 0",
        };
        let bat = format!("@echo off\r\nif \"%~1\"==\"--help\" (echo {help}& exit /b 0)\r\necho %* | findstr /C:\"-lm none\" >nul && ({on_lm})\r\n\
                           echo ok> \"%~dp0ready\"\r\nping -n 120 127.0.0.1 >nul\r\n");
        let exe = dir.join("llama-server.bat");
        std::fs::write(&exe, bat).unwrap();
        exe
    }

    #[test]
    fn picture_reader_arguments() {
        let mut l = fake_launch(Path::new(r"C:\x\llama-server.exe"));
        assert!(vision_args(&l).is_empty());
        l.vision = Some(PathBuf::from(r"C:\m\mmproj-BF16.gguf"));
        assert_eq!(vision_args(&l), ["--mmproj", r"C:\m\mmproj-BF16.gguf", "--no-mmproj-offload"]);
        l.vision_gpu = true;
        assert_eq!(vision_args(&l), ["--mmproj", r"C:\m\mmproj-BF16.gguf"]);
        // the reader sits next to the model's files, where Strata looks for it too
        let q4 = local_plan::model("qwen4-35b-a3b").unwrap();
        assert_eq!(vision_path(q4).unwrap(), model_dir(q4).join("mmproj-BF16.gguf"));
        assert!(vision_path(local_plan::model("bonsai25-27b").unwrap()).is_none());
        assert!(!vision_missing(q4, false));
    }

    fn fake_launch(exe: &Path) -> Launch {
        let dir = exe.parent().unwrap();
        let m = local_plan::model("bonsai25-27b").unwrap();
        let cfg = Config { model: m.id.into(), device: "gpu".into(), ctx: 4096, cache: "q4_0".into(), offload: 0, speech: "cpu".into(),
                           margin: 400.0, load: "auto".into(), local_chat: true, local_speech: true, vision: false };
        Launch { exe: exe.into(), model: m, model_file: dir.join("model.gguf"), cfg, port: 1,
                 server_log: dir.join("server.log"), setup_log: dir.join("setup.log"), vision: None, vision_gpu: false }
    }

    #[cfg(windows)]
    #[test]
    fn load_mode_support_from_help() {
        let new = fake_server("help-new", "ok", "-lm, --load-mode MODE   how to load the model");
        let old = fake_server("help-old", "ok", "--no-mmap   do not memory-map model");
        assert!(supports_load_mode(&new));
        assert!(!supports_load_mode(&old));
        // cached: the answer stays even if the file can't be run any more (same path, size and date)
        let meta = std::fs::metadata(&new).unwrap();
        assert!(supports_load_mode(&new) && meta.len() > 0);
        assert!(!supports_load_mode(Path::new("C:\\nowhere\\llama-server.exe")));
    }

    /// The whole fallback path with fake servers. One test, because it uses the one RUN slot.
    #[cfg(windows)]
    #[test]
    fn low_ram_falls_back_once() {
        let started = |l: &Launch| std::fs::read_to_string(&l.setup_log).unwrap_or_default().lines().filter(|x| x.contains("started ")).map(String::from).collect::<Vec<_>>();
        let ready = |l: &Launch| { let f = l.exe.parent().unwrap().join("ready"); move |_: u16| f.exists() };

        // exits at once with -lm none: started again without it, once, with the note
        for (case, timeout) in [("exit", 20), ("hang", 2)] {
            NOTE.lock().unwrap().clear();
            let l = fake_launch(&fake_server(case, case, "--load-mode"));
            let generation = launch(&l, true, true, 0.0, 0.0).unwrap();
            let h = ready(&l);
            let t0 = Instant::now();
            watch_low_ram(generation, fake_launch(&l.exe), h, Duration::from_secs(timeout));
            assert!(t0.elapsed() < Duration::from_secs(timeout + 10), "{case}");
            let s = started(&l);
            assert_eq!(s.len(), 2, "{case}: {s:?}");
            assert!(s[0].contains("-lm none") && !s[1].contains("-lm none"), "{case}: {s:?}");
            let log = std::fs::read_to_string(&l.setup_log).unwrap();
            assert!(log.contains("(-lm none) failed: ") && log.contains(if case == "exit" { "it stopped" } else { "wasn't ready after 2 s" }), "{log}");
            assert_eq!(*NOTE.lock().unwrap(), FELL_BACK);
            {
                let mut g = RUN.lock().unwrap();
                let r = g.as_mut().unwrap();
                assert!(!r.retry_armed && !r.no_mmap);
                assert!(r.child.try_wait().unwrap().is_none(), "{case}: the memory-mapped one runs");
            }
            // the server log keeps both attempts
            if case == "exit" {
                assert!(std::fs::read_to_string(&l.server_log).unwrap().contains("failed to allocate"));
            }
            stop_llama();
        }

        // works with -lm none: nothing restarted, no note
        NOTE.lock().unwrap().clear();
        let l = fake_launch(&fake_server("fine", "ok", "--load-mode"));
        let generation = launch(&l, true, true, 0.0, 0.0).unwrap();
        watch_low_ram(generation, fake_launch(&l.exe), ready(&l), Duration::from_secs(20));
        assert_eq!(started(&l).len(), 1);
        assert!(NOTE.lock().unwrap().is_empty());
        assert!(RUN.lock().unwrap().as_ref().is_some_and(|r| r.no_mmap && !r.retry_armed));
        stop_llama();

        // the memory-mapped retry fails too: no third try
        let exe = fake_server("both", "exit", "--load-mode");
        std::fs::write(&exe, "@echo off\r\nexit /b 1\r\n").unwrap();
        let l = fake_launch(&exe);
        let generation = launch(&l, true, true, 0.0, 0.0).unwrap();
        watch_low_ram(generation, fake_launch(&l.exe), ready(&l), Duration::from_secs(20));
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(started(&l).len(), 2);
        assert!(RUN.lock().unwrap().as_ref().is_some_and(|r| !r.retry_armed), "status says failed, not starting");

        // a stop while it loads: the watcher leaves it alone
        let l = fake_launch(&fake_server("stopped", "hang", "--load-mode"));
        let generation = launch(&l, true, true, 0.0, 0.0).unwrap();
        stop_llama();
        watch_low_ram(generation, fake_launch(&l.exe), ready(&l), Duration::from_secs(1));
        assert_eq!(started(&l).len(), 1);
        assert!(RUN.lock().unwrap().is_none());
    }

    #[cfg(feature = "lumi")] // needs two models that share a prepared copy
    #[test]
    fn deleting_a_model_takes_its_files_and_nothing_else() {
        let d = std::env::temp_dir().join(format!("ln-delete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |p: &str| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"1234").unwrap();
            p
        };
        let (q5, unc, bonsai) = (local_plan::model("qwen4-35b-a3b-q5km").unwrap(), local_plan::model("qwen4-35b-a3b-uncensored-q5kxl").unwrap(), local_plan::model("bonsai25-27b").unwrap());
        let main = put("models/UD-Q5_K_M/Qwen4-35B-A3B-UD-Q5_K_M-00001-of-00002.gguf");
        std::fs::hard_link(&main, main.with_file_name("Qwen4-35B-A3B-UD-Q5_K_XL-00001-of-00002.gguf")).unwrap();
        put("models/UD-Q5_K_M/Qwen4-35B-A3B-UD-Q5_K_M-00001-of-00002.gguf.sha256");
        put("models/UD-Q5_K_M/Qwen4-35B-A3B-UD-Q5_K_M-00002-of-00002.gguf.part");
        put("models/UD-Q5_K_M/mmproj-BF16.gguf");
        let notes = put("models/UD-Q5_K_M/my notes.txt");
        let prepared = put("models/qwen4-35b-a3b/prepared/UD-Q5_K_XL/trunk.gguf");
        let pack = put("packs/qwen4-35b-a3b-ud-q5_k_xl/dense.bin");
        let other = put("models/Qwen4-35B-A3B-Uncensored-UD-Q5_K_XL/qwen4-35b-a3b-UD-Q5_K_XL-00001-of-00002.gguf");
        let others_own = put("models/qwen4-35b-a3b/prepared/UD-Q5_K_XL/qwen4-35b-a3b-custom-qwen4-35b-a3b-uncensored-q5-k-xl/trunk.gguf");
        let flat = put("models/Ternary-Bonsai-2.5-27B-PTQ1_0.gguf");

        // the other Q5 model is here too: its prepared copy, inside this one's folder, stays; the second name isn't
        // counted twice
        assert_eq!(disk_bytes(q5, &d, &[q5, unc]), 4 * 6);
        delete_files(q5, &d, &[q5, unc]).unwrap();
        assert!(!main.exists() && !main.with_file_name("Qwen4-35B-A3B-UD-Q5_K_XL-00001-of-00002.gguf").exists() && !pack.exists());
        assert!(notes.is_file(), "a file that isn't the model's stays, and so does its folder");
        assert_eq!(std::fs::read_dir(notes.parent().unwrap()).unwrap().count(), 1);
        assert!(!prepared.exists() && others_own.is_file() && other.is_file() && flat.is_file());
        assert_eq!(disk_bytes(q5, &d, &[unc]), 0);

        // a copy of it that an earlier Strata left in the size's folder goes too, and so does its own empty folder
        let earlier = put("models/qwen4-35b-a3b/prepared/UD-Q5_K_XL/trunk40-UD-Q5_K_XL.gguf");
        std::fs::write(earlier.with_file_name("trunk40-UD-Q5_K_XL.gguf.prepared.json"), json!({"source": {"size": unc.bytes, "digest": "d"}}).to_string()).unwrap();
        delete_files(unc, &d, &[unc]).unwrap();
        assert!(!others_own.exists() && !earlier.exists() && !other.parent().unwrap().exists());

        // a model straight in the models folder: the folder itself stays
        delete_files(bonsai, &d, &[bonsai]).unwrap();
        assert!(!flat.exists() && d.join("models").is_dir());
        let _ = std::fs::remove_dir_all(&d);
        assert!(delete_model("no-such-model").is_err());
    }

    #[test]
    fn a_flat_repo_gets_its_own_folder() {
        #[cfg(feature = "lumi")]
        {
            let m = local_plan::model("qwen4-35b-a3b-uncensored-q5kxl").unwrap();
            let dir = models_dir().join("Qwen4-35B-A3B-Uncensored-UD-Q5_K_XL");
            assert_eq!(model_dir(m), dir);
            assert_eq!(extra_file(m).unwrap().parent().unwrap(), dir);
            assert_eq!(vision_path(m).unwrap(), dir.join("mmproj-BF16.gguf"));
        }
        // a repo with folders keeps its own paths
        assert_eq!(model_dir(local_plan::model("qwen4-35b-a3b").unwrap()), models_dir().join("UD-IQ3_XXS"));
        // no two models share a file, so one is never taken for another
        let files: std::collections::HashSet<_> = local_plan::CATALOG.iter().map(model_file).collect();
        assert_eq!(files.len(), local_plan::CATALOG.len());
    }

    #[test]
    fn every_asset_is_pinned() {
        for a in CUDA13.iter().chain(CUDA12).chain(CPU) {
            assert_eq!(a.sha256.len(), 64);
            assert!(a.bytes > 1_000_000);
        }
        for m in local_plan::CATALOG {
            // 64 hex = sha256; 40 = an HF LFS oid, which model_fetch can check when the download names it (the file
            // isn't hashed locally)
            assert!(m.sha256.len() == 64 || m.sha256.len() == 40, "{}", m.id);
            assert!(m.api_name.contains("qwen3") || m.api_name.contains("qwen4") || m.api_name.contains("nemochonk"), "{} must be recognised as a native-thinking model by llm.rs", m.id);
        }
    }
}
