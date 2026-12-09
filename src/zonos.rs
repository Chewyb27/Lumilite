//! Local ZONOS3-Mini Voice, converted from an existing voice's clip: ZONOS3-Mini (Zyphra; code MIT, weights Apache-2.0), on the processor.
//!
//! Better and closer to Fish Audio than Chatterbox, free, offline once set up, and about three times faster than real
//! time on a modern processor, so it needs no graphics card. Each character's voice is copied once from a ~45 second
//! clip: by default one Fish Audio makes in that character's Fish voice, or the voice designed for Chatterbox, or a
//! WAV file the user picks. The clip is turned into the model's reference codes (zonos3-cli, a few minutes) and every
//! reply is then spoken from those codes by zonos3-server, a process this module owns.
//!
//!   bin\zonos3\           zonos3-server.exe, zonos3-cli.exe and their DLLs, shipped with the app
//!                         (scripts/build_zonos3.ps1 builds them from a pinned commit)
//!   <components>\zonos3\  the model files: the speaker (~1.1 GB) at setup; the voice copier (~5.6 GB) on first use
//!   <character>\voices\   zonos3-reference.wav (the clip), zonos3-codes.npy (what speaks), zonos3.json (its source)
//!
//! Settings that matched Fish best in testing (2026-12, measured against Fish saying the same sentences): reference
//! mode, speaker guidance 2, loudness -15 LUFS, full bandwidth, no output headroom. Pitch then lands within half a
//! semitone of Fish for every voice, with no pitch shifting afterwards.

use crate::net::{self, Profile};
use crate::{keystore, model_fetch, paths, settings, sys, tts};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const REPO: &str = "Zyphra/ZONOS3-Mini";
/// The Hugging Face revision the files were tested at; each file is also checked against its SHA-256.
const REVISION: &str = "2921b8821772b0bd10a04456863d21abf9d2f283";

struct Model {
    name: &'static str,
    size: u64,
    sha256: &'static str,
    /// "speak": needed to speak; "copy": needed only to copy a voice from a clip.
    part: &'static str,
}
const MODELS: &[Model] = &[
    Model { name: "backbone-ptq.gguf", size: 663_150_624, sha256: "66fceb6d73a8c30bde80249e4112bb308380ab7f3384fa11c8e4048115e4ceec", part: "speak" },
    Model { name: "zac-keep2.gguf", size: 452_325_440, sha256: "834e5b70b88294afc3c702a478487e0664dcc6b574c16fc6167d72444aabeafd", part: "speak" },
    Model { name: "zac-encoder.gguf", size: 4_034_646_368, sha256: "4c4335196486fd24cc56b24a40ac4548f8cc58a6400bce8e4af4e72160b18053", part: "copy" },
    Model { name: "ssl-teacher.gguf", size: 1_548_700_000, sha256: "59e4f150e1ccdf54e6349b06605c2274f2262139678688025b6614f1393e415a", part: "copy" },
];

/// Speaker guidance (how strongly it leans towards the copied voice and away from its average one), and the
/// loudness / bandwidth it is asked for. See the module notes.
const GUIDANCE: f64 = 2.0;
const LOUDNESS_LUFS: f64 = -15.0;
const FMAX_HZ: f64 = 20000.0;
/// Longest piece sent in one request; longer text is split at sentence ends and the audio joined.
const MAX_PIECE: usize = 280;

// ---------------------------------------------------------------- where things are
fn root() -> PathBuf {
    paths::components_dir().join("zonos3")
}
fn model(name: &str) -> PathBuf {
    root().join(name)
}
fn log_path() -> PathBuf {
    root().join("zonos3.log")
}
/// The shipped programs: bin\zonos3 next to the exe, or vendor\zonos3\bin in a checkout.
fn bin_dir() -> Option<PathBuf> {
    let base = paths::app_root();
    [base.join("bin").join("zonos3"), base.join("vendor").join("zonos3").join("bin")].into_iter().find(|d| d.join("zonos3-server.exe").is_file())
}
fn voice_file(name: &str) -> PathBuf {
    paths::char_sub("voices").join(name)
}
pub fn codes_path() -> PathBuf {
    voice_file("zonos3-codes.npy")
}

fn log(line: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(root());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line.trim_end());
    }
}

/// The build is portable but needs AVX2 and FMA, which x86-64 processors have had since about 2015.
pub fn cpu_ok() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") && std::arch::is_x86_feature_detected!("f16c")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

fn have(part: &str) -> bool {
    MODELS.iter().filter(|m| m.part == part).all(|m| model(m.name).metadata().is_ok_and(|x| x.len() == m.size))
}
fn part_bytes(part: &str) -> u64 {
    MODELS.iter().filter(|m| m.part == part).map(|m| m.size).sum()
}
pub fn ready() -> bool {
    bin_dir().is_some() && have("speak")
}

// ---------------------------------------------------------------- the background job: downloading, copying a voice
static JOB: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({"state": "idle"})));
static CANCEL: AtomicBool = AtomicBool::new(false);

fn job_set(v: Value) {
    let mut j = JOB.lock().unwrap();
    if let (Some(o), Some(n)) = (j.as_object_mut(), v.as_object()) {
        for (k, x) in n {
            o.insert(k.clone(), x.clone());
        }
    }
}
fn busy() -> bool {
    JOB.lock().unwrap()["state"] == "running"
}

/// Download the files of `part`, reporting bytes to the job. Err("paused") when cancelled.
fn download(part: &str) -> Result<(), String> {
    let total = part_bytes(part);
    std::fs::create_dir_all(root()).map_err(|e| e.to_string())?;
    let free = sys::disk_free(&root());
    let missing: u64 = MODELS.iter().filter(|m| m.part == part).map(|m| m.size.saturating_sub(model(m.name).metadata().map(|x| x.len()).unwrap_or(0))).sum();
    if free > 0 && free < missing + (512 << 20) {
        return Err(format!(
            "The disk is full: this needs about {:.1} GB free and {} has {:.1} GB. Free some space (or choose another folder in Settings -> Storage) and try again.",
            missing as f64 / 1e9 + 0.5,
            root().display(),
            free as f64 / 1e9
        ));
    }
    job_set(json!({"total_bytes": total, "done_bytes": 0}));
    let mut before = 0u64;
    for m in MODELS.iter().filter(|m| m.part == part) {
        let url = format!("https://huggingface.co/{REPO}/resolve/{REVISION}/gguf/{}", m.name);
        let info = model_fetch::FileInfo { name: m.name.into(), size: m.size, sha256: Some(m.sha256.into()) };
        let last = Mutex::new(Instant::now());
        log(&format!("downloading {}", m.name));
        model_fetch::fetch(
            &url,
            &model(m.name),
            &info,
            &|n| {
                let mut l = last.lock().unwrap();
                if l.elapsed() > Duration::from_millis(400) {
                    *l = Instant::now();
                    job_set(json!({"done_bytes": before + n}));
                }
            },
            &log,
            &CANCEL,
        )?;
        before += m.size;
        job_set(json!({"done_bytes": before}));
    }
    Ok(())
}

/// Set up speaking: download the speaker model files (~1.1 GB). Runs in the background; poll status().
pub fn start_setup() -> Result<(), String> {
    if busy() {
        return Ok(());
    }
    if !cpu_ok() {
        return Err("This processor is too old for this voice (it needs AVX2, which processors have had since about 2015).".into());
    }
    if bin_dir().is_none() {
        return Err("This copy of Lumilite is missing its voice programs (bin\\zonos3). Reinstall Lumilite from the download page.".into());
    }
    CANCEL.store(false, Ordering::Relaxed);
    *JOB.lock().unwrap() = json!({"state": "running", "kind": "setup", "stage": "Downloading the voice model", "started": sys::now()});
    std::thread::spawn(|| {
        let r = download("speak").and_then(|_| ensure_service(Duration::from_secs(180)).map(|_| ()));
        finish(r, "setup");
    });
    Ok(())
}

fn finish(r: Result<(), String>, kind: &str) {
    match r {
        Ok(()) => job_set(json!({"state": "done", "kind": kind, "stage": ""})),
        Err(e) if e == "paused" => job_set(json!({"state": "paused", "kind": kind})),
        Err(e) => {
            log(&format!("{kind} failed: {e}"));
            let msg = if e.contains("connection") || e.contains("download") { format!("The download was interrupted ({e}). Check the internet connection and press Continue: it carries on where it stopped.") } else { e };
            job_set(json!({"state": "failed", "kind": kind, "error": msg}));
        }
    }
}

pub fn pause() {
    CANCEL.store(true, Ordering::Relaxed);
    if let Some(c) = ENCODER.lock().unwrap().as_mut() {
        sys::kill_tree(c);
    }
}

/// Remove the model files (the programs stay with the app; copied voices stay with their characters).
pub fn remove(part: Option<&str>) {
    pause();
    stop_service();
    for m in MODELS.iter().filter(|m| part.is_none_or(|p| p == m.part)) {
        let _ = std::fs::remove_file(model(m.name));
        let _ = std::fs::remove_file(model(&format!("{}.part", m.name)));
    }
    *JOB.lock().unwrap() = json!({"state": "idle"});
}

// ---------------------------------------------------------------- copying a voice from a clip
/// What a Fish Audio voice reads for the copy: everyday assistant talk with a question, good news, a gentle warning
/// and a short list, about 45 seconds. Measured in testing: a 45 s clip copied pitch and liveliness better than 20 s.
const COPY_SCRIPT: &str = "Hi, it's me. I had a look at what you asked about earlier, and I think I've worked it out. The update \
downloaded fine, but it's waiting for a restart before it can finish. I can do that now, or we can wait until you're done for \
the day. What would you prefer? Oh, and good news: the photos are all backed up, every single one! Just be a little careful \
with the old drive, though. It's getting slow, and I wouldn't trust it with anything important. So: restart later, photos are \
safe, and maybe a new drive soon. Honestly, that's a pretty good day. Anything else you'd like me to look at?";

static ENCODER: Mutex<Option<Child>> = Mutex::new(None);

/// Where the clip comes from: "fish" (the character's Fish Audio voice reads COPY_SCRIPT), "designed" (the voice
/// designed for Chatterbox), or a WAV file. Runs in the background for the character that asked; poll status().
pub fn make_voice(source: &str, file: Option<PathBuf>) -> Result<(), String> {
    if busy() {
        return Err("The voice is busy with something else; wait for it to finish.".into());
    }
    if bin_dir().is_none() || !cpu_ok() {
        return Err("Set up this voice first.".into());
    }
    let st = settings::load();
    match source {
        "fish" if keystore::get_secret("fish").is_empty() => return Err("Add your Fish Audio key under Keys first.".into()),
        "fish" if settings::s(&st, &["voice", "fish_reference_id"]).trim().is_empty() => {
            return Err("This character has no Fish Audio voice yet: put its voice id in the Fish Audio section first.".into());
        }
        "designed" if tts::reference_path(&st).is_none() => return Err("This character has no designed voice yet.".into()),
        "file" if file.as_ref().is_none_or(|f| !f.is_file()) => return Err("Choose a WAV file of the voice.".into()),
        "fish" | "designed" | "file" => {}
        _ => return Err("fish, designed or file".into()),
    }
    let source = source.to_string();
    let who = settings::display_name(&st);
    CANCEL.store(false, Ordering::Relaxed);
    *JOB.lock().unwrap() =
        json!({"state": "running", "kind": "make", "character": paths::pinned_character(), "name": who, "stage": "Getting the voice clip", "started": sys::now()});
    paths::spawn_pinned(move || {
        let r = copy_voice(&source, file, &st);
        finish(r, "make");
    });
    Ok(())
}

fn copy_voice(source: &str, file: Option<PathBuf>, st: &Value) -> Result<(), String> {
    let dir = paths::char_sub("voices");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let clip = voice_file("zonos3-reference.wav");
    let wav = match source {
        "fish" => tts::fish_clip(COPY_SCRIPT, st)?,
        "designed" => std::fs::read(tts::reference_path(st).ok_or("no designed voice")?).map_err(|e| e.to_string())?,
        _ => std::fs::read(file.ok_or("no file")?).map_err(|e| e.to_string())?,
    };
    if wav.len() < 44 || &wav[0..4] != b"RIFF" {
        return Err("That isn't a WAV file.".into());
    }
    paths::write_atomic_bytes(&clip, &wav).map_err(|e| e.to_string())?;
    if !have("copy") {
        job_set(json!({"stage": "Downloading the voice converter (once)"}));
        download("copy")?;
    }
    job_set(json!({"stage": "Converting the voice (a few minutes on the processor)", "total_bytes": 0, "done_bytes": 0, "copy_started": sys::now()}));
    let bin = bin_dir().ok_or("the voice programs are missing")?;
    let tmp_codes = dir.join("zonos3-codes.npy.part");
    let tmp_wav = std::env::temp_dir().join(format!("lumilite-zonos3-{}.wav", std::process::id()));
    let mut cmd = sys::command(bin.join("zonos3-cli.exe"));
    cmd.arg(model("backbone-ptq.gguf"))
        .arg("--tts")
        .arg("Hello.")
        .arg(&tmp_wav)
        .arg("--clone")
        .arg(&clip)
        .args(["--speaker-mode", "reference", "--seed", "1"])
        .arg("--save-reference")
        .arg(&tmp_codes)
        .arg("--zac")
        .arg(model("zac-keep2.gguf"))
        .current_dir(&bin)
        .stdin(Stdio::null());
    log(&format!("copying a voice from {} ({source})", clip.display()));
    let child = sys::spawn_logged(cmd, &log_path()).map_err(|e| format!("The voice converter wouldn't start ({e})."))?;
    sys::end_with_app(&child);
    *ENCODER.lock().unwrap() = Some(child);
    let status = loop {
        let mut g = ENCODER.lock().unwrap();
        let Some(c) = g.as_mut() else { return Err("paused".into()) };
        match c.try_wait() {
            Ok(Some(s)) => {
                *g = None;
                break s;
            }
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        drop(g);
        if CANCEL.load(Ordering::Relaxed) {
            return Err("paused".into());
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let _ = std::fs::remove_file(&tmp_wav);
    if CANCEL.load(Ordering::Relaxed) {
        return Err("paused".into());
    }
    if !status.success() || read_codes(&tmp_codes).is_err() {
        let _ = std::fs::remove_file(&tmp_codes);
        return Err(format!("Converting the voice didn't work. Try a clearer clip of 20-60 seconds of one person speaking. (Details: {})", log_tail(4)));
    }
    std::fs::rename(&tmp_codes, codes_path()).map_err(|e| e.to_string())?;
    let about = json!({"source": source, "made": sys::now(), "fish_reference_id": settings::s(st, &["voice", "fish_reference_id"])});
    paths::write_atomic(&voice_file("zonos3.json"), &about.to_string()).map_err(|e| e.to_string())?;
    log("voice copied");
    Ok(())
}

fn log_tail(n: usize) -> String {
    let t = std::fs::read_to_string(log_path()).unwrap_or_default();
    let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.trim().chars().take(160).collect::<String>()).collect::<Vec<_>>().join(" | ")
}

/// Reference codes saved by zonos3-cli: a NumPy .npy of int32 (or int64), shape (frames, codebooks).
pub fn read_codes(path: &Path) -> Result<Vec<Vec<i64>>, String> {
    parse_npy(&std::fs::read(path).map_err(|e| e.to_string())?)
}

fn parse_npy(b: &[u8]) -> Result<Vec<Vec<i64>>, String> {
    if b.len() < 10 || &b[0..6] != b"\x93NUMPY" {
        return Err("not a .npy file".into());
    }
    let (hlen, start) = match b[6] {
        1 => (u16::from_le_bytes([b[8], b[9]]) as usize, 10),
        2 | 3 if b.len() >= 12 => (u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize, 12),
        _ => return Err("unsupported .npy version".into()),
    };
    let header = std::str::from_utf8(b.get(start..start + hlen).ok_or("short .npy header")?).map_err(|_| "bad .npy header")?;
    let width = if header.contains("'<i4'") {
        4
    } else if header.contains("'<i8'") {
        8
    } else {
        return Err("the codes are not little-endian integers".into());
    };
    if header.contains("'fortran_order': True") {
        return Err("fortran-order .npy is not supported".into());
    }
    let shape = header.split("'shape':").nth(1).and_then(|s| s.split(['(', ')']).nth(1)).ok_or("no shape in .npy")?;
    let dims: Vec<usize> = shape.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    let [frames, books] = dims[..] else { return Err("the codes should be (frames, codebooks)".into()) };
    let data = &b[start + hlen..];
    if frames == 0 || books == 0 || data.len() < frames * books * width {
        return Err("the codes file is empty or cut short".into());
    }
    Ok((0..frames)
        .map(|f| {
            (0..books)
                .map(|c| {
                    let i = (f * books + c) * width;
                    if width == 4 { i32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as i64 } else { i64::from_le_bytes(data[i..i + 8].try_into().unwrap()) }
                })
                .collect()
        })
        .collect())
}

// ---------------------------------------------------------------- the speech server (a process this module owns)
static SVC: Mutex<Option<Child>> = Mutex::new(None);
static PORT: AtomicU16 = AtomicU16::new(0);

fn alive() -> bool {
    SVC.lock().unwrap().as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
}

fn healthy() -> bool {
    alive()
        && net::get(Profile::Normal, &format!("http://127.0.0.1:{}/v2/health", PORT.load(Ordering::Relaxed)), &[])
            .is_ok_and(|r| net::status(&r) == 200)
}

pub fn service_status() -> Value {
    json!({"state": if !alive() { "stopped" } else if healthy() { "ready" } else { "starting" }})
}

pub fn start_service() -> Result<(), String> {
    let mut g = SVC.lock().unwrap();
    if g.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
        return Ok(());
    }
    if settings::s(&settings::load(), &["local", "speech", "device"]) == "off" {
        return Err("Speech is switched off in Settings -> This PC.".into());
    }
    let bin = bin_dir().ok_or("This copy of Lumilite is missing its voice programs (bin\\zonos3). Reinstall Lumilite from the download page.")?;
    if !have("speak") {
        return Err("This voice isn't set up yet. Open Settings -> Voice and press \"Set up\".".into());
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())?;
    PORT.store(port, Ordering::Relaxed);
    // an empty folder for the server's built-in demo voices, so it doesn't spend start-up decoding them
    let no_voices = root().join("no-default-voices");
    let _ = std::fs::create_dir_all(&no_voices);
    let threads = (sys::cpu_threads() / 2).clamp(2, 8).to_string();
    let mut cmd = sys::command(bin.join("zonos3-server.exe"));
    cmd.arg(model("backbone-ptq.gguf"))
        .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--cpu"])
        // two replies' sentences at once, each with speaker guidance (which doubles a request)
        .args(["--batch", "4", "--max", "750", "--zac-threads", &threads])
        .arg("--zac")
        .arg(model("zac-keep2.gguf"))
        .arg("--tts-default-voices-dir")
        .arg(&no_voices)
        .current_dir(&bin)
        .stdin(Stdio::null());
    log(&format!("starting the speech server on port {port}"));
    let child = sys::spawn_logged(cmd, &log_path()).map_err(|e| format!("The voice wouldn't start ({e})."))?;
    sys::end_with_app(&child);
    *g = Some(child);
    Ok(())
}

pub fn stop_service() {
    if let Some(mut c) = SVC.lock().unwrap().take() {
        sys::kill_tree(&mut c);
        let _ = c.wait();
    }
}

/// The server's address once it answers; starts it, or restarts it once if it died.
pub fn ensure_service(timeout: Duration) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    let mut restarts = 0;
    start_service()?;
    while Instant::now() < deadline {
        if !alive() {
            if restarts >= 1 {
                return Err(format!("The voice keeps stopping as it starts. (Details: {})", log_tail(4)));
            }
            restarts += 1;
            stop_service();
            start_service()?;
        }
        if healthy() {
            return Ok(format!("http://127.0.0.1:{}", PORT.load(Ordering::Relaxed)));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Err("The voice is taking too long to start. Give it another minute and try again.".into())
}

/// At launch, when this is the chosen voice: get the server loading in the background.
pub fn warm_up() {
    std::thread::spawn(|| {
        if ready() && codes_path().is_file() {
            if let Err(e) = start_service() {
                log(&format!("warm-up: {e}"));
            }
        }
    });
}

pub fn shutdown() {
    pause();
    stop_service();
}

/// Text in pieces of at most `max` characters, split after sentence ends (or, for one very long sentence, at spaces).
fn pieces(text: &str, max: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut sentences: Vec<String> = vec![];
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if matches!(ch, '.' | '!' | '?' | '\n' | '…') {
            sentences.push(std::mem::take(&mut cur));
        }
    }
    sentences.push(cur);
    for s in sentences.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let mut s = s.to_string();
        while s.chars().count() > max {
            let cut: String = s.chars().take(max).collect();
            let at = cut.rfind(' ').filter(|&i| i > 0).unwrap_or(cut.len());
            out.push(s[..at].trim().to_string());
            s = s[at..].trim().to_string();
        }
        match out.last_mut() {
            Some(last) if last.chars().count() + 1 + s.chars().count() <= max && !last.is_empty() => {
                last.push(' ');
                last.push_str(&s);
            }
            _ if !s.is_empty() => out.push(s),
            _ => {}
        }
    }
    out
}

/// Speak `text` in the active character's copied voice: (WAV bytes, mime).
pub fn speak(text: &str) -> Result<(Vec<u8>, &'static str), String> {
    let codes = match read_codes(&codes_path()) {
        Ok(c) => c,
        Err(_) if !codes_path().exists() => return Err("Convert this character's voice first (Settings -> Voice).".into()),
        Err(e) => return Err(format!("This character's converted voice is damaged ({e}); convert it again in Settings -> Voice.")),
    };
    let mut wavs = vec![];
    for piece in pieces(text, MAX_PIECE) {
        let body = json!({
            "text": piece, "stream": false, "format": "wav",
            "speaker_mode": "reference", "speaker_reference_codes": codes,
            "speaker_cfg_scale": GUIDANCE,
            "condition_values": {"loudness": LOUDNESS_LUFS, "fmax": FMAX_HZ},
            "headroom_db": 0,
        });
        wavs.push(generate(&body)?);
    }
    tts::join_wavs(&wavs).map(|w| (w, "audio/wav"))
}

fn generate(body: &Value) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for _ in 0..2 {
        let url = ensure_service(Duration::from_secs(120))?;
        match net::post_json(Profile::Model, &format!("{url}/v2/generate"), &[], body) {
            Ok(mut r) if net::status(&r) == 200 => return net::bytes(&mut r, 64 << 20).map_err(|e| e.to_string()),
            Ok(mut r) => {
                let code = net::status(&r);
                let t = net::text(&mut r);
                last = serde_json::from_str::<Value>(&t).ok().and_then(|v| v["error"].as_str().or(v["detail"].as_str()).map(String::from)).unwrap_or(format!("HTTP {code}"));
                if code == 400 {
                    break; // the request itself is wrong: a restart won't help
                }
            }
            Err(e) => last = e.kind().into(),
        }
        stop_service();
    }
    Err(format!("The voice couldn't speak that ({}).", last.chars().take(200).collect::<String>()))
}

// ---------------------------------------------------------------- what the settings page shows
pub fn status() -> Value {
    let st = settings::load();
    let about: Value = std::fs::read_to_string(voice_file("zonos3.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let fish_id = settings::s(&st, &["voice", "fish_reference_id"]).trim().to_string();
    json!({
        "cpu_ok": cpu_ok(),
        "programs": bin_dir().is_some(),
        "installed": have("speak"),
        "copier": have("copy"),
        "speak_gb": (part_bytes("speak") as f64 / 1e9 * 10.0).round() / 10.0,
        "copy_gb": (part_bytes("copy") as f64 / 1e9 * 10.0).round() / 10.0,
        "free_gb": (sys::disk_free(&paths::components_dir()) as f64 / 1e9).round(),
        "folder": root(),
        "job": *JOB.lock().unwrap(),
        "service": service_status(),
        "voice": {"ready": codes_path().is_file(), "about": about,
                  // copied from a Fish voice that has since been changed in the Fish Audio section
                  "stale": about["source"] == "fish" && about["fish_reference_id"].as_str().is_some_and(|f| f != fish_id)},
        "sources": {"fish": !fish_id.is_empty() && !keystore::get_secret("fish").is_empty(), "fish_id": !fish_id.is_empty(),
                    "designed": tts::reference_path(&st).is_some()},
        "log_file": log_path(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn npy(header: &str, data: &[u8]) -> Vec<u8> {
        let mut h = header.to_string();
        while (10 + h.len() + 1) % 64 != 0 {
            h.push(' ');
        }
        h.push('\n');
        let mut b = b"\x93NUMPY\x01\x00".to_vec();
        b.extend_from_slice(&(h.len() as u16).to_le_bytes());
        b.extend_from_slice(h.as_bytes());
        b.extend_from_slice(data);
        b
    }

    #[test]
    fn reads_reference_codes() {
        let data: Vec<u8> = [1i32, 2, 3, 4095, 0, 7].iter().flat_map(|x| x.to_le_bytes()).collect();
        let b = npy("{'descr': '<i4', 'fortran_order': False, 'shape': (2, 3), }", &data);
        assert_eq!(parse_npy(&b).unwrap(), vec![vec![1, 2, 3], vec![4095, 0, 7]]);
        let data8: Vec<u8> = [5i64, 6].iter().flat_map(|x| x.to_le_bytes()).collect();
        assert_eq!(parse_npy(&npy("{'descr': '<i8', 'fortran_order': False, 'shape': (1, 2), }", &data8)).unwrap(), vec![vec![5, 6]]);
        assert!(parse_npy(&npy("{'descr': '<f4', 'fortran_order': False, 'shape': (1, 1), }", &[0; 4])).is_err());
        assert!(parse_npy(&npy("{'descr': '<i4', 'fortran_order': False, 'shape': (2, 3), }", &data[..8])).is_err());
        assert!(parse_npy(b"RIFF....").is_err());
    }

    #[test]
    fn splits_long_text_at_sentences() {
        assert_eq!(pieces("Hi. How are you?", 280), vec!["Hi. How are you?"]);
        let long = "One two three. ".repeat(40);
        let p = pieces(&long, 100);
        assert!(p.len() > 1 && p.iter().all(|x| x.chars().count() <= 100 && x.ends_with('.')), "{p:?}");
        let word = "word ".repeat(100);
        assert!(pieces(&word, 50).iter().all(|x| x.chars().count() <= 50 && !x.is_empty()));
        assert!(pieces("   ", 50).is_empty());
    }

    #[test]
    fn the_copy_script_is_about_45_seconds() {
        let words = COPY_SCRIPT.split_whitespace().count();
        assert!((100..=140).contains(&words), "{words} words");
    }

    #[test]
    fn models_are_pinned() {
        assert!(MODELS.iter().all(|m| m.sha256.len() == 64 && m.size > 0));
        assert_eq!(REVISION.len(), 40);
    }
}
