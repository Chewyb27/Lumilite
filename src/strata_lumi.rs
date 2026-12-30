//! Lumi's own build of Strata's Qwen4 engine (personal editions only, feature `lumi`).
//!
//! It is Strata's released engine plus changes for how Lumi and Lumilite use it: it finds the part every kind of prompt
//! has in common by itself, keeps the conversation it leaves, and hands graphics memory back when another program needs
//! it. The installer carries it (bin/strata-lumi: strata.exe and build.json, made by scripts/strata_lumi.ps1). It is
//! compiled for one kind of card, so it is only used there. The released engine of the same version gives it its NVIDIA
//! libraries; once it is in place it no longer needs that one, which Strata removes after fetching newer ones. The
//! newest released engine takes over whenever this one can't start.

use crate::{paths, settings, sys};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const SUFFIX: &str = "-lumi";
/// It failed to start since Lumilite opened: the released engine is used until the next time.
static FAILED: AtomicBool = AtomicBool::new(false);

struct Bundle {
    exe: PathBuf,
    version: String,
    sha256: String,
    /// The cards it was compiled for, as nvidia-smi's compute capability ("8.6" is RTX 30).
    cards: Vec<String>,
}

fn read_bundle(dir: &Path) -> Option<Bundle> {
    let v: Value = serde_json::from_str(std::fs::read_to_string(dir.join("build.json")).ok()?.trim_start_matches('\u{feff}')).ok()?;
    let exe = dir.join("strata.exe");
    let s = |k: &str| v[k].as_str().map(str::to_string);
    let cards = v["cards"].as_array()?.iter().filter_map(|c| c.as_str().map(str::to_string)).collect();
    exe.is_file().then_some(Bundle { exe, version: s("version")?, sha256: s("sha256")?, cards })
}

fn bundle() -> Option<Bundle> {
    let base = paths::app_root();
    [base.join("bin"), base.join("vendor")].iter().find_map(|d| read_bundle(&d.join("strata-lumi")))
}

fn fits(b: &Bundle, build: &str, card: &str) -> bool {
    build == "cuda13" && b.cards.iter().any(|c| c == card)
}

/// The engine folder its other files come from: the released engine of its version, else the place it already has.
fn source(b: &Bundle, engines: &Path) -> Option<PathBuf> {
    let whole = |variant: &str| {
        let dir = engines.join(format!("{}-windows-x86_64-cuda-{variant}", b.version));
        crate::strata::engine_manifest(&dir).map(|_| dir)
    };
    whole("cuda13").or_else(|| whole("lumi"))
}

/// Whether this PC can use it: it came with the app, suits the card, and the files it needs beside it are here.
pub fn available(engines: &Path, build: &str) -> bool {
    static CARD: std::sync::LazyLock<String> = std::sync::LazyLock::new(sys::compute_capability);
    bundle().is_some_and(|b| fits(&b, build, &CARD) && source(&b, engines).is_some())
}

/// Settings -> This PC: Lumi's build unless the released one was picked (local.strata.build).
pub fn picked(st: &Value) -> bool {
    settings::s(st, &["local", "strata", "build"]) != "official"
}

pub fn failed() {
    FAILED.store(true, Ordering::Relaxed);
}

pub fn use_now(st: &Value, engines: &Path, build: &str) -> bool {
    picked(st) && !FAILED.load(Ordering::Relaxed) && available(engines, build)
}

/// Whether Lumi's build is the one Strata starts from `engines`.
pub fn is_chosen(engines: &Path) -> bool {
    crate::strata::chosen_engine(engines).is_some_and(|f| f.ends_with(SUFFIX) && engines.join(f).join("strata.exe").is_file())
}

fn sha256_of(path: &Path) -> Result<String, String> {
    use sha2::Digest;
    let data = std::fs::read(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    Ok(sha2::Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect())
}

/// Put it beside the released engines in `engines` and return its folder name. Its libraries are links to the files of
/// the released engine of its version, so it takes no more room than its own 65 MB while that one is there.
pub fn add(engines: &Path) -> Result<String, String> {
    add_from(&bundle().ok_or("it isn't in this installation")?, engines)
}

fn add_from(b: &Bundle, engines: &Path) -> Result<String, String> {
    const MANIFEST: &str = "engine-component.json";
    let read = |dir: &Path| -> Option<Value> {
        serde_json::from_str(std::fs::read_to_string(dir.join(MANIFEST)).ok()?.trim_start_matches('\u{feff}')).ok()
    };
    let name = format!("{}-windows-x86_64-cuda{SUFFIX}", b.version);
    let from = source(b, engines).ok_or_else(|| format!("the released engine {} it goes with is no longer here", b.version))?;
    let to = engines.join(&name);
    let mut m = read(&from).ok_or("the released engine's manifest is missing")?;
    let entry = m["entrypoint"].as_str().unwrap_or("strata.exe").to_string();
    let has = |m: &Value| m["files"].as_array().into_iter().flatten().any(|f| f["path"] == entry.as_str() && f["sha256"] == b.sha256.as_str());
    if read(&to).is_some_and(|m| has(&m)) && to.join(&entry).is_file() {
        return Ok(name);
    }
    if sha256_of(&b.exe)? != b.sha256 {
        return Err("its file doesn't match its checksum".into());
    }
    let tmp = engines.join(format!(".add{SUFFIX}"));
    let _ = std::fs::remove_dir_all(&tmp);
    let io = |e: std::io::Error| format!("couldn't put it in place: {e}");
    for f in m["files"].as_array_mut().ok_or("the released engine's manifest names no files")? {
        let path = f["path"].as_str().unwrap_or("").to_string();
        // names from a file on disk: never outside the folder
        if path.is_empty() || Path::new(&path).components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(format!("the released engine's manifest names an odd file: {path}"));
        }
        let dest = tmp.join(&path);
        std::fs::create_dir_all(dest.parent().unwrap_or(&tmp)).map_err(io)?;
        if path == entry {
            std::fs::copy(&b.exe, &dest).map_err(io)?;
            f["sha256"] = json!(b.sha256);
            f["bytes"] = json!(std::fs::metadata(&dest).map_err(io)?.len());
        } else if std::fs::hard_link(from.join(&path), &dest).is_err() {
            std::fs::copy(from.join(&path), &dest).map_err(io)?;
        }
    }
    m["build_id"] = json!("local:lumi");
    m["variant"] = json!("lumi");
    m["local"] = json!(true);
    m["signature"] = Value::Null;
    m["archs"] = json!(b.cards.iter().map(|c| format!("sm_{}", c.replace('.', ""))).collect::<Vec<_>>());
    m["notes"] = json!("Strata's source with Lumi's changes; not signed by Strata");
    std::fs::write(tmp.join(MANIFEST), serde_json::to_string_pretty(&m).unwrap_or_default()).map_err(io)?;
    // an older build of it goes aside first, in one piece: its files may be the only ones left of this version, and
    // Windows refuses this while it runs
    let old = engines.join(format!(".old{SUFFIX}"));
    let _ = std::fs::remove_dir_all(&old);
    if to.exists() {
        std::fs::rename(&to, &old).map_err(io)?;
    }
    if let Err(e) = std::fs::rename(&tmp, &to) {
        let _ = std::fs::rename(&old, &to);
        return Err(io(e));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_beside_the_released_engine_and_is_replaced_by_a_newer_one() {
        let d = std::env::temp_dir().join(format!("ln-strata-lumi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (engines, ours) = (d.join("engine"), d.join("bin"));
        let official = "0.1.94-windows-x86_64-cuda-cuda13";
        std::fs::create_dir_all(engines.join(official).join("licenses")).unwrap();
        std::fs::create_dir_all(&ours).unwrap();
        for (f, t) in [("strata.exe", "released"), ("cublas64_13.dll", "nvidia"), ("licenses/a.txt", "licence")] {
            std::fs::write(engines.join(official).join(f), t).unwrap();
        }
        let files: Vec<Value> = ["strata.exe", "cublas64_13.dll", "licenses/a.txt"].iter().map(|f| json!({"path": f, "sha256": "x", "bytes": 1})).collect();
        std::fs::write(engines.join(official).join("engine-component.json"), json!({"entrypoint": "strata.exe", "version": "0.1.94", "files": files, "signature": "s"}).to_string()).unwrap();
        let build = |text: &str| {
            std::fs::write(ours.join("strata.exe"), text).unwrap();
            let sha = sha256_of(&ours.join("strata.exe")).unwrap();
            std::fs::write(ours.join("build.json"), json!({"version": "0.1.94", "sha256": sha, "cards": ["8.6"]}).to_string()).unwrap();
            read_bundle(&ours).unwrap()
        };
        let b = build("one");
        assert!(fits(&b, "cuda13", "8.6"));
        assert!(!fits(&b, "cuda13", "8.9") && !fits(&b, "cuda12", "8.6") && !fits(&b, "cuda13", ""));
        let name = add_from(&b, &engines).unwrap();
        assert_eq!(name, "0.1.94-windows-x86_64-cuda-lumi");
        let is = |f: &str| std::fs::read_to_string(engines.join(&name).join(f)).unwrap();
        assert_eq!((is("strata.exe").as_str(), is("cublas64_13.dll").as_str(), is("licenses/a.txt").as_str()), ("one", "nvidia", "licence"));
        let m: Value = serde_json::from_str(&is("engine-component.json")).unwrap();
        assert!(m["local"] == true && m["signature"].is_null() && m["archs"] == json!(["sm_86"]) && m["files"][0]["sha256"] == b.sha256.as_str());
        assert_eq!(std::fs::read_to_string(engines.join(official).join("strata.exe")).unwrap(), "released", "the released one is untouched");
        // the app brought a newer one
        add_from(&build("two"), &engines).unwrap();
        assert_eq!(is("strata.exe"), "two");
        // not the file it says it is
        let mut bad = build("three");
        bad.sha256 = "0".repeat(64);
        assert!(add_from(&bad, &engines).is_err());
        assert_eq!(is("strata.exe"), "two");
        // Strata fetched a newer engine and removed the one hers was made from: hers stays, and can still be replaced
        std::fs::remove_dir_all(engines.join(official)).unwrap();
        assert_eq!(add_from(&build("two"), &engines).unwrap(), name);
        add_from(&build("four"), &engines).unwrap();
        assert_eq!((is("strata.exe").as_str(), is("cublas64_13.dll").as_str(), is("licenses/a.txt").as_str()), ("four", "nvidia", "licence"));
        assert!(!engines.join(".old-lumi").exists() && !engines.join(".add-lumi").exists());
        let other = Bundle { version: "0.1.95".into(), ..build("four") };
        assert!(add_from(&other, &engines).is_err(), "none of its version's files are here");
        // which one Strata starts
        assert!(!is_chosen(&engines));
        std::fs::create_dir_all(d.join(".updates")).unwrap();
        let choose = |f: Value| std::fs::write(d.join(".updates").join("state.json"), json!({"engine": {"pinned": f}}).to_string()).unwrap();
        choose(json!(name));
        assert!(is_chosen(&engines));
        choose(Value::Null);
        assert!(!is_chosen(&engines));
        choose(json!("0.1.77-windows-x86_64-cuda-lumi"));
        assert!(!is_chosen(&engines), "chosen, but not there");
        let _ = std::fs::remove_dir_all(&d);
    }
}
