//! Voice on this PC, set up from inside the app. The user never touches Python, pip or PATH.
//!
//! In order (each step is safe to repeat, so an interrupted setup carries on where it stopped):
//!   python       a private Python, fetched by the bundled `uv` tool into <components>/python
//!   chatterbox   the speech engine (chatterbox-tts, MIT) in its own environment
//!   voicedesign  the voice designer (qwen-tts, Apache-2.0) in its own environment
//!   model-speech the Chatterbox Turbo weights (downloaded by the app itself: model_fetch.rs)
//!   model-design the Qwen3-TTS VoiceDesign weights
//!   check        start the speech engine once and wait until it says it is ready
//!
//! Everything lands in the components folder the user chose (Settings -> Storage), so deleting that folder removes
//! voice completely. After setup the engines run offline, so nothing is downloaded behind the user's back.
//!
//! The speech engine (engines/chatterbox_server.py) is a separate process this module owns: started when speech is
//! first needed (or at launch, in the background), restarted if it died, stopped while a voice is being designed so
//! the designer can have the graphics memory, and stopped when the app closes.

use crate::net::{self, Profile};
use crate::{model_fetch, paths, sys};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const PYTHON: &str = "3.11";
// Pinned to the versions this was tested with (2026-11): both resolve torch 2.6.0, which uv shares between the two
// environments through hard links. setuptools<81: Chatterbox's watermarker imports pkg_resources.
fn packages(id: &str) -> &'static [&'static str] {
    match id {
        "chatterbox" => &["chatterbox-tts==0.1.7", "setuptools<81"],
        "voicedesign" => &["qwen-tts==0.1.1"],
        _ => &[],
    }
}
const SPEECH_REPO: &str = "ResembleAI/chatterbox-turbo";
// Only the files ChatterboxTurboTTS.from_local reads (the repo also holds a 1 GB s3gen.safetensors Turbo never loads).
const SPEECH_ALLOW: &[&str] = &["ve.safetensors", "t3_turbo_v1.safetensors", "s3gen_meanflow.safetensors", "*.json", "*.txt", "*.pt", "*.yaml"];
const DESIGN_REPO: &str = "Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign";
const GPU_MIN_MB: u64 = 4000;
const SPEECH_FREE_MB: u64 = 3000;
const DESIGN_FREE_MB: u64 = 6000;
const MIN_RAM_GB: f64 = 7.5;
const GB: f64 = (1u64 << 30) as f64;

fn need_gb(mode: &str) -> u64 {
    if mode == "gpu" { 16 } else { 11 }
}
fn download_gb(mode: &str) -> u64 {
    if mode == "gpu" { 11 } else { 8 }
}

// ---------------------------------------------------------------- where things are
pub fn root() -> PathBuf {
    paths::components_dir()
}
pub fn venv_python(name: &str) -> PathBuf {
    if cfg!(windows) { root().join(name).join("Scripts").join("python.exe") } else { root().join(name).join("bin").join("python") }
}
pub fn model_dir(name: &str) -> PathBuf {
    root().join("models").join(name)
}
pub fn log_path() -> PathBuf {
    root().join("voice_setup.log")
}
fn state_path() -> PathBuf {
    root().join("voice_setup.json")
}
fn load_state() -> Value {
    std::fs::read_to_string(state_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}
fn save_state(st: &Value) {
    let _ = paths::write_atomic(&state_path(), &serde_json::to_string_pretty(st).unwrap());
}

/// The bundled uv (next to the exe in bin/, or vendor/bin in a checkout); otherwise one on PATH.
pub fn uv_path() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "uv.exe" } else { "uv" };
    let base = paths::app_root();
    for p in [base.join("bin").join(exe), base.join("vendor").join("bin").join(exe)] {
        if p.is_file() {
            return Some(p);
        }
    }
    sys::which("uv")
}

fn script(name: &str) -> PathBuf {
    paths::engines_dir().join(name)
}

fn env_for(cmd: &mut std::process::Command, offline: bool) {
    for k in ["PYTHONHOME", "PYTHONPATH", "VIRTUAL_ENV", "UV_PYTHON", "UV_INDEX_URL", "PIP_INDEX_URL"] {
        cmd.env_remove(k);
    }
    let r = root();
    cmd.env("UV_PYTHON_INSTALL_DIR", r.join("python"))
        .env("UV_CACHE_DIR", r.join("cache")) // same drive as the environments, so files are linked not copied
        .env("UV_PYTHON_PREFERENCE", "only-managed")
        .env("UV_NO_PROGRESS", "1")
        .env("HF_HOME", r.join("models"))
        .env("HF_HUB_DISABLE_TELEMETRY", "1")
        .env("HF_HUB_DISABLE_PROGRESS_BARS", "1")
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8");
    if offline {
        cmd.env("HF_HUB_OFFLINE", "1").env("TRANSFORMERS_OFFLINE", "1");
    }
}

fn log(line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line.trim_end());
    }
}

// ---------------------------------------------------------------- what this PC can do
/// Decide graphics card or processor, and say so in plain words. Pure, so it can be tested.
pub fn plan(gpus: &[sys::Gpu], ram: f64, free_gb: f64) -> Value {
    let best = gpus.iter().max_by_key(|g| g.total_mb);
    let use_gpu = best.is_some_and(|b| b.total_mb >= GPU_MIN_MB);
    let mode = if use_gpu { "gpu" } else { "cpu" };
    let summary = match best {
        Some(b) if use_gpu => format!(
            "This PC's graphics card is a {} with {:.0} GB of graphics memory. Voice will run on it: replies start speaking within a few seconds.",
            b.name,
            b.total_mb as f64 / 1024.0
        ),
        Some(b) => format!(
            "This PC's graphics card is a {}, but its {:.0} GB of graphics memory is too little for voice, so voice will run on the processor. It works, but each reply takes longer to start.",
            b.name,
            b.total_mb as f64 / 1024.0
        ),
        None => "No NVIDIA graphics card was found, so voice will run on the processor. It works, but each reply takes longer to start (often 10-30 seconds), and designing a voice takes a few minutes.".into(),
    };
    let mut problems = vec![];
    if ram > 0.0 && ram < MIN_RAM_GB {
        problems.push(format!("This PC has {ram:.0} GB of memory; voice needs about 8 GB. Text chat still works fine."));
    }
    if free_gb < need_gb(mode) as f64 {
        problems.push(format!(
            "Voice needs about {} GB of free disk space and the voice folder's drive has {free_gb:.0} GB. Free some space or choose another folder in Settings -> Storage, then come back.",
            need_gb(mode)
        ));
    }
    json!({"mode": mode, "backend": if use_gpu { "cu124" } else { "cpu" }, "gpu": best, "ram_gb": (ram * 10.0).round() / 10.0,
           "free_gb": (free_gb * 10.0).round() / 10.0, "need_gb": need_gb(mode), "download_gb": download_gb(mode), "summary": summary,
           "problems": problems, "ok": problems.is_empty(), "folder": root()})
}

pub fn hardware() -> Value {
    plan(&sys::gpus(), sys::ram_gb(), paths::free_bytes(&root()) as f64 / GB)
}

// ---------------------------------------------------------------- the setup job
#[derive(Serialize, Clone, Default)]
struct Step {
    id: &'static str,
    label: &'static str,
    why: String,
    state: &'static str,
    done_bytes: u64,
    total_bytes: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
}

#[derive(Serialize, Clone)]
struct Job {
    state: &'static str,
    steps: Vec<Step>,
    log: Vec<String>,
    error: String,
    mode: String,
    started: f64,
    step: String,
    seconds: Option<u64>,
}

impl Job {
    fn idle() -> Job {
        Job { state: "idle", steps: vec![], log: vec![], error: String::new(), mode: String::new(), started: 0.0, step: String::new(), seconds: None }
    }
    fn push_log(&mut self, line: &str) {
        self.log.push(line.chars().take(300).collect());
        let n = self.log.len();
        if n > 60 {
            self.log.drain(..n - 60);
        }
    }
}

static JOB: LazyLock<Mutex<Job>> = LazyLock::new(|| Mutex::new(Job::idle()));
static PROC: Mutex<Option<Child>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);

fn steps(backend: &str) -> Vec<Step> {
    let big = backend != "cpu";
    let gb = |x: f64| (x * GB) as u64;
    let s = |id, label, why: &str, est| Step { id, label, why: why.into(), state: "waiting", total_bytes: est, ..Default::default() };
    vec![
        s("python", "Getting a private copy of Python", "The voice engines are Python programs. This copy is only for Lumilite and changes nothing else on your PC.", 60 << 20),
        s(
            "chatterbox",
            "Installing the speech engine",
            &format!("Chatterbox speaks the replies. Most of this download is PyTorch, the maths library it runs on{}", if big { " (the graphics-card version is large)." } else { "." }),
            gb(if big { 5.2 } else { 1.6 }),
        ),
        s("voicedesign", "Installing the voice designer", "This turns your description of a voice into a short sample. It shares PyTorch with the speech engine, so this step is quicker.", gb(0.5)),
        s("model-speech", "Downloading the speech model", "The trained model Chatterbox uses to speak.", 0),
        s("model-design", "Downloading the voice design model", "The trained model that designs a voice from your description.", 0),
        s("check", "Starting the voice and checking it works", "The speech engine is started once to make sure it loads on this PC.", 0),
    ]
}

pub fn ready() -> bool {
    load_state()["ready"].as_bool().unwrap_or(false) && venv_python("chatterbox").exists() && venv_python("voicedesign").exists()
}

/// Turn the end of a failed step's output into what the user should do next.
pub fn explain(tail: &str, label: &str, need: u64) -> String {
    let t = tail.to_lowercase();
    let any = |ks: &[&str]| ks.iter().any(|k| t.contains(k));
    if any(&["trampoline failed", "entity not found", "no such file or directory", "no python at", "did not find executable"]) {
        return "Some of the voice files are missing or were moved. Press \"Start over\" below -- downloads already on this PC are reused, so it is much quicker than the first time.".into();
    }
    if any(&["no space left", "os error 112", "not enough space", "disk full", "errno 28"]) {
        return format!("The disk is full. Free up about {} GB (or choose another folder in Settings -> Storage), then press Continue -- it carries on from where it stopped.", if need > 0 { need } else { 10 });
    }
    if any(&["access is denied", "os error 5", "used by another process", "os error 32", "permissionerror"]) {
        return "Windows blocked a file, usually because antivirus was scanning it. Wait a minute, then press Continue.".into();
    }
    if any(&[
        "error sending request", "dns error", "connection", "timed out", "timeout", "getaddrinfo", "max retries", "tls", "network", "failed to fetch",
        "failed to download", "interrupted", "name resolution", "unreachable", "reset by peer",
    ]) {
        return "The download was interrupted. Check your internet connection, then press Continue -- it carries on from where it stopped.".into();
    }
    format!("\"{label}\" did not finish. Press Continue to try again. If it keeps happening, press Copy details and send them to whoever helps you with Lumilite.")
}

fn with_step(i: usize, f: impl FnOnce(&mut Step)) {
    if let Some(s) = JOB.lock().unwrap().steps.get_mut(i) {
        f(s);
    }
}

fn job_log(line: &str) {
    log(line);
    JOB.lock().unwrap().push_log(line);
}

/// Run one command of a step, feeding its output to the log and (with `watch`) the folder's growth to the step.
fn run_step(i: usize, program: &Path, args: &[String], watch: Option<PathBuf>, offline: bool) -> bool {
    log(&format!("$ {} {}", program.display(), args.join(" ")));
    let mut cmd = sys::command(program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    env_for(&mut cmd, offline);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            job_log(&format!("error: could not start {}: {e}", program.file_name().unwrap_or_default().to_string_lossy()));
            return false;
        }
    };
    let readers: Vec<_> = [child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|e| Box::new(e) as Box<dyn std::io::Read + Send>)]
        .into_iter()
        .flatten()
        .map(|r| {
            std::thread::spawn(move || {
                for line in BufReader::new(r).lines().map_while(Result::ok) {
                    let line = line.trim_end().to_string();
                    if !line.is_empty() {
                        job_log(&line);
                    }
                }
            })
        })
        .collect();
    *PROC.lock().unwrap() = Some(child);
    let stop = Arc::new(AtomicBool::new(false));
    if let Some(w) = watch {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let base = paths::dir_bytes(&w);
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(2));
                let now = paths::dir_bytes(&w);
                with_step(i, |s| s.done_bytes = now.saturating_sub(base));
            }
        });
    }
    let code = loop {
        let mut g = PROC.lock().unwrap();
        match g.as_mut() {
            None => break None,
            Some(c) => match c.try_wait() {
                Ok(Some(st)) => {
                    *g = None;
                    break st.code();
                }
                Ok(None) => {}
                Err(_) => {
                    *g = None;
                    break None;
                }
            },
        }
        drop(g);
        std::thread::sleep(Duration::from_millis(200));
    };
    stop.store(true, Ordering::Relaxed);
    for r in readers {
        let _ = r.join();
    }
    code == Some(0)
}

/// The private Python's own path: its full-version folder (cpython-3.11.N-...), never the "3.11" link, which some PCs
/// refuse to traverse (os error 448).
fn managed_python(_uv: &Path) -> Option<String> {
    let dir = root().join("python");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir).ok()?.flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false))
        .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("cpython-{PYTHON}.")))
        .map(|e| e.path().join(if cfg!(windows) { "python.exe" } else { "bin/python3" }))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop().map(|p| p.to_string_lossy().into_owned())
}

fn python_starts(py: &Path) -> bool {
    let mut c = sys::command(py);
    c.args(["-c", "import sys"]);
    sys::run_capture(c, Duration::from_secs(30)).map(|o| o.code == Some(0)).unwrap_or(false)
}

/// Remove uv's "3.11" links (left by an earlier setup); a stale one makes `uv python install` fail with os error 448.
fn remove_minor_links() {
    let Ok(rd) = std::fs::read_dir(root().join("python")) else { return };
    for e in rd.flatten() {
        let is_link = std::fs::symlink_metadata(e.path()).map(|m| m.file_type().is_symlink()).unwrap_or(false)
            || std::fs::read_link(e.path()).is_ok();
        if is_link {
            let _ = std::fs::remove_dir(e.path()).or_else(|_| std::fs::remove_file(e.path()));
        }
    }
}

fn do_step(i: usize, id: &str, backend: &str) -> bool {
    let Some(uv) = uv_path() else { return false };
    let s = |x: &Path| x.to_string_lossy().into_owned();
    match id {
        // Some PCs refuse the junction uv makes for "3.11" (os error 448, an untrusted mount point) after Python itself
        // is installed fine: then the installed Python is used directly.
        "python" => (remove_minor_links(), run_step(i, &uv, &["python".into(), "install".into(), PYTHON.into()], Some(root().join("python")), false)).1 || {
            let ok = managed_python(&uv).is_some();
            if ok { job_log("(the 3.11 shortcut folder couldn't be made; using the installed Python directly)"); }
            ok
        },
        "chatterbox" | "voicedesign" => {
            let vpy = venv_python(id);
            let venv = root().join(id);
            // An environment whose python won't start (one made by uv points at the "3.11" link, which some PCs
            // refuse: os error 448) is made again.
            if vpy.exists() && !python_starts(&vpy) {
                job_log(&format!("the {id} environment's Python doesn't start; making it again"));
                let _ = std::fs::remove_dir_all(&venv);
            }
            if !vpy.exists() {
                // Python's own venv, run from the real interpreter: its launcher reads pyvenv.cfg, so it never goes
                // through the link. uv's venv is the fallback when there is no managed Python to run.
                let made = match managed_python(&uv) {
                    Some(py) => run_step(i, Path::new(&py), &["-m".into(), "venv".into(), "--without-pip".into(), s(&venv)], None, false),
                    None => run_step(i, &uv, &["venv".into(), "--python".into(), PYTHON.into(), "--allow-existing".into(), s(&venv)], None, false),
                };
                if !made || !python_starts(&vpy) {
                    job_log(&format!("couldn't make a working {id} environment"));
                    return false;
                }
            }
            let mut args: Vec<String> = vec!["pip".into(), "install".into(), "--python".into(), s(&vpy)];
            args.extend(packages(id).iter().map(|p| p.to_string()));
            args.extend(["--torch-backend".into(), backend.into()]);
            run_step(i, &uv, &args, Some(root().join("cache")), false)
        }
        "model-speech" | "model-design" => {
            let (repo, dest, allow): (&str, PathBuf, &[&str]) =
                if id == "model-speech" { (SPEECH_REPO, model_dir("speech"), SPEECH_ALLOW) } else { (DESIGN_REPO, model_dir("design"), &[]) };
            log(&format!("downloading {repo} into {}", dest.display()));
            let last = Mutex::new(Instant::now());
            let r = model_fetch::fetch_repo(
                repo,
                &dest,
                allow,
                &|t| with_step(i, |s| s.total_bytes = t),
                &|n| {
                    let mut l = last.lock().unwrap();
                    if l.elapsed() > Duration::from_millis(500) {
                        *l = Instant::now();
                        with_step(i, |s| s.done_bytes = n);
                    }
                },
                &job_log,
                &CANCEL,
            );
            match r {
                Ok(()) => true,
                Err(e) => {
                    if e != "paused" {
                        job_log(&format!("error: {e}"));
                    }
                    false
                }
            }
        }
        "check" => match ensure_service(Duration::from_secs(600)) {
            Ok(_) => true,
            Err(e) => {
                job_log(&format!("error: {e}"));
                with_step(i, |s| s.error = e.clone()); // already written for the user: shown as it is
                false
            }
        },
        _ => false,
    }
}

/// Start (or continue) the voice setup in the background. Poll status() for progress.
pub fn start_setup() -> Result<(), String> {
    let mut job = JOB.lock().unwrap();
    if job.state == "running" {
        return Ok(());
    }
    let hw = hardware();
    if uv_path().is_none() {
        return Err("This copy of Lumilite is missing its installer tool (uv). Reinstall Lumilite from the download page; your companion and memories are kept.".into());
    }
    if !hw["ok"].as_bool().unwrap_or(false) {
        return Err(hw["problems"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).collect::<Vec<_>>().join(" "));
    }
    let backend = hw["backend"].as_str().unwrap_or("cpu").to_string();
    let mut st = load_state();
    if st["backend"].as_str().is_some_and(|b| b != backend) {
        st = json!({}); // the PC changed (card added or removed): install again for it
    }
    st["backend"] = json!(backend);
    let done: Vec<String> = st["done"].as_array().into_iter().flatten().filter_map(|d| d.as_str().map(String::from)).collect();
    let mut list = steps(&backend);
    for s in &mut list {
        if done.iter().any(|d| d == s.id) {
            s.state = "done";
        }
    }
    save_state(&st);
    CANCEL.store(false, Ordering::Relaxed);
    *job = Job { state: "running", steps: list, log: vec![], error: String::new(), mode: hw["mode"].as_str().unwrap_or("").into(), started: sys::now(), step: String::new(), seconds: None };
    drop(job);
    let need = hw["need_gb"].as_u64().unwrap_or(10);
    std::thread::spawn(move || {
        log(&format!("--- voice setup started ({backend}) in {}", root().display()));
        let ids: Vec<(usize, &'static str, &'static str, bool)> = JOB.lock().unwrap().steps.iter().enumerate().map(|(i, s)| (i, s.id, s.label, s.state == "done")).collect();
        for (i, id, label, finished) in ids {
            if finished {
                continue;
            }
            if CANCEL.load(Ordering::Relaxed) {
                break;
            }
            {
                let mut j = JOB.lock().unwrap();
                j.steps[i].state = "running";
                j.step = id.into();
            }
            let ok = do_step(i, id, &backend);
            if CANCEL.load(Ordering::Relaxed) {
                with_step(i, |s| s.state = "waiting");
                break;
            }
            if !ok {
                let mut j = JOB.lock().unwrap();
                j.steps[i].state = "failed";
                let tail = j.log[j.log.len().saturating_sub(25)..].join("\n");
                j.error = if j.steps[i].error.is_empty() { explain(&tail, label, need) } else { j.steps[i].error.clone() };
                j.state = "failed";
                log(&format!("--- failed at {id}: {}", j.error));
                return;
            }
            with_step(i, |s| s.state = "done");
            let mut st = load_state();
            let mut done = st["done"].as_array().cloned().unwrap_or_default();
            done.push(json!(id));
            st["done"] = json!(done);
            save_state(&st);
        }
        let mut j = JOB.lock().unwrap();
        if CANCEL.load(Ordering::Relaxed) {
            j.state = "paused";
            log("--- paused");
            return;
        }
        let mut st = load_state();
        st["ready"] = json!(true);
        save_state(&st);
        j.state = "done";
        j.seconds = Some((sys::now() - j.started).round() as u64);
        log(&format!("--- voice setup finished in {}s", j.seconds.unwrap_or(0)));
    });
    Ok(())
}

pub fn pause_setup() {
    if JOB.lock().unwrap().state != "running" {
        return;
    }
    CANCEL.store(true, Ordering::Relaxed);
    if let Some(c) = PROC.lock().unwrap().as_mut() {
        sys::kill_tree(c);
    }
}

fn wait_idle(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while JOB.lock().unwrap().state == "running" && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Forget the installed environments (they can't be moved) so the next setup installs them again; models and the
/// download cache are kept and reused.
pub fn forget_environments() {
    for name in ["chatterbox", "voicedesign", "python"] {
        let _ = std::fs::remove_dir_all(root().join(name));
    }
    let mut st = load_state();
    let keep: Vec<Value> = st["done"].as_array().into_iter().flatten().filter(|d| d.as_str().is_some_and(|d| d.starts_with("model-"))).cloned().collect();
    st["done"] = json!(keep);
    st["ready"] = json!(false);
    save_state(&st);
}

/// Install the engines again from scratch. Downloads already on disk are reused.
pub fn repair() -> Result<(), String> {
    pause_setup();
    stop_service();
    wait_idle(10_000);
    for name in ["chatterbox", "voicedesign"] {
        let _ = std::fs::remove_dir_all(root().join(name));
    }
    let _ = std::fs::remove_file(state_path());
    log("--- repair requested");
    start_setup()
}

/// Delete everything voice installed (environments, models, private Python).
pub fn remove() {
    pause_setup();
    stop_service();
    wait_idle(5_000);
    for name in ["chatterbox", "voicedesign", "models", "cache", "python"] {
        let _ = std::fs::remove_dir_all(root().join(name));
    }
    let _ = std::fs::remove_file(state_path());
    *JOB.lock().unwrap() = Job::idle();
}

pub fn busy() -> bool {
    JOB.lock().unwrap().state == "running" || DESIGN.lock().unwrap()["state"] == "running"
}

pub fn status() -> Value {
    let st = load_state();
    let started = st["done"].as_array().is_some_and(|d| !d.is_empty()) && !st["ready"].as_bool().unwrap_or(false);
    json!({"ready": ready(), "started": started, "job": *JOB.lock().unwrap(), "service": service_status(),
           "design": design_status(), "log_file": log_path(), "tool": uv_path().is_some(), "folder": root()})
}

// ---------------------------------------------------------------- the speech engine (a process this module owns)
struct Svc {
    child: Child,
}
static SVC: Mutex<Option<Svc>> = Mutex::new(None);
static SVC_PORT: AtomicU16 = AtomicU16::new(0);

pub fn service_port() -> u16 {
    SVC_PORT.load(Ordering::Relaxed)
}

fn alive() -> bool {
    SVC.lock().unwrap().as_mut().is_some_and(|s| matches!(s.child.try_wait(), Ok(None)))
}

fn health() -> Option<Value> {
    if !alive() {
        return None;
    }
    let mut r = net::get(Profile::Normal, &format!("http://127.0.0.1:{}/health", service_port()), &[]).ok()?;
    if net::status(&r) == 200 { net::json(&mut r) } else { None }
}

pub fn service_status() -> Value {
    if !alive() {
        return json!({"state": "stopped", "device": ""});
    }
    let h = health().unwrap_or(json!({}));
    if h["ready"].as_bool().unwrap_or(false) {
        return json!({"state": "ready", "device": h["device"]});
    }
    if let Some(e) = h["error"].as_str().filter(|e| !e.is_empty()) {
        return json!({"state": "failed", "device": "", "error": e});
    }
    json!({"state": "starting", "device": ""})
}

fn free_vram_mb() -> u64 {
    sys::gpus().iter().map(|g| g.free_mb).max().unwrap_or(0)
}

/// Start the speech engine if it isn't running. Returns at once; the model loads in the background.
pub fn start_service() -> Result<(), String> {
    let mut g = SVC.lock().unwrap();
    if g.as_mut().is_some_and(|s| matches!(s.child.try_wait(), Ok(None))) {
        return Ok(());
    }
    if !venv_python("chatterbox").exists() {
        return Err("Voice isn't set up yet. Open Settings -> Voice and press \"Set up voice\".".into());
    }
    let backend = load_state()["backend"].as_str().unwrap_or("cpu").to_string();
    // Settings -> This PC can say where speech runs, so it never lands on a card a local model already fills
    let device = match crate::settings::s(&crate::settings::load(), &["local", "speech", "device"]) {
        "off" => return Err("Speech is switched off in Settings -> This PC.".into()),
        "cpu" => "cpu",
        "gpu" if backend != "cpu" => "cuda",
        _ if backend != "cpu" && free_vram_mb() >= SPEECH_FREE_MB => "cuda",
        _ => "cpu",
    };
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())?;
    SVC_PORT.store(port, Ordering::Relaxed);
    let logf = std::fs::OpenOptions::new().create(true).append(true).open(root().join("chatterbox.log")).map_err(|e| e.to_string())?;
    {
        use std::io::Write;
        let mut l = &logf;
        let _ = writeln!(l, "\n--- {} starting on {device}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
    let mut cmd = sys::command(venv_python("chatterbox"));
    cmd.arg(script("chatterbox_server.py"))
        .args(["--port", &port.to_string(), "--device", device, "--parent-pid", &std::process::id().to_string()])
        .arg("--model-dir")
        .arg(model_dir("speech"))
        .stdin(Stdio::null())
        .stdout(Stdio::from(logf.try_clone().map_err(|e| e.to_string())?))
        .stderr(Stdio::from(logf));
    env_for(&mut cmd, true);
    let child = cmd.spawn().map_err(|e| format!("The voice engine wouldn't start ({e})."))?;
    *g = Some(Svc { child });
    Ok(())
}

pub fn stop_service() {
    if let Some(mut s) = SVC.lock().unwrap().take() {
        sys::kill_tree(&mut s.child);
        let _ = s.child.wait();
    }
}

fn log_tail(name: &str, n: usize) -> String {
    let t = std::fs::read_to_string(root().join(name)).unwrap_or_default();
    let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.trim().chars().take(160).collect::<String>()).collect::<Vec<_>>().join(" | ")
}

/// The speech engine's address, once it is ready to speak. Starts it, or restarts it once if it died.
pub fn ensure_service(timeout: Duration) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    let mut restarts = 0;
    start_service()?;
    while Instant::now() < deadline {
        if !alive() {
            if restarts >= 1 {
                let tail = log_tail("chatterbox.log", 6);
                return Err(format!(
                    "The voice engine keeps stopping as it starts. Close other programs that use a lot of memory and try again; if it still fails, open Settings -> Voice and press \"Repair voice\". (Details: {})",
                    if tail.is_empty() { "none".into() } else { tail }
                ));
            }
            restarts += 1;
            stop_service();
            start_service()?;
        }
        let h = health().unwrap_or(json!({}));
        if h["ready"].as_bool().unwrap_or(false) {
            return Ok(format!("http://127.0.0.1:{}", service_port()));
        }
        if let Some(e) = h["error"].as_str().filter(|e| !e.is_empty()) {
            stop_service();
            return Err(format!("The voice engine could not load its model. Open Settings -> Voice and press \"Repair voice\". (Details: {e})"));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err("The voice engine is taking too long to start. Give it another minute and try again.".into())
}

/// At launch: get the speech engine loading in the background, quietly, if voice is set up.
pub fn warm_up() {
    std::thread::spawn(|| {
        if ready() {
            if let Err(e) = start_service() {
                log(&format!("warm-up: {e}"));
            }
        }
    });
}

// ---------------------------------------------------------------- designing a voice
static DESIGN: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(Value::Null));

pub fn design_status() -> Value {
    DESIGN.lock().unwrap().clone()
}

/// Render one sample clip in the voice the prompt describes (background job; poll design_status()).
pub fn design_voice(prompt: &str, sample_text: &str, out: &Path) -> Result<(), String> {
    if !ready() {
        return Err("Voice isn't set up yet. Press \"Set up voice\" first.".into());
    }
    {
        let mut d = DESIGN.lock().unwrap();
        if d["state"] == "running" {
            return Err("A voice is already being designed -- it will be ready in a moment.".into());
        }
        *d = json!({"state": "running", "stage": "Getting ready", "log": [], "error": "", "started": sys::now()});
    }
    let _ = std::fs::remove_file(out);
    stop_service(); // the designer gets the graphics memory; speech restarts when next needed
    let backend = load_state()["backend"].as_str().unwrap_or("cpu").to_string();
    let device = if backend != "cpu" && free_vram_mb() >= DESIGN_FREE_MB { "cuda" } else { "cpu" };
    DESIGN.lock().unwrap()["device"] = json!(device);
    // arguments go to the process directly (no shell), so the description can't become a command
    let mut cmd = sys::command(venv_python("voicedesign"));
    cmd.arg(script("voice_design.py"))
        .args(["--instruct", prompt, "--text", sample_text])
        .arg("--out")
        .arg(out)
        .args(["--device", device])
        .arg("--model-dir")
        .arg(model_dir("design"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    env_for(&mut cmd, true);
    let out = out.to_path_buf();
    std::thread::spawn(move || {
        log(&format!("$ voice_design.py --device {device}"));
        let ok = match cmd.spawn() {
            Ok(mut child) => {
                let err = child.stderr.take();
                let t = err.map(|e| {
                    std::thread::spawn(move || {
                        for line in BufReader::new(e).lines().map_while(Result::ok) {
                            design_line(&line);
                        }
                    })
                });
                if let Some(o) = child.stdout.take() {
                    for line in BufReader::new(o).lines().map_while(Result::ok) {
                        design_line(&line);
                    }
                }
                if let Some(t) = t {
                    let _ = t.join();
                }
                child.wait().map(|s| s.success()).unwrap_or(false) && out.exists()
            }
            Err(e) => {
                design_line(&format!("error: {e}"));
                false
            }
        };
        let mut d = DESIGN.lock().unwrap();
        d["seconds"] = json!((sys::now() - d["started"].as_f64().unwrap_or(0.0)).round());
        if !ok {
            let tail = d["log"].as_array().map(|l| l.iter().rev().take(12).filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default().to_lowercase();
            d["error"] = json!(if tail.contains("memory") {
                "This PC ran out of memory while designing the voice. Close other programs (games, browsers with many tabs) and press Design again."
            } else {
                "The voice could not be designed this time. Press Design to try again; if it keeps failing, press \"Repair voice\" below."
            });
        }
        d["state"] = json!(if ok { "done" } else { "failed" });
        drop(d);
        warm_up();
    });
    Ok(())
}

fn design_line(line: &str) {
    let line = line.trim_end();
    let mut d = DESIGN.lock().unwrap();
    if let Some(stage) = line.strip_prefix("STAGE ") {
        d["stage"] = json!(stage);
    } else if !line.is_empty() {
        log(line);
        if let Some(l) = d["log"].as_array_mut() {
            l.push(json!(line.chars().take(300).collect::<String>()));
            let n = l.len();
            if n > 40 {
                l.drain(..n - 40);
            }
        }
    }
}

/// Stop both local voices (this one and zonos.rs) and anything they were setting up.
pub fn shutdown() {
    pause_setup();
    stop_service();
    crate::zonos::shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plans() {
        let big = sys::Gpu { name: "RTX".into(), total_mb: 8192, free_mb: 6000, used_mb: 2192, driver: String::new() };
        let p = plan(&[big], 32.0, 100.0);
        assert_eq!(p["mode"], "gpu");
        assert_eq!(p["ok"], true);
        let p = plan(&[], 4.0, 5.0);
        assert_eq!(p["mode"], "cpu");
        assert_eq!(p["problems"].as_array().unwrap().len(), 2);
    }
    #[test]
    fn explains() {
        assert!(explain("error: dns error", "x", 10).contains("interrupted"));
        assert!(explain("No space left on device", "x", 10).contains("disk is full"));
    }
}
