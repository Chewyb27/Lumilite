//! Strata (github.com/Niko1221/Strata, MIT): a second engine for Qwen4 35B-A3B, on the same model files.
//!
//! Strata keeps the experts that are read most on the graphics card and runs the rest on the processor with its own
//! kernels. On an RTX 3060 Ti + Ryzen 9 5950X it wrote 82 tokens/s where llama-server wrote 26, and 77 tokens/s with
//! 112K tokens in the context (2026-12-10).
//!
//! What gets installed: Strata's Control (its `strata` command, with a Python of its own) and one engine package,
//! both from the project's GitHub releases, pinned here by size and SHA-256, into components\strata. Nothing else of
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

/// Control's release. It runs newer engines too, so it stays behind on purpose: from v0.2.45 on it tells model files
/// apart by a checksum of the whole file, so it would write the prepared copies (26 GB) again and read the model
/// through at every start.
const RELEASE: &str = "v0.2.42";
/// The engine package's release and version: its folder is named after the version. Only what gets downloaded: Strata
/// fetches newer ones itself at a start and removes the oldest, so what is installed is looked up (released_engine).
/// Lumi's own build (scripts/strata_lumi.json) takes its libraries from this same version.
const ENGINE_RELEASE: &str = "v0.2.45";
const ENGINE_VERSION: &str = "0.1.97";

struct Asset {
    release: &'static str,
    name: &'static str,
    bytes: u64,
    sha256: &'static str,
}

const CONTROL: Asset = Asset { release: RELEASE, name: "strata-control-0.1.94-windows-x86_64.zip", bytes: 65_528_637,
                               sha256: "2563b53eba1749e26c483614ba6e139c57328044668b54806899ec9eb6886bcd" };
/// CUDA 13 needs an NVIDIA driver of 580.65 or newer (the package's own minimum); older ones get the CUDA 12 build.
const ENGINE_CUDA13: Asset = Asset { release: ENGINE_RELEASE, name: "strata-q4-lite-0.1.97-windows-x86_64-cuda-cuda13.tar.gz", bytes: 698_015_380,
                                     sha256: "9f12d783314c5b22b24a09bd3399d56f12bcc6e2a28fcf00f2ff84807d131953" };
const ENGINE_CUDA12: Asset = Asset { release: ENGINE_RELEASE, name: "strata-q4-lite-0.1.97-windows-x86_64-cuda-cuda12.tar.gz", bytes: 1_196_967_881,
                                     sha256: "701b6703f7b18d057d29ee6666c78139088c61153a64d60634166fc9f6b14bcf" };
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
    components().join(ENGINE_DIR).join(format!("{ENGINE_VERSION}-windows-x86_64-cuda-{variant}"))
}
/// An engine package's manifest (engine-component.json), if the folder is a whole one.
pub fn engine_manifest(dir: &Path) -> Option<Value> {
    let v: Value = serde_json::from_str(std::fs::read_to_string(dir.join("engine-component.json")).ok()?.trim_start_matches('\u{feff}')).ok()?;
    dir.join(v["entrypoint"].as_str().unwrap_or("strata.exe")).is_file().then_some(v)
}
/// The folder name of the newest released engine for `build` in `engines`, whatever its version.
fn released_engine(engines: &Path, build: &str) -> Option<String> {
    let version = |v: &Value| -> Vec<u32> { v["version"].as_str().unwrap_or("").split(['.', '-', '+']).map(|n| n.parse().unwrap_or(0)).collect() };
    std::fs::read_dir(engines).ok()?.flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let v = if name.starts_with('.') { None } else { engine_manifest(&e.path()) }?;
            (v["local"] != true && v["backend"] == "cuda" && v["variant"] == build).then(|| (version(&v), name))
        })
        .max()
        .map(|(_, name)| name)
}
/// Whether Lumi's own build of the engine is the one in use (strata_lumi.rs; personal editions only).
fn own_engine() -> bool {
    #[cfg(feature = "lumi")]
    return crate::strata_lumi::is_chosen(&components().join(ENGINE_DIR));
    #[cfg(not(feature = "lumi"))]
    false
}
/// The engine folder chosen by name among those in `engines`, if any: "strata components use" writes it, in the folder
/// above (shapes/q4_lite/.updates). With none Strata takes the newest released one.
pub fn chosen_engine(engines: &Path) -> Option<String> {
    let t = std::fs::read_to_string(engines.parent()?.join(".updates").join("state.json")).ok()?;
    let v: Value = serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()?;
    v["engine"]["pinned"].as_str().map(str::to_string)
}
/// Before a start: have Strata use Lumi's own build where there is one for this PC (personal editions), else the
/// newest released one, also where the other edition or an earlier start had chosen hers or an older one (a choice stays
/// until it is changed, so a version Strata fetched since would never be used). Whatever goes wrong with hers leaves the
/// released engine in use.
fn choose_engine() {
    /// The exit code of `strata components use` while a model runs.
    const ENGINE_IN_USE: i32 = 7;
    let (engines, b) = (components().join(ENGINE_DIR), build());
    let pick = |name: &str| -> Result<(), String> {
        let args = ["components", "use", "--family", "shape:q4_lite", name].map(String::from);
        let ask = || sys::run_capture(command(&args), Duration::from_secs(60)).map_err(|e| e.to_string());
        let mut o = ask()?;
        if o.code == Some(ENGINE_IN_USE) {
            // the model that is being restarted: Strata changes engines only while none runs
            let s = sys::run_capture(command(&["launch".into(), "--stop".into()]), Duration::from_secs(STOP_SECS));
            log(&format!("stopped, to change the engine: {}", s.map(|s| last_line(&s.stdout).unwrap_or_default()).unwrap_or_else(|e| e.to_string())));
            o = ask()?;
        }
        if o.code == Some(0) { Ok(()) } else { Err(last_line(&o.stderr).or_else(|| last_line(&o.stdout)).unwrap_or_default()) }
    };
    #[cfg(feature = "lumi")]
    if crate::strata_lumi::use_now(&settings::load(), &engines, &b) {
        let r = crate::strata_lumi::add(&engines).and_then(|name| if chosen_engine(&engines).as_deref() == Some(&name) { Ok(()) } else { pick(&name) });
        match r {
            Ok(()) => return log("using Lumi's own build of the engine"),
            Err(e) => log(&format!("Lumi's own build can't be used: {e}")),
        }
    }
    let Some(official) = released_engine(&engines, &b) else { return };
    // by its name: "newest" goes by the folder's name between two of one version, and that is hers
    if chosen_engine(&engines).is_some_and(|c| c != official) {
        match pick(&official) {
            Ok(()) => log(&format!("using the released engine {official}")),
            Err(e) => log(&format!("couldn't change to the released engine {official}: {e}")),
        }
    }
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
        && released_engine(&components().join(ENGINE_DIR), &b).is_some()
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
    /// What guesses the next tokens for the model to check (DRAFTERS).
    pub drafter: &'static str,
    /// The conversation memory format (`strata launch --kv`): "" means Strata's own default.
    pub kv_mode: String,
    /// Allocate the conversation memory as it grows (`--kv-grow`, a flag with no value).
    pub kv_grow: bool,
    /// Lumi's own build only: short and middling prompts are read in one pass too (READ_IN_ONE_PASS).
    pub one_pass: bool,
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

/// "dflash2": the DFlash2 drafter, a file of its own (0.4 GB of graphics memory, up to 6 tokens ahead); used once it is
/// downloaded, the model's own head until then. "builtin": the MTP head inside the model file (2 ahead, next to no
/// graphics memory). "sidecar": Strata's separate MTP file (3 ahead, about 1 GB: on an 8 GB card it pushed 1.1 GB of
/// experts off the card and replies fell from 81 to 60 tokens/s).
pub const DRAFTERS: &[&str] = &["dflash2", "builtin", "sidecar"];

/// The drafter a saved setup asks for. Settings from before there was a choice only say whether the sidecar was on.
fn drafter_of(s: &Value) -> &'static str {
    match s["drafter"].as_str() {
        Some(d) => DRAFTERS.iter().find(|k| **k == d).copied().unwrap_or("dflash2"),
        None if s["mtp_sidecar"].as_bool() == Some(true) => "sidecar",
        None => "dflash2",
    }
}

/// Where the DFlash2 drafter is, under `data` (the llama folder): Strata looks for it beside the prepared models.
fn drafter_dir(data: &Path) -> PathBuf {
    data.join("dflash2")
}
/// Strata writes `<pack>.ok` once it has checked a pack, and only uses one that has it.
pub fn drafter_ready(data: &Path) -> bool {
    std::fs::read_dir(drafter_dir(data)).is_ok_and(|d| {
        d.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with("qwen4-35b-a3b-dflash2") && n.ends_with(".pack") && e.path().with_file_name(format!("{n}.ok")).is_file()
        })
    })
}
/// Graphics memory left free unless another amount was chosen. 640 MiB held about 150 more experts on an 8 GB card than
/// 1 GB did, and replies were about a fifth faster.
pub const DEFAULT_RESERVE_MIB: u32 = 640;
/// What the drafter is to download (RadixArk/Qwen4-35B-A3B-Dflash2, Apache-2.0; pinned and checked by Strata itself).
const DRAFTER_BYTES: u64 = 790_000_000;

/// The switch in Lumi's build of the engine that has prompts from this many tokens read in one pass over the layers, as it
/// reads long ones anyway: 1K-4K tokens 20-70% faster on a 3060 Ti. The processor takes no share of the experts then, so
/// answers can be worded differently; 160 texts read both ways showed no loss of quality (2026-12-29). The released engine
/// doesn't know it and ignores it.
const READ_IN_ONE_PASS: (&str, &str) = ("STRATA_PREFILL_ONE_PASS", "200");

impl Opts {
    pub fn from_settings(st: &Value) -> Opts {
        let s = &st["local"]["strata"];
        let threads = sys::cpu_threads();
        let max = physical_cores(threads).saturating_sub(1).max(1);
        Opts {
            workers: s["workers"].as_u64().map(|w| w as u32).unwrap_or_else(|| default_workers(threads)).clamp(1, max),
            vram_reserve_mib: s["vram_reserve_mib"].as_u64().map(|v| v as u32).unwrap_or(DEFAULT_RESERVE_MIB).clamp(512, 4096),
            drafter: drafter_of(s),
            kv_mode: s["kv_mode"].as_str().unwrap_or("").trim().to_string(),
            kv_grow: s["kv_grow"].as_bool().unwrap_or(false),
            one_pass: s["one_pass"].as_bool().unwrap_or(false),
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
        "qwen4-35b-a3b-q5km" => "UD-Q5_K_XL".into(),
        #[cfg(feature = "lumi")]
        "qwen4-35b-a3b-uncensored-q5kxl" => "UD-Q5_K_XL".into(),
        _ => quant_folder(m).to_uppercase(),
    }
}

/// The name a model that isn't one of Strata's own builds is listed under. With it Strata gives the files a run config
/// and an expert table of their own, so they never mix with the official build of the same size.
fn custom_label(m: &local_plan::Model) -> Option<&'static str> {
    match m.id {
        #[cfg(feature = "lumi")]
        "qwen4-35b-a3b-uncensored-q5kxl" => Some("Qwen4 35B-A3B Uncensored Q5_K_XL"),
        _ => None,
    }
}

/// What Strata writes for a model on its first start, under `data` (the llama folder): the prepared copy and the expert
/// table. A model that isn't one of Strata's own builds has its copy in a folder of its own inside the size's (since
/// v0.2.42; before that it took the size's own place, see tidy_prepared).
pub fn prepared_dirs(m: &local_plan::Model, data: &Path) -> Option<(PathBuf, PathBuf)> {
    if !supports(m.id) {
        return None;
    }
    let size = strata_size(m);
    let by_size = data.join("models").join(FAMILY).join("prepared").join(&size);
    // Strata's own naming (strata_control/custom_models.py): a label becomes lower-case words joined by dashes, 40 at most
    let (prepared, pack) = match custom_label(m) {
        Some(l) => {
            let words: Vec<String> = l.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
            let tag = format!("{FAMILY}-custom-{}", words.join("-").chars().take(40).collect::<String>().trim_matches('-'));
            (by_size.join(&tag), tag)
        }
        None => (by_size, format!("{FAMILY}-{}", size.to_lowercase())),
    };
    Some((prepared, data.join("packs").join(pack)))
}

/// The prepared copy's file name for a model, and the stamp Strata puts beside it when the copy is done.
fn trunk_names(m: &local_plan::Model) -> (String, String) {
    let t = format!("trunk40-{}.gguf", strata_size(m));
    let s = format!("{t}.prepared.json");
    (t, s)
}

/// The size of the file a prepared copy was made from, by its stamp.
fn made_from(stamp: &Path) -> Option<(u64, String)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(stamp).ok()?).ok()?;
    Some((v["source"]["size"].as_u64()?, v["source"]["digest"].as_str()?.to_string()))
}

/// How Strata tells one model file from another (strata_control/prepared_files.py source_identity): its size, and a
/// SHA-256 of that and its first and last MiB.
fn identity(file: &Path) -> std::io::Result<(u64, String)> {
    use sha2::Digest;
    use std::io::{Read, Seek, SeekFrom};
    const MIB: u64 = 1 << 20;
    let mut f = std::fs::File::open(file)?;
    let size = f.metadata()?.len();
    let mut h = sha2::Sha256::new();
    h.update(size.to_string().as_bytes());
    let mut buf = Vec::new();
    f.by_ref().take(MIB).read_to_end(&mut buf)?;
    h.update(&buf);
    if size > 2 * MIB {
        buf.clear();
        f.seek(SeekFrom::Start(size - MIB))?;
        f.take(MIB).read_to_end(&mut buf)?;
        h.update(&buf);
    }
    Ok((size, h.finalize().iter().map(|b| format!("{b:02x}")).collect()))
}

/// Before a start: put the prepared copy in order, so Strata neither trips over it nor makes another 26 GB for nothing.
///
/// A copy that was being written when the start was stopped is a piece of one. Strata takes it for whole and then can't
/// read it, on every start from then on, so a piece is removed. Strata's stamp says "version 1" or later beside a copy
/// it finished. Without that (a piece, or a copy from before there were stamps) the size tells: a whole one is the model
/// file without its draft layer, 97% of it here. And the copy an earlier Strata made of this very model in the size's folder is moved
/// to where Strata looks for it now.
fn tidy_prepared(m: &local_plan::Model, model_file: &Path, data: &Path) -> std::io::Result<()> {
    let Some((dir, _)) = prepared_dirs(m, data) else { return Ok(()) };
    let (trunk, stamp) = trunk_names(m);
    let whole = std::fs::metadata(model_file)?.len();
    let here = dir.join(&trunk);
    let finished = |stamp: &Path| std::fs::read_to_string(stamp).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["version"].as_u64().unwrap_or(0) >= 1);
    if !finished(&dir.join(&stamp)) && here.metadata().is_ok_and(|x| x.len() < whole / 10 * 9) {
        log("removing a prepared copy that was never finished");
        let _ = std::fs::remove_file(dir.join(&stamp));
        std::fs::remove_file(&here)?;
    }
    let before = dir.parent().map(Path::to_path_buf).unwrap_or_default();
    if custom_label(m).is_some() && !here.exists() && before.join(&trunk).metadata().is_ok_and(|x| x.len() >= whole / 10 * 9)
        && made_from(&before.join(&stamp)) == Some(identity(model_file)?)
    {
        std::fs::create_dir_all(&dir)?;
        std::fs::rename(before.join(&trunk), &here)?;
        std::fs::rename(before.join(&stamp), dir.join(&stamp))?;
        log("moved the prepared copy to where this Strata looks for it");
    }
    Ok(())
}

/// The prepared files to delete with a model: its folder, or only the files in it when another downloaded model
/// (`others`) has its own inside, or nothing when one uses the same folder.
pub fn prepared_to_delete(m: &local_plan::Model, data: &Path, others: &[&local_plan::Model]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let Some((prepared, pack)) = prepared_dirs(m, data) else { return (vec![], vec![]) };
    let theirs: Vec<PathBuf> = others.iter().filter(|o| o.id != m.id).filter_map(|o| Some(prepared_dirs(o, data)?.0)).collect();
    let (mut files, mut dirs) = (vec![], vec![pack]);
    if theirs.contains(&prepared) {
        return (files, dirs);
    }
    if theirs.iter().any(|t| t.starts_with(&prepared)) {
        files.extend(std::fs::read_dir(&prepared).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()));
    } else {
        dirs.push(prepared.clone());
    }
    // one an earlier Strata made of this model, not moved yet (tidy_prepared)
    let (trunk, stamp) = trunk_names(m);
    let before = prepared.parent().map(Path::to_path_buf).unwrap_or_default();
    if custom_label(m).is_some() && made_from(&before.join(&stamp)).is_some_and(|(size, _)| size == m.bytes) {
        files.extend([before.join(trunk), before.join(stamp)]);
    }
    (files, dirs)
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
    match o.drafter {
        // never beside "--mtp off": Strata takes that as no drafter at all and says nothing
        // 0.5: how sure the drafter has to be to go on guessing (measured on a 3060 Ti; Strata's own is 0.35)
        "dflash2" => push(&["--drafting", "dflash2", "--set", "draft-conf=0.5"]),
        // For Qwen4 "--mtp" is only the sidecar: off still drafts, with the head inside the model file (--spec 2). Strata's
        // own default is the sidecar once it has made one, so it is always said.
        d => push(&["--mtp", if d == "sidecar" { "on" } else { "off" }]),
    }
    if !o.kv_mode.is_empty() {
        push(&["--kv", &o.kv_mode]);
    }
    if o.kv_grow {
        push(&["--kv-grow"]);
    }
    if !o.kv_grow && !o.extra_args.contains("vram-elastic") { // Strata can only do one of the two
        push(&["--set", "vram-elastic=on"]);
    }
    push(&["--restart", "--yes", "--no-tui"]);
    a.extend(memory_sets(&o.extra_args));
    // Whatever else was typed in Settings -> This PC, after Lumilite's own flags so it can be checked against them
    if !o.extra_args.is_empty() {
        a.extend(shell_words(&o.extra_args));
    }
    a
}

/// How Strata shares this PC's memory (docs/local_models.md, "Memory and conversations").
///
/// Left alone, Strata keeps 8 GB of memory free on Windows and applies that to two things at once: whether its copy of
/// the experts is loaded (without it, words come at 7-37 tokens/s instead of 60), and whether a conversation is kept
/// when another one comes in. With Q5 on a 48 GB PC the second almost never happened: one 600-token side job (a title,
/// an approval check) dropped a 45K-token conversation, and the next step read all of it again (34 s, 79 times in one
/// session's log). So: a smaller floor, a fixed budget for kept conversations, and side jobs that don't take a place.
pub fn memory_sets(extra_args: &str) -> Vec<String> {
    [("ram-keep-gib", RAM_KEEP_GIB), ("conversation-cache-mib", KEPT_CONVERSATIONS_MIB), ("conversation-cache-min-free-mib", 2048),
     ("conversation-cache-slots", 8), ("conversation-cache-min-tokens", SIDE_JOB_TOKENS),
     // Strata writes the conversations that no longer fit in memory to the disk unless told not to. Chats stay in memory.
     ("conversation-spill-mib", 0),
     // the experts on the card in pieces of 128 MB, so the guard can hand some back
     ("vram-segment-mib", 128)]
        .iter()
        // what was typed in Settings -> This PC wins
        .filter(|(k, _)| !extra_args.contains(k))
        .flat_map(|(k, v)| ["--set".to_string(), format!("{k}={v}")])
        .collect()
}
/// Memory (GiB) left for Windows and other programs once the experts are loaded.
const RAM_KEEP_GIB: u32 = 4;
/// Memory for conversations kept while another one runs. A 45K-token one is about 0.5 GB plus its checkpoints.
const KEPT_CONVERSATIONS_MIB: u32 = 3072;
/// A conversation shorter than this isn't kept: reading it again takes about a second.
const SIDE_JOB_TOKENS: u32 = 1000;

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
    let total = download_bytes(e);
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

/// Everything "Download Strata" fetches: Control, the engine, and the drafter when it isn't here yet.
fn download_bytes(engine: &Asset) -> u64 {
    CONTROL.bytes + engine.bytes + if drafter_ready(&crate::local_server::root()) { 0 } else { DRAFTER_BYTES }
}

/// Fetch the DFlash2 drafter with Strata's own command, which knows the revision and checksums and packs it.
fn fetch_drafter(on_bytes: &dyn Fn(u64)) -> Result<(), String> {
    let data = crate::local_server::root();
    if drafter_ready(&data) {
        return Ok(());
    }
    log("downloading the DFlash2 drafter");
    let size = local_plan::CATALOG.iter().find(|m| supports(m.id)).map(strata_size).unwrap_or_default();
    let args: Vec<String> = ["drafting", "fetch", "--family", FAMILY, "--model", &size, "--mode", "dflash2", "--data-dir",
                             &data.to_string_lossy(), "--output", "jsonl"].iter().map(|s| s.to_string()).collect();
    let mut c = command(&args);
    c.env_remove("STRATA_NO_ACQUIRE"); // the one command that may download: the person asked for it
    let on_out = |t: &str| {
        for v in t.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            if v["event"] == "progress" && v["total"].as_u64().unwrap_or(0) > 1_000_000 {
                on_bytes(v["done"].as_u64().unwrap_or(0).min(DRAFTER_BYTES));
            }
        }
    };
    let o = sys::run_capture_live(c, Duration::from_secs(3600), &CANCEL_DL, Some(&on_out)).map_err(|e| e.to_string())?;
    if o.cancelled {
        return Err("paused".into());
    }
    if o.code != Some(0) || !drafter_ready(&data) {
        let said = o.stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok()?["error"]["message"].as_str().map(str::to_string));
        return Err(said.or_else(|| last_line(&o.stderr)).unwrap_or_else(|| "the drafter didn't arrive".into()));
    }
    Ok(())
}

fn run_install(b: &str) -> Result<(), String> {
    let dl = root().join("dl");
    let e = engine_asset(b);
    let set = |n: u64| JOB.lock().unwrap()["done"] = json!(n);
    let mut base = 0;
    for a in [&CONTROL, e] {
        log(&format!("downloading {}", a.name));
        let url = format!("https://github.com/Niko1221/Strata/releases/download/{}/{}", a.release, a.name);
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
    log(&format!("Strata {RELEASE} with engine {ENGINE_VERSION} ({b}) installed"));
    // Strata works without it, only slower, so a drafter that can't be had is no failed install
    match fetch_drafter(&|n| set(base + n)) {
        Err(e) if e == "paused" => return Err(e),
        Err(e) => log(&format!("no DFlash2 drafter: {e}")),
        Ok(()) => {}
    }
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
    let mut o = Opts::from_settings(&settings::load());
    if o.drafter == "dflash2" && !drafter_ready(&crate::local_server::root()) {
        log("the DFlash2 drafter isn't here: drafting with the model's own head");
        o.drafter = "builtin";
    }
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
    if let Err(e) = tidy_prepared(m, &crate::local_server::model_file(m), &crate::local_server::root()) {
        log(&format!("couldn't put the prepared copy in order: {e}"));
    }
    let args = launch_args(&model_dir, m.id, ctx, port, vision, &o, threads);
    let generation = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    CANCEL_START.store(false, Ordering::Relaxed);
    *ST.lock().unwrap() = State { phase: "starting", port, model: m.id, progress: "Starting Strata…".into(), error: String::new(), vision: vision.is_some() };
    let stop_first = reads_otherwise(read_run().as_ref(), o.one_pass);
    let _ = std::fs::write(run_file(), json!({"port": port, "model": m.id, "vision": vision.is_some(), "one_pass": o.one_pass}).to_string());
    let _ = std::fs::write(launch_log(), format!("$ strata {}\n", args.join(" ")));
    log(&format!("starting: strata {}", args.join(" ")));
    std::thread::spawn(move || run_launch(generation, args, port, o.one_pass, stop_first));
    Ok(())
}

/// The last line `strata launch` printed that says something (it redraws progress lines with carriage returns).
fn last_line(text: &str) -> Option<String> {
    text.split(['\r', '\n']).map(str::trim).filter(|l| !l.is_empty()).last().map(|l| l.chars().take(160).collect())
}

/// Whether the Strata in run.json was started with the other READ_IN_ONE_PASS (or it doesn't say). `strata launch
/// --restart` compares only its own arguments, so it would leave that one running and the choice would do nothing.
fn reads_otherwise(run: Option<&Value>, one_pass: bool) -> bool {
    run.is_some_and(|v| v["one_pass"].as_bool() != Some(one_pass))
}

fn run_launch(generation: u64, args: Vec<String>, port: u16, one_pass: bool, stop_first: bool) {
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
    if stop_first {
        let o = sys::run_capture(command(&["launch".into(), "--stop".into()]), Duration::from_secs(STOP_SECS));
        log(&format!("stopped, to change how prompts are read: {}", o.map(|o| last_line(&o.stdout).unwrap_or_default()).unwrap_or_else(|e| e.to_string())));
        if !current() {
            return;
        }
    }
    choose_engine();
    if !current() {
        return; // stopped, or started again, meanwhile
    }
    // the first start prepares a 16 GB copy of the model: give it time
    let launch_command = || {
        let mut c = command(&args);
        c.env_remove(READ_IN_ONE_PASS.0);
        if one_pass {
            c.env(READ_IN_ONE_PASS.0, READ_IN_ONE_PASS.1);
        }
        c
    };
    let launch = || sys::run_capture_live(launch_command(), Duration::from_secs(1800), &CANCEL_START, Some(&on_out));
    #[allow(unused_mut)]
    let mut r = launch();
    if !current() {
        return;
    }
    #[cfg(feature = "lumi")]
    if own_engine() && !r.as_ref().is_ok_and(|o| o.cancelled || (o.code == Some(0) && loaded(port))) {
        log(&format!("Lumi's own build didn't start ({}): starting the released engine", r.as_ref().map(|o| last_line(&o.stderr).unwrap_or_default()).unwrap_or_else(|e| e.to_string())));
        crate::strata_lumi::failed();
        choose_engine();
        r = launch();
        if !current() {
            return;
        }
    }
    let mut st = ST.lock().unwrap();
    match r {
        Ok(o) if o.cancelled => st.phase = "stopped",
        Ok(o) if o.code == Some(0) && loaded(port) => {
            st.phase = "ready";
            st.progress.clear();
            log(&format!("ready on port {port}"));
            std::thread::spawn(move || guard(generation, port));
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

/// How long stopping it may take.
const STOP_SECS: u64 = 90;

/// Stop Strata if Lumilite started it (or found it running). Waits until it has stopped.
pub fn stop() {
    let was = ST.lock().unwrap().phase;
    if !run_file().is_file() && was == "stopped" {
        return;
    }
    GEN.fetch_add(1, Ordering::SeqCst);
    CANCEL_START.store(true, Ordering::Relaxed);
    // a Lumilite opened meanwhile waits for this (adopt) instead of using an engine that is about to go
    if let Some(mut v) = read_run() {
        v["stopping"] = json!(now_secs());
        let _ = std::fs::write(run_file(), v.to_string());
    }
    if installed() {
        let o = sys::run_capture(command(&["launch".into(), "--stop".into()]), Duration::from_secs(STOP_SECS));
        log(&format!("stopped: {}", o.map(|o| last_line(&o.stdout).unwrap_or_default()).unwrap_or_else(|e| e.to_string())));
    }
    let _ = std::fs::remove_file(run_file());
    let mut st = ST.lock().unwrap();
    st.phase = "stopped";
    st.progress.clear();
    st.error.clear();
}

fn read_run() -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(run_file()).ok()?).ok()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Whether the Strata in run.json is being stopped right now. The mark counts for as long as a stop may take, so one
/// left behind by an app that was ended halfway holds nobody up for good.
fn being_stopped(run: &Value, now: u64) -> bool {
    run["stopping"].as_u64().is_some_and(|t| now < t + STOP_SECS + 5)
}

/// At launch: a Strata still serving from the last session (Lumilite closed without stopping it) is used again. One
/// that the closing app is still stopping isn't: this waits until it's gone.
pub fn adopt() -> bool {
    let v = loop {
        let Some(v) = read_run() else { return false };
        if !being_stopped(&v, now_secs()) {
            break v;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let port = v["port"].as_u64().unwrap_or(0) as u16;
    let model = local_plan::CATALOG.iter().find(|m| m.id == v["model"].as_str().unwrap_or("")).map(|m| m.id).unwrap_or("qwen4-35b-a3b");
    if !loaded(port) {
        let _ = std::fs::remove_file(run_file());
        return false;
    }
    *ST.lock().unwrap() = State { phase: "ready", port, model, progress: String::new(), error: String::new(), vision: v["vision"] == true };
    log(&format!("found Strata serving on port {port}"));
    let generation = GEN.load(Ordering::SeqCst);
    std::thread::spawn(move || guard(generation, port));
    true
}

// ---------------------------------------------------------------- making room for other programs

/// What the guard knows of Strata's cache, as its last answer said.
#[derive(Debug, Default)]
struct Room {
    /// Graphics memory free as Strata's own process sees it (Windows gives each program its own figure).
    own: i64,
    slots: i64,
    full: i64,
    /// Looks in a row at which there was room to grow.
    wide: u8,
    /// What was free when Strata had nothing left to give: not asked again until that changes.
    spent: Option<i64>,
}

impl Room {
    /// The `reserve_mib` to ask Strata for so that `keep` MiB of the card stay free, now that `card` are; None: leave it.
    fn ask(&mut self, card: i64, keep: i64) -> Option<i64> {
        if self.spent.is_some_and(|c| (card - c).abs() < 128) {
            return None;
        }
        self.spent = None;
        if card < keep - 64 {
            self.wide = 0;
            return Some(self.own + keep - card);
        }
        if self.slots < self.full && card > keep + 256 {
            self.wide += 1;
            if self.wide >= 3 {
                self.wide = 0; // whatever left has been gone for three looks
                return Some((self.own - (card - keep)).max(0));
            }
        } else {
            self.wide = 0;
        }
        None
    }

    /// Strata's answer to it. Returns whether the number of experts on the card changed.
    fn answered(&mut self, r: &Value, card: i64, keep: i64) -> bool {
        let was = self.slots;
        let n = |k: &str| r[k].as_i64().unwrap_or(0);
        (self.own, self.slots, self.full) = (n("vram_free_mib"), n("expert_slots"), n("expert_slots_full"));
        if self.slots == was && card < keep - 64 {
            self.spent = Some(card);
        }
        self.slots != was
    }
}

/// While Strata runs: look at the card once a second and have Strata hand experts back when a game, Blender or a voice
/// takes graphics memory, and take them again once it's gone. Strata can resize (POST /v1/vram) but never does so by
/// itself, and when the card overflows Windows moves its memory out from under it: measured on a 3060 Ti with another
/// program taking 1.2 GB, 3-9 tokens/s instead of 60, and once the engine stopped altogether. With this, 44-48.
fn guard(generation: u64, port: u16) {
    if own_engine() {
        return; // it looks after this itself, before every request
    }
    let keep = Opts::from_settings(&settings::load()).vram_reserve_mib as i64;
    let ask = |reserve: i64| -> Option<Value> {
        // waits its turn behind a reply that is being written
        let mut r = net::post_json(Profile::Model, &format!("http://127.0.0.1:{port}/v1/vram"), &[], &json!({"reserve_mib": reserve})).ok()?;
        let v: Value = serde_json::from_str(&net::text(&mut r)).ok()?;
        v["expert_slots"].is_number().then_some(v)
    };
    let mut room = Room::default();
    let mut first = true;
    while GEN.load(Ordering::SeqCst) == generation {
        std::thread::sleep(Duration::from_secs(1));
        let Some(card) = sys::card_free_mb().map(|m| m as i64) else { return };
        let Some(reserve) = (if first { Some(keep) } else { room.ask(card, keep) }) else { continue };
        if GEN.load(Ordering::SeqCst) != generation {
            return;
        }
        let was = room.slots;
        match ask(reserve) {
            Some(v) => {
                if room.answered(&v, card, keep) && !first {
                    log(&format!("{card} MiB of graphics memory were free, keeping {keep}: experts on the card {was} -> {} of {}", room.slots, room.full));
                }
                first = false;
            }
            // stopping, or an engine that can't resize: try again now and then
            None => std::thread::sleep(Duration::from_secs(20)),
        }
    }
}

// ---------------------------------------------------------------- the part of a prompt that stays the same

/// The openings of recent requests: what their tools and thinking level were (a hash), and their leading system
/// messages. Only in memory, never logged or saved: private chats pass through here too.
struct Opening {
    kind: u64,
    system: Vec<String>,
}
const OPENINGS_KEPT: usize = 24;

#[derive(Default)]
struct Seen {
    openings: Vec<Opening>,
    /// The last request: its messages after the opening (hashes), and how many characters they were.
    last: Vec<u64>,
    last_size: usize,
}
static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);
/// A conversation longer than this after its opening (about 3,000 tokens) is worth keeping when another one comes in.
const LONG: usize = 12_000;

/// How far two openings are the same: every message (None), or up to this many characters of message `i`.
fn shared(a: &[String], b: &[String]) -> Option<(usize, usize)> {
    for (i, m) in a.iter().enumerate() {
        match b.get(i) {
            Some(n) if n == m => {}
            Some(n) => return Some((i, m.chars().zip(n.chars()).take_while(|(x, y)| x == y).count())),
            None => return Some((i, 0)),
        }
    }
    None
}

/// The request with the end of its fixed part marked (`strata_prefix`) when Strata answers at this address, else None.
///
/// Strata can go on from any point it kept, but by itself it keeps one after the tools and one after the newest
/// message. Lumi's newest message carries background that is gone from it the next time, so nothing after her tools
/// matched, and every message read her whole prompt again (1.6 s instead of 0.7 for 6,000 tokens). Marked, the
/// tools and system prompt are read once for each kind of request: her web chat, Discord, this app's own, each apart.
/// Where only the end differs from an earlier one (Discord, somebody else talking), the mark goes where they part.
///
/// One request goes unmarked: the one that leaves a long conversation for another. Strata takes a marked one that goes
/// on from the shared start for one of many short questions about the same text, and drops what is open: coming back to
/// 24,000 tokens then took 14-16 s. Unmarked it still goes on from that start, but puts the open conversation aside.
///
/// Not for Lumi's own build, which finds these points and keeps the conversation by itself.
pub fn mark_start(base_url: &str, body: &Value) -> Option<Value> {
    {
        let st = ST.lock().unwrap();
        if st.phase != "ready" || !base_url.contains(&format!(":{}/", st.port)) {
            return None;
        }
    }
    if body.get("strata_prefix").is_some() || own_engine() {
        return None;
    }
    let mark = start_of(body, &mut SEEN.lock().unwrap())?;
    let mut marked = body.clone();
    marked["strata_prefix"] = mark;
    Some(marked)
}

fn start_of(body: &Value, seen: &mut Seen) -> Option<Value> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let messages = body["messages"].as_array()?;
    let system: Vec<String> = messages.iter().take_while(|m| m["role"] == "system").map_while(|m| m["content"].as_str().map(str::to_string)).collect();
    if system.is_empty() || system.len() >= messages.len() {
        return None;
    }
    // whose request it is: a conversation goes on from messages the last request had (its oldest may have been dropped)
    let said: Vec<String> = messages[system.len()..].iter().map(|m| m["content"].to_string()).collect();
    let hashes: Vec<u64> = said.iter().map(|m| {
        let mut h = DefaultHasher::new();
        m.hash(&mut h);
        h.finish()
    }).collect();
    let leaves_a_long_one = seen.last_size > LONG && !seen.last.contains(&hashes[0]);
    (seen.last, seen.last_size) = (hashes, said.iter().map(|m| m.chars().count()).sum());
    let mut h = DefaultHasher::new();
    body["tools"].to_string().hash(&mut h);
    body["chat_template_kwargs"].to_string().hash(&mut h);
    let kind = h.finish();
    let size: usize = system.iter().map(|m| m.chars().count()).sum();
    // the longest start it has in common with another opening of its kind, if that is most of it
    let part = seen.openings.iter().filter(|o| o.kind == kind).filter_map(|o| shared(&system, &o.system))
        .max().filter(|(i, n)| *n > 0 && (system[..*i].iter().map(|m| m.chars().count()).sum::<usize>() + n) * 2 > size);
    let mark = match part {
        Some((i, n)) => json!({"message": i, "chars": n}),
        None => json!({"messages": system.len()}),
    };
    if !seen.openings.iter().any(|o| o.kind == kind && o.system == system) {
        if seen.openings.len() >= OPENINGS_KEPT {
            seen.openings.remove(0);
        }
        seen.openings.push(Opening { kind, system });
    }
    (!leaves_a_long_one).then_some(mark)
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
#[cfg(feature = "lumi")]
fn own_build(st: &Value, b: &str) -> Value {
    if crate::strata_lumi::available(&components().join(ENGINE_DIR), b) { json!({"picked": crate::strata_lumi::picked(st), "in_use": own_engine()}) } else { Value::Null }
}
#[cfg(not(feature = "lumi"))]
fn own_build(_: &Value, _: &str) -> Value {
    Value::Null
}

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
        "download_mb": if b.is_empty() { 0 } else { download_bytes(engine_asset(&b)) / 1_048_576 },
        "install": install_status(),
        "opts": {"workers": o.workers, "vram_reserve_mib": o.vram_reserve_mib, "drafter": o.drafter,
                 "kv_mode": o.kv_mode, "kv_grow": o.kv_grow, "one_pass": o.one_pass, "extra_args": o.extra_args},
        "drafter_ready": drafter_ready(&crate::local_server::root()),
        "default_reserve_mib": DEFAULT_RESERVE_MIB,
        "cores": physical_cores(threads),
        "default_workers": default_workers(threads),
        "release": RELEASE,
        "engine_version": ENGINE_VERSION,
        // the newest released engine here, which Strata may have fetched itself since
        "released_engine": released_engine(&components().join(ENGINE_DIR), &b).and_then(|n| n.split('-').next().map(str::to_string)),
        // Lumi's own build of the engine: null where there's none to choose (always so in the public edition)
        "own_build": own_build(&st, &b),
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
    fn an_engine_on_its_way_out_is_waited_for() {
        let run = json!({"port": 1, "model": "qwen4-35b-a3b"});
        assert!(!being_stopped(&run, 1000));
        let run = json!({"port": 1, "stopping": 1000});
        assert!(being_stopped(&run, 1000) && being_stopped(&run, 1000 + STOP_SECS));
        assert!(!being_stopped(&run, 1000 + STOP_SECS + 5)); // the app that was stopping it never finished
    }

    #[test]
    fn the_newest_released_engine_counts_whatever_its_version() {
        let d = std::env::temp_dir().join(format!("ln-strata-engines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let put = |name: &str, version: &str, variant: &str, local: bool| {
            std::fs::create_dir_all(d.join(name)).unwrap();
            std::fs::write(d.join(name).join("strata.exe"), "x").unwrap();
            std::fs::write(d.join(name).join("engine-component.json"),
                json!({"version": version, "backend": "cuda", "variant": variant, "local": local, "entrypoint": "strata.exe"}).to_string()).unwrap();
        };
        assert_eq!(released_engine(&d, "cuda13"), None);
        put("0.1.94-lumi", "0.1.94", "lumi", true);
        assert_eq!(released_engine(&d, "cuda13"), None, "hers is no released one");
        // Strata fetched 0.1.97 and removed the 0.1.94 that Lumilite had installed (2026-12-31)
        put("0.1.97-cuda13", "0.1.97", "cuda13", false);
        assert_eq!(released_engine(&d, "cuda13").as_deref(), Some("0.1.97-cuda13"));
        put("0.1.100-cuda13", "0.1.100", "cuda13", false);
        put("0.1.101-cuda12", "0.1.101", "cuda12", false);
        put(".staging", "0.1.102", "cuda13", false);
        assert_eq!(released_engine(&d, "cuda13").as_deref(), Some("0.1.100-cuda13"), "by number, for this build only");
        std::fs::remove_file(d.join("0.1.100-cuda13").join("strata.exe")).unwrap();
        assert_eq!(released_engine(&d, "cuda13").as_deref(), Some("0.1.97-cuda13"), "one without its program is no engine");
        let _ = std::fs::remove_dir_all(&d);
    }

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
        let o = Opts { workers: 8, vram_reserve_mib: 1024, drafter: "builtin", kv_mode: String::new(), kv_grow: false, one_pass: false, extra_args: String::new() };
        let a = launch_args(Path::new(r"C:\m\UD-IQ3_XXS"), "qwen4-35b-a3b", 131072, 8095, None, &o, 32).join(" ");
        assert!(a.starts_with(r"launch --model-path C:\m\UD-IQ3_XXS --model UD-IQ3_XXS --family qwen4-35b-a3b"), "{a}");
        assert!(a.contains("--context 128k") && a.contains("--port 8095") && a.contains("--access local"), "{a}");
        assert!(a.contains("--pool-cores 2-16:2") && a.contains("--set vram-reserve-mib=1024") && a.contains("--mtp off"), "{a}");
        assert!(a.contains("--restart --yes --no-tui") && a.contains("--vision off"), "{a}");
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
        #[cfg(feature = "lumi")]
        {
            // someone else's build of the same size: run as that size, under a name of its own
            let unc = launch_args(Path::new(r"C:\m\u"), "qwen4-35b-a3b-uncensored-q5kxl", 65536, 1, None, &o, 32);
            assert!(unc.windows(2).any(|w| w[0] == "--save-preset" && w[1] == "qwen4-35b-a3b-uncensored-q5kxl-64k"), "{unc:?}");
            assert!(unc.join(" ").contains("--model UD-Q5_K_XL --family qwen4-35b-a3b --custom-label"), "{unc:?}");
            assert!(unc.contains(&"Qwen4 35B-A3B Uncensored Q5_K_XL".to_string()), "one argument, spaces and all: {unc:?}");
        }
        assert!(!q5.contains("--save-preset"), "{q5}");
        assert!(!a.contains("--custom-label") && !q5.contains("--custom-label"));
        let side = launch_args(Path::new("x"), "qwen4-35b-a3b", 16384, 1, Some("cpu"), &Opts { drafter: "sidecar", ..o.clone() }, 32).join(" ");
        let df2 = launch_args(Path::new("x"), "qwen4-35b-a3b", 16384, 1, None, &Opts { drafter: "dflash2", ..o.clone() }, 32).join(" ");
        assert!(df2.contains("--drafting dflash2 --set draft-conf=0.5") && !df2.contains("--mtp"), "{df2}");
        assert!(side.contains("--context 16k") && side.contains("--mtp on") && side.contains("--vision cpu"), "{side}");
        // the kv settings and the typed line come after Lumilite's own flags
        let kv = Opts { kv_mode: "k8v4".into(), kv_grow: true, extra_args: "--parallel 4".into(), ..o };
        let s2 = launch_args(Path::new("x"), "qwen4-35b-a3b", 16384, 1, None, &kv, 32).join(" ");
        assert!(s2.contains("--kv k8v4 --kv-grow --restart --yes --no-tui") && s2.ends_with("--parallel 4"), "{s2}");
    }

    #[test]
    fn a_drafter_counts_once_strata_checked_it() {
        let d = std::env::temp_dir().join(format!("ln-drafter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(!drafter_ready(&d));
        std::fs::create_dir_all(d.join("dflash2")).unwrap();
        let pack = d.join("dflash2").join("qwen4-35b-a3b-dflash2.q4_0-selq4.pack");
        std::fs::write(&pack, b"x").unwrap();
        assert!(!drafter_ready(&d), "half a download, or one nobody checked");
        std::fs::write(pack.with_file_name("qwen4-35b-a3b-dflash2.q4_0-selq4.pack.ok"), b"x").unwrap();
        assert!(drafter_ready(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_fixed_part_of_a_prompt_is_marked() {
        let ask = |system: &str, tools: &str, said: &str| json!({"tools": [tools], "messages": [{"role": "system", "content": system}, {"role": "user", "content": said}]});
        let mut seen = Seen::default();
        let long = "You are Lumi. ".repeat(40);
        // the same opening again and again: all of it
        for said in ["hi", "how are you?"] {
            assert_eq!(start_of(&ask(&long, "web", said), &mut seen), Some(json!({"messages": 1})));
        }
        assert_eq!(seen.openings.len(), 1);
        // somebody else in the last line: where they part, for both from then on
        let (ann, bo) = (format!("{long}Talking to Ann"), format!("{long}Talking to Bo"));
        assert_eq!(start_of(&ask(&ann, "discord", "hi"), &mut seen), Some(json!({"messages": 1})), "another kind of request starts afresh");
        let both = Some(json!({"message": 0, "chars": long.chars().count() + 11}));
        assert_eq!(start_of(&ask(&bo, "discord", "hi"), &mut seen), both);
        assert_eq!(start_of(&ask(&ann, "discord", "again"), &mut seen), both);
        // two prompts that only begin alike aren't cut there
        assert_eq!(start_of(&ask(&format!("You are{}", " a cook".repeat(80)), "web", "hi"), &mut seen), Some(json!({"messages": 1})));
        // characters, not bytes; nothing to mark without a system message or without anything after it
        assert_eq!(shared(&["Whakat\u{101}ne x".into()], &["Whakat\u{101}ne y".into()]), Some((0, 10)));
        assert_eq!(start_of(&json!({"messages": [{"role": "user", "content": "hi"}]}), &mut seen), None);
        assert_eq!(start_of(&json!({"messages": [{"role": "system", "content": "x"}]}), &mut seen), None);
        for i in 0..60 {
            start_of(&ask(&format!("{i} {long}"), "web", "hi"), &mut seen);
        }
        assert!(seen.openings.len() <= OPENINGS_KEPT);
    }

    #[test]
    fn leaving_a_long_conversation_goes_unmarked() {
        let ask = |said: &[&str]| {
            let mut m = vec![json!({"role": "system", "content": "You are Lumi."})];
            m.extend(said.iter().enumerate().map(|(i, t)| json!({"role": if i % 2 == 0 { "user" } else { "assistant" }, "content": t})));
            json!({"messages": m})
        };
        let mut seen = Seen::default();
        let mark = Some(json!({"messages": 1}));
        let book = "a long story ".repeat(2000);
        assert_eq!(start_of(&ask(&["hi"]), &mut seen), mark);
        assert_eq!(start_of(&ask(&[&book]), &mut seen), mark, "nothing is lost by leaving a short one");
        assert_eq!(start_of(&ask(&[&book, "I read it", "and?"]), &mut seen), mark, "the same conversation goes on");
        assert_eq!(start_of(&ask(&["I read it", "and?", "well", "more"]), &mut seen), mark, "its oldest message dropped");
        start_of(&ask(&[&book]), &mut seen);
        assert_eq!(start_of(&ask(&["hello"]), &mut seen), None, "the long one is put aside first");
        assert_eq!(start_of(&ask(&["hello", "hey", "what's new?"]), &mut seen), mark);
        assert_eq!(start_of(&ask(&[&book, "I read it", "and?"]), &mut seen), mark);
    }

    #[test]
    fn only_requests_to_strata_are_marked() {
        let body = json!({"messages": [{"role": "system", "content": "x"}, {"role": "user", "content": "hi"}]});
        assert_eq!(mark_start("https://integrate.api.nvidia.com/v1", &body), None);
        assert_eq!(mark_start("http://127.0.0.1:11434/v1", &body), None);
    }

    #[test]
    fn the_guard_makes_room_and_takes_it_back() {
        let answer = |own: i64, slots: i64| json!({"vram_free_mib": own, "expert_slots": slots, "expert_slots_full": 600});
        let mut r = Room::default();
        r.answered(&answer(700, 600), 1500, 640);
        assert_eq!(r.ask(1500, 640), None, "every expert it has is there already");
        assert_eq!(r.ask(600, 640), None, "a little under is no reason");
        // a game takes a gigabyte: what is missing on the card, on top of what Strata itself sees free
        assert_eq!(r.ask(200, 640), Some(700 + 440));
        assert!(r.answered(&answer(1140, 420), 200, 640));
        // it leaves: grown back at the third look in a row, not the first
        assert_eq!((r.ask(1700, 640), r.ask(1700, 640)), (None, None));
        assert_eq!(r.ask(1700, 640), Some(1140 - 1060));
        assert!(r.answered(&answer(640, 600), 1700, 640));
        // nothing left to give: not asked every second
        assert!(r.ask(0, 640).is_some());
        assert!(r.answered(&answer(300, 300), 0, 640));
        assert!(r.ask(100, 640).is_some());
        assert!(!r.answered(&answer(300, 300), 100, 640));
        assert_eq!((r.ask(100, 640), r.ask(150, 640)), (None, None));
        assert!(r.ask(400, 640).is_some());
    }

    #[test]
    fn conversations_are_kept_and_typed_settings_win() {
        let all = memory_sets("").join(" ");
        assert!(all.contains("--set ram-keep-gib=4") && all.contains("--set conversation-cache-mib=3072"), "{all}");
        assert!(all.contains("--set conversation-spill-mib=0"), "chats stay off the disk: {all}");
        let mine = memory_sets("--set ram-keep-gib=10").join(" ");
        assert!(!mine.contains("ram-keep-gib") && mine.contains("conversation-cache-mib"), "{mine}");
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
        assert_eq!(o.drafter, "sidecar"); // a setup from before there was a choice
        assert_eq!(o.kv_mode, "");
        assert!(!o.kv_grow);
        assert!(!reads_otherwise(None, true)); // nothing running: nothing to stop
        assert!(reads_otherwise(Some(&json!({"port": 1, "one_pass": false})), true));
        assert!(!reads_otherwise(Some(&json!({"port": 1, "one_pass": true})), true));
        assert!(reads_otherwise(Some(&json!({"port": 1})), false)); // started by a Lumilite that didn't note it
        assert!(!o.one_pass); // answers stay the engine's own unless it is asked for
        assert!(Opts::from_settings(&json!({"local": {"strata": {"one_pass": true}}})).one_pass);
        assert_eq!(o.extra_args, "");
        let d = Opts::from_settings(&json!({}));
        assert_eq!(d.workers, default_workers(sys::cpu_threads()).min(physical_cores(sys::cpu_threads()).saturating_sub(1).max(1)));
        assert_eq!(d.vram_reserve_mib, DEFAULT_RESERVE_MIB);
        assert_eq!(d.drafter, "dflash2");
        assert_eq!(drafter_of(&json!({"drafter": "builtin", "mtp_sidecar": true})), "builtin");
    }

    #[test]
    fn prepared_files_are_found_by_stratas_names() {
        let m = |id| local_plan::model(id).unwrap();
        let (q5, q3) = (m("qwen4-35b-a3b-q5km"), m("qwen4-35b-a3b"));
        let d = Path::new("d");
        let (prep, pack) = prepared_dirs(q5, d).unwrap();
        assert_eq!(prep, d.join("models").join(FAMILY).join("prepared").join("UD-Q5_K_XL"));
        assert_eq!(pack, d.join("packs").join("qwen4-35b-a3b-ud-q5_k_xl"));
        // the custom build shares the prepared copy, not the expert table (the name Strata's own run_tag gives)
        #[cfg(feature = "lumi")]
        {
            let unc = m("qwen4-35b-a3b-uncensored-q5kxl");
            let (prep2, pack2) = prepared_dirs(unc, d).unwrap();
            assert_eq!(prep2, prep.join("qwen4-35b-a3b-custom-qwen4-35b-a3b-uncensored-q5-k-xl"), "its own copy, inside the size's folder");
            assert_eq!(pack2, d.join("packs").join("qwen4-35b-a3b-custom-qwen4-35b-a3b-uncensored-q5-k-xl"));
        }
        assert!(prepared_dirs(m("bonsai25-27b"), d).is_none());
        assert_eq!(alias_name(q5, "Qwen4-35B-A3B-UD-Q5_K_M-00001-of-00002.gguf").as_deref(), Some("Qwen4-35B-A3B-UD-Q5_K_XL-00001-of-00002.gguf"));
        assert_eq!(alias_name(q3, "Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf"), None);
    }

    #[test]
    fn a_prepared_copy_is_put_in_order_before_a_start() {
        // Strata's own figure for a file (tools: source_identity), worked out with its Python
        let d = std::env::temp_dir().join(format!("ln-tidy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join("model.gguf");
        std::fs::write(&file, b"abc").unwrap();
        assert_eq!(identity(&file).unwrap(), (3, "7b0393befdc28ff2a7c5e08fa8a38a4c845da5c600476eb01ae7b865fa344f18".to_string()));
        std::fs::write(&file, (0..3u32 << 20).map(|i| (i % 251) as u8).collect::<Vec<_>>()).unwrap();
        assert_eq!(identity(&file).unwrap(), (3 << 20, "f2446c712dab6b39f805c93a6e5e1ee369829f5297ee14a59740bb42bd13f008".to_string()));
        let whole = 3usize << 20;
        let q3 = local_plan::model("qwen4-35b-a3b").unwrap();
        let (dir, _) = prepared_dirs(q3, &d).unwrap();
        let (trunk, stamp) = trunk_names(q3);
        std::fs::create_dir_all(&dir).unwrap();
        // whole: left alone; a piece of one: gone, with the stamp a later start gave it
        std::fs::write(dir.join(&trunk), vec![1; whole / 100 * 97]).unwrap();
        tidy_prepared(q3, &file, &d).unwrap();
        assert!(dir.join(&trunk).is_file());
        std::fs::write(dir.join(&trunk), vec![1; whole / 3]).unwrap();
        std::fs::write(dir.join(&stamp), r#"{"tool": "qwen4_split_gguf", "version": 1}"#).unwrap();
        tidy_prepared(q3, &file, &d).unwrap();
        assert!(dir.join(&trunk).is_file(), "Strata says it finished this one, however small it is");
        std::fs::write(dir.join(&stamp), r#"{"tool": "qwen4_split_gguf", "version": 0}"#).unwrap();
        tidy_prepared(q3, &file, &d).unwrap();
        assert!(!dir.join(&trunk).exists() && !dir.join(&stamp).exists());
        #[cfg(feature = "lumi")]
        {
            let unc = local_plan::model("qwen4-35b-a3b-uncensored-q5kxl").unwrap();
            let (dir, _) = prepared_dirs(unc, &d).unwrap();
            let before = dir.parent().unwrap().to_path_buf();
            let (trunk, stamp) = trunk_names(unc);
            std::fs::create_dir_all(&before).unwrap();
            let put = |digest: &str| {
                std::fs::write(before.join(&trunk), vec![1; whole / 100 * 97]).unwrap();
                std::fs::write(before.join(&stamp), json!({"source": {"size": whole, "digest": digest}}).to_string()).unwrap();
            };
            put("another model's");
            tidy_prepared(unc, &file, &d).unwrap();
            assert!(before.join(&trunk).is_file() && !dir.exists(), "made from another model: not its copy");
            put(&identity(&file).unwrap().1);
            tidy_prepared(unc, &file, &d).unwrap();
            assert!(dir.join(&trunk).is_file() && dir.join(&stamp).is_file() && !before.join(&trunk).exists());
        }
        let _ = std::fs::remove_dir_all(&d);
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
        for a in [&ENGINE_CUDA13, &ENGINE_CUDA12] {
            assert!(a.name.contains(&format!("-{ENGINE_VERSION}-")), "{} goes in the folder of {ENGINE_VERSION}", a.name);
        }
        // Lumi's own build gets its libraries from the released engine of its version, so a new install must bring that one
        let hers: Value = serde_json::from_str(include_str!("../scripts/strata_lumi.json")).unwrap();
        assert_eq!(hers["version"], ENGINE_VERSION);
    }
}
