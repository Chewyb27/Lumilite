//! Where Lumilite keeps things.
//!
//! Two folders, both chosen by the user at first-run setup (Settings -> Storage changes them later):
//!
//!   data        settings.json (shared), characters/<id>/ (each companion's mind/, avatars/, voices/, character.json),
//!               animations/, uploads/, shots/   (small)
//!   components  the voice engines, their private Python, the download cache and the models  (large, ~16 GB)
//!
//! Defaults: %APPDATA%\LumiNite for data and %LOCALAPPDATA%\LumiNite\components for components (the folder
//! names are from before the app was renamed Lumilite, and stay so nothing moves and nothing is confused with other
//! apps' folders). The choice itself is kept in a fixed place, %APPDATA%\LumiNite\locations.json, so the app can
//! always find it. Secrets never live in either folder (keystore.rs). LUMINITE_HOME overrides the data folder (tests point it at a temp dir).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

static LOCATIONS: LazyLock<RwLock<Option<(PathBuf, PathBuf)>>> = LazyLock::new(|| RwLock::new(None));
static ACTIVE: RwLock<Option<String>> = RwLock::new(None);

thread_local! {
    /// A character this thread works for, whoever is up in the window: a turn keeps going for its own character
    /// when the user switches to another one (turns.rs).
    static PINNED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn roaming() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData").join("Roaming"))
}
fn local() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData").join("Local"))
}
fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| ".".into())
}

/// The fixed folder that holds locations.json (and is the default data folder).
pub fn anchor() -> PathBuf {
    if let Some(h) = std::env::var_os("LUMINITE_HOME") {
        return PathBuf::from(h);
    }
    roaming().join("LumiNite")
}

pub fn default_data() -> PathBuf {
    anchor()
}
pub fn default_components() -> PathBuf {
    if let Some(h) = std::env::var_os("LUMINITE_HOME") {
        return PathBuf::from(h).join("components");
    }
    local().join("LumiNite").join("components")
}

fn locations_file() -> PathBuf {
    anchor().join("locations.json")
}

fn load_locations() -> (PathBuf, PathBuf) {
    let raw: Value = std::fs::read_to_string(locations_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let pick = |k: &str, d: PathBuf| raw.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or(d);
    // The earlier (Python) version kept voice inside the data folder. Until the user chooses, keep using it there
    // rather than leaving 16 GB behind and starting again.
    let legacy = anchor().join("components");
    let comp_default = if raw.is_null() && legacy.join("voice_setup.json").is_file() { legacy } else { default_components() };
    (pick("data", default_data()), pick("components", comp_default))
}

fn locations() -> (PathBuf, PathBuf) {
    if let Some(l) = LOCATIONS.read().unwrap().clone() {
        return l;
    }
    let l = load_locations();
    *LOCATIONS.write().unwrap() = Some(l.clone());
    l
}

/// Has the user confirmed where things go (the Storage stage of setup)?
pub fn locations_chosen() -> bool {
    locations_file().is_file()
}

pub fn save_locations(data: &Path, components: &Path) -> std::io::Result<()> {
    let body = json!({"data": data.to_string_lossy(), "components": components.to_string_lossy()});
    write_atomic(&locations_file(), &serde_json::to_string_pretty(&body).unwrap())?;
    *LOCATIONS.write().unwrap() = Some((data.to_path_buf(), components.to_path_buf()));
    Ok(())
}

pub fn data_dir() -> PathBuf {
    let d = locations().0;
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn components_dir() -> PathBuf {
    let d = locations().1;
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn sub(name: &str) -> PathBuf {
    let p = data_dir().join(name);
    let _ = std::fs::create_dir_all(&p);
    p
}

// ---------------------------------------------------------------- characters (characters.rs)
pub fn characters_dir() -> PathBuf {
    data_dir().join("characters")
}

fn active_file() -> PathBuf {
    data_dir().join("active_character")
}

/// Make this thread work for one character (None: whoever is up). See PINNED.
pub fn pin_character(id: Option<String>) {
    PINNED.with(|p| *p.borrow_mut() = id);
}

pub fn pinned_character() -> Option<String> {
    PINNED.with(|p| p.borrow().clone())
}

/// Run f as character `id` on this thread, then put things back.
pub fn with_character<R>(id: &str, f: impl FnOnce() -> R) -> R {
    let before = pinned_character();
    pin_character(Some(id.to_string()));
    let r = f();
    pin_character(before);
    r
}

/// std::thread::spawn, keeping this thread's pinned character in the new thread.
pub fn spawn_pinned<F: FnOnce() + Send + 'static>(f: F) -> std::thread::JoinHandle<()> {
    let pin = pinned_character();
    std::thread::spawn(move || {
        pin_character(pin);
        f()
    })
}

/// The id of the character this thread works for: the pinned one, else the one who is up in the window ("" before
/// characters::ensure has run on a new install).
pub fn active_character() -> String {
    if let Some(p) = pinned_character() {
        return p;
    }
    window_character()
}

/// The character who is up in the window, whatever this thread is pinned to.
pub fn window_character() -> String {
    if let Some(a) = ACTIVE.read().unwrap().clone() {
        return a;
    }
    let a = std::fs::read_to_string(active_file()).unwrap_or_default().trim().to_string();
    *ACTIVE.write().unwrap() = Some(a.clone());
    a
}

pub fn set_active_character(id: &str) {
    let _ = write_atomic(&active_file(), id);
    *ACTIVE.write().unwrap() = Some(id.to_string());
}

/// The active character's own folder.
pub fn char_dir() -> PathBuf {
    let d = characters_dir().join(active_character());
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A folder of the active character's own: mind, avatars, voices.
pub fn char_sub(name: &str) -> PathBuf {
    let p = char_dir().join(name);
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn mind_dir() -> PathBuf {
    char_sub("mind")
}

/// Where the app's own files are: the folder of the exe, or (in a checkout) the repository root.
pub fn app_root() -> PathBuf {
    if let Some(p) = std::env::var_os("LUMINITE_ROOT") {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let mut dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    for _ in 0..5 {
        if dir.join("static").join("index.html").is_file() {
            return dir;
        }
        if !dir.pop() {
            break;
        }
    }
    std::env::current_dir().unwrap_or_default()
}

pub fn static_dir() -> PathBuf {
    app_root().join("static")
}

pub fn engines_dir() -> PathBuf {
    app_root().join("engines")
}

/// Write via a temp file and rename, so a crash mid-write never leaves half a file.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    write_atomic_bytes(path, text.as_bytes())
}

pub fn write_atomic_bytes(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// Free bytes on the drive that holds `p` (or its nearest existing parent).
pub fn free_bytes(p: &Path) -> u64 {
    let mut probe = p.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            return 0;
        }
    }
    crate::sys::disk_free(&probe)
}

pub fn dir_bytes(folder: &Path) -> u64 {
    walkdir::WalkDir::new(folder)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}
