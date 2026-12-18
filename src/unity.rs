//! Unity projects. The `unity` tool runs the editor in batch mode the way a small model keeps getting wrong on its own:
//! without -quit Unity never exits (the command hangs until it times out), play mode can't be entered from an
//! -executeMethod script (the script reload takes control away), -runTests mustn't have -quit (it quits before the
//! tests run), only one Unity can have a project open, and the log is thousands of lines of noise around the few that
//! matter. `play` plays a scene for a few seconds with keys held and reports what moved, what animated, what went
//! wrong and what the game camera saw, so the model can tell whether its game actually works.
//!
//! It works through whatever Unity has the project open: the user's own editor, or a batch-mode Unity started here that
//! stays open while the agent works (so calls cost seconds, not a Unity start-up each) and closes when the turn ends, so
//! the user can open the project. Both run a small bridge package Lumilite writes into the project (see the bridge
//! section). Without a bridge it falls back to running Unity once per call.
//!
//! Offered only when the workspace is a Unity project (ProjectSettings/ProjectVersion.txt next to Assets/).

use crate::tool_trait::{Tool, ToolError};
use crate::tools::Ctx;
use crate::{shots, sys};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const NAME: &str = "unity";


pub struct Project {
    pub version: String,
    pub editor: Option<PathBuf>,
    /// The project's folder: the workspace itself, or a folder in it (a workspace holding a Unity and a Godot project).
    pub root: PathBuf,
}

/// The Unity project at `ws`, if it is one.
pub fn project(ws: &str) -> Option<Project> {
    if ws.is_empty() {
        return None;
    }
    let ws = Path::new(ws);
    if let Some(p) = project_at(ws) {
        return Some(p);
    }
    // one level down: the first folder (by name) that is a Unity project
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(ws).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.iter().filter(|d| !d.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(true)).find_map(|d| project_at(d))
}

fn project_at(root: &Path) -> Option<Project> {
    let txt = std::fs::read_to_string(root.join("ProjectSettings").join("ProjectVersion.txt")).ok()?;
    if !root.join("Assets").is_dir() {
        return None;
    }
    let version = txt.lines().find_map(|l| l.trim().strip_prefix("m_EditorVersion:")).map(|v| v.trim().to_string())?;
    Some(Project { editor: find_editor(&version), version, root: root.to_path_buf() })
}

/// Is `ws` a Unity project (so the tool is offered)?
pub fn available(ws: &str) -> bool {
    project(ws).is_some()
}

/// Folders Unity Hub installs editors into, each holding one folder per version.
fn hub_roots() -> Vec<PathBuf> {
    let mut roots = vec![];
    if cfg!(windows) {
        if let Ok(appdata) = std::env::var("APPDATA") {
            // the install location chosen in Unity Hub (a JSON string)
            if let Ok(t) = std::fs::read_to_string(Path::new(&appdata).join("UnityHub").join("secondaryInstallPath.json")) {
                if let Ok(p) = serde_json::from_str::<String>(t.trim()) {
                    if !p.trim().is_empty() {
                        roots.push(PathBuf::from(p.trim()));
                    }
                }
            }
        }
        for pf in ["ProgramFiles", "ProgramW6432"] {
            if let Ok(p) = std::env::var(pf) {
                roots.push(Path::new(&p).join("Unity").join("Hub").join("Editor"));
            }
        }
    } else if cfg!(target_os = "macos") {
        roots.push(PathBuf::from("/Applications/Unity/Hub/Editor"));
    } else if let Ok(home) = std::env::var("HOME") {
        roots.push(Path::new(&home).join("Unity").join("Hub").join("Editor"));
    }
    roots.dedup();
    roots
}

fn editor_in(version_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        version_dir.join("Editor").join("Unity.exe")
    } else if cfg!(target_os = "macos") {
        version_dir.join("Unity.app").join("Contents").join("MacOS").join("Unity")
    } else {
        version_dir.join("Editor").join("Unity")
    }
}

/// The installed editor for exactly this version (opening a project in another version upgrades it, so no guessing).
pub fn find_editor(version: &str) -> Option<PathBuf> {
    hub_roots().into_iter().map(|r| editor_in(&r.join(version))).find(|p| p.is_file())
}

/// Versions installed through Unity Hub, for the "not installed" message.
fn installed_versions() -> Vec<String> {
    let mut v: Vec<String> = hub_roots()
        .iter()
        .filter_map(|r| std::fs::read_dir(r).ok())
        .flatten()
        .flatten()
        .filter(|e| editor_in(&e.path()).is_file())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The editor's own Data folder (bundled packages live under it).
fn editor_data(editor: &Path) -> Option<PathBuf> {
    let dir = editor.parent()?;
    [dir.join("Data"), dir.parent()?.join("Resources")].into_iter().find(|p| p.is_dir())
}

/// What the project uses for input: 0 old Input Manager, 1 Input System package, 2 both.
fn input_handler(ws: &Path) -> u8 {
    std::fs::read_to_string(ws.join("ProjectSettings").join("ProjectSettings.asset"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix("activeInputHandler:").map(|v| v.trim().parse().unwrap_or(0))))
        .unwrap_or(0)
}

fn has_package(ws: &Path, name: &str) -> bool {
    std::fs::read_to_string(ws.join("Packages").join("manifest.json")).map(|t| t.contains(&format!("\"{name}\""))).unwrap_or(false)
}

/// The note shown with the project's other context at the start of each message.
pub fn guide(ws: &str) -> Option<String> {
    let p = project(ws)?;
    let editor = match &p.editor {
        Some(e) => format!("Unity {} is installed at {}.", p.version, e.display()),
        None if cfg!(all(target_os = "linux", target_arch = "aarch64")) => "Unity has no editor for this machine (ARM64 Linux, e.g. the Pi), so the unity tool can't run here: \
you can read and edit the project's files, but compiling and playing it happens on a PC with Unity."
            .to_string(),
        None => format!("Unity {} isn't installed on this PC (installed: {}), so the unity tool can't run it.", p.version, list_or_none(&installed_versions())),
    };
    let root = p.root.as_path();
    let sub = root.strip_prefix(ws).ok().map(|r| r.to_string_lossy().replace('\\', "/")).filter(|r| !r.is_empty());
    let place = match &sub {
        Some(r) => format!("The Unity project is the folder {r}/ in this workspace; the unity tool works on it, and its scene paths (Assets/...) are relative to it, while your file tools need the {r}/ in front. "),
        None => String::new(),
    };
    let input = match input_handler(root) {
        1 => " It uses the Input System package only: read keys with Keyboard.current (e.g. Keyboard.current.wKey.isPressed) or InputActions; UnityEngine.Input.GetKey throws.",
        2 => " It has both input systems on.",
        _ => " It uses the old Input Manager (UnityEngine.Input).",
    };
    Some(format!(
        "This is a Unity project. {place}{editor}{input}\n\
For anything that needs Unity itself, use the unity tool, not run_command: it passes the right flags, waits for Unity and reads its \
log for you. check: compile and list errors. run: call a static method of an editor script (e.g. one that builds or changes a scene \
and saves it). play: play a scene for a few seconds with keys held; says what moved and where, which parts animated, any errors, and \
shows what the game camera saw; with build it runs your scene-building method first, in the same go. Use it to find out whether \
the game actually works before you say it does. test: run the project's own tests. It works through the Unity editor if your user \
has the project open (they'll see it play), otherwise through a Unity it keeps open in the background while you work. Build scenes and prefabs with editor \
scripts (Assets/Editor) run through unity run, not by writing .unity or .prefab YAML by hand. Don't dig through Library/PackageCache to learn Unity APIs."
    ))
}

fn list_or_none(v: &[String]) -> String {
    if v.is_empty() { "none".into() } else { v.join(", ") }
}

// ---------------------------------------------------------------------------------------------------------------
// Running Unity and reading its log

/// Unity holds Temp/UnityLockfile open while it has the project open.
fn project_open(ws: &Path) -> bool {
    let lock = ws.join("Temp").join("UnityLockfile");
    lock.exists() && std::fs::OpenOptions::new().write(true).open(&lock).is_err()
}

struct Run {
    log: String,
    log_path: PathBuf,
    code: Option<i32>,
    timed_out: bool,
    cancelled: bool,
}

fn run_unity(editor: &Path, ws: &Path, args: &[String], name: &str, timeout: u64) -> Result<Run, ToolError> {
    if project_open(ws) {
        return Err(ToolError::Failed(
            "Unity already has this project open (the editor, or another run that is still going), and a second Unity can't open it. \
Ask your user to close the Unity editor, or wait for the other run to finish."
                .into(),
        ));
    }
    let logs = ws.join("Logs");
    let _ = std::fs::create_dir_all(&logs);
    let log_path = logs.join(format!("lumilite-{name}.log"));
    let _ = std::fs::remove_file(&log_path);
    let mut c = sys::command(editor);
    c.arg("-batchmode").arg("-projectPath").arg(ws).args(args).arg("-logFile").arg(&log_path);
    c.current_dir(ws);
    let mut tries = 0;
    loop {
        tries += 1;
        let _ = std::fs::remove_file(&log_path);
        let mut c = sys::command(editor);
        c.arg("-batchmode").arg("-projectPath").arg(ws).args(args).arg("-logFile").arg(&log_path).current_dir(ws);
        let o = match crate::turns::current() {
            Some(t) => sys::run_capture_until(c, Duration::from_secs(timeout), &t.cancel),
            None => sys::run_capture(c, Duration::from_secs(timeout)),
        }
        .map_err(|e| ToolError::Failed(format!("couldn't start Unity: {e}")))?;
        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        if lock_refused(&log) {
            if tries < 4 {
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            return Err(ToolError::Failed("Unity refused to open the project: it looks open in another Unity. Ask your user to close it, or wait for the other run to finish.".into()));
        }
        if let Some(i) = log.find("Aborting batchmode due to fatal error") {
            let why: String = log[i..].lines().skip(1).map(str::trim).filter(|l| !l.is_empty()).take(3).collect::<Vec<_>>().join(" ");
            return Err(ToolError::Failed(format!("Unity stopped before doing anything: {why} (its log: {})", log_path.display())));
        }
        return Ok(Run { log, log_path, code: o.code, timed_out: o.timed_out, cancelled: o.cancelled });
    }
}

fn rx(p: &str) -> regex::Regex {
    regex::Regex::new(p).unwrap()
}

/// Compile errors, deduplicated (Unity prints each one several times).
fn compile_errors(log: &str) -> Vec<String> {
    let re = rx(r"(?m)^(.+?\.cs)\((\d+),(\d+)\): error (CS\d+): (.+)$");
    let mut out: Vec<String> = vec![];
    for c in re.captures_iter(log) {
        let line = format!("{}({},{}): {} {}", c[1].replace('\\', "/"), &c[2], &c[3], &c[4], c[5].trim());
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

fn warnings_count(log: &str) -> usize {
    let re = rx(r"(?m)^(.+?\.cs)\(\d+,\d+\): warning CS\d+");
    let mut seen = std::collections::HashSet::new();
    re.find_iter(log).filter(|m| seen.insert(m.as_str().to_string())).count()
}

/// Exceptions and errors from the project's own code (not Unity's start-up noise), each with where it happened.
fn problems(log: &str) -> Vec<String> {
    let lines: Vec<&str> = log.lines().collect();
    let exc = rx(r"^[A-Za-z_][\w.]*(Exception|Error): ");
    let mut out: Vec<String> = vec![];
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        let stack: Vec<&str> = lines.iter().skip(i + 1).take(8).map(|s| s.trim()).take_while(|s| !s.is_empty()).collect();
        if stack.iter().any(|s| s.contains("UnityEditor.Search") || s.contains("Licensing")) || t.contains("Licensing") {
            continue;
        }
        let msg = if exc.is_match(t) {
            Some(t.to_string())
        } else if stack.first().map(|s| s.starts_with("UnityEngine.Debug:LogError") || s.starts_with("UnityEngine.Debug:LogException")).unwrap_or(false) {
            Some(format!("Error: {t}"))
        } else if t.contains("executeMethod") && t.contains("could not be found") {
            Some(t.to_string())
        } else {
            None
        };
        if let Some(m) = msg {
            // where: the first stack line in the project's own files
            let at = stack.iter().find_map(|s| s.find("Assets/").or_else(|| s.find("Assets\\")).map(|k| s[k..].trim_end_matches(')').replace('\\', "/")));
            let m = match at {
                Some(a) => format!("{} (at {a})", clip(&m, 300)),
                None => clip(&m, 300),
            };
            if !out.contains(&m) {
                out.push(m);
            }
        }
    }
    out.truncate(15);
    out
}

/// What the project's code logged with Debug.Log / LogWarning (the message is the line just above each Debug:Log stack line).
fn logged(log: &str) -> Vec<String> {
    let lines: Vec<&str> = log.lines().collect();
    let mut out = vec![];
    for (i, l) in lines.iter().enumerate().skip(1) {
        let t = l.trim();
        if t.starts_with("UnityEngine.Debug:Log (") || t.starts_with("UnityEngine.Debug:LogWarning (") {
            // above it: Unity's own frames (StackTraceUtility, DebugLogHandler, Logger), then the message
            let mut j = i;
            while j > 0 && lines[j - 1].trim().starts_with("UnityEngine.") {
                j -= 1;
            }
            let msg = if j > 0 { lines[j - 1].trim() } else { "" };
            if !msg.is_empty() {
                out.push(clip(msg, 300));
            }
        }
    }
    out
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

fn rel(ws: &Path, p: &Path) -> String {
    p.strip_prefix(ws).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// The common part of every report: how Unity ended, compile errors, problems.
fn report_run(ws: &Path, r: &Run, timeout: u64) -> (String, bool) {
    let mut s = String::new();
    if r.cancelled {
        return ("Stopped: your user pressed Stop, so Unity was ended.".into(), false);
    }
    if r.timed_out {
        s.push_str(&format!("Unity was still running after {timeout}s, so it was ended. "));
    }
    if r.log.contains("another Unity instance is running with this project open") || r.log.contains("Multiple Unity instances cannot open the same project") {
        return ("Unity already has this project open, so this run couldn't open it. Ask your user to close the Unity editor, or wait for the other run to finish.".into(), false);
    }
    let errs = compile_errors(&r.log);
    let ok = errs.is_empty() && !r.timed_out;
    if !errs.is_empty() {
        s.push_str(&format!("The scripts don't compile ({} error{}), so nothing else ran:\n", errs.len(), if errs.len() == 1 { "" } else { "s" }));
        s.push_str(&errs.iter().take(25).map(|e| format!("- {e}")).collect::<Vec<_>>().join("\n"));
        s.push('\n');
    }
    let probs = problems(&r.log);
    if !probs.is_empty() {
        s.push_str("Errors and exceptions:\n");
        s.push_str(&probs.iter().map(|e| format!("- {e}")).collect::<Vec<_>>().join("\n"));
        s.push('\n');
    }
    s.push_str(&format!("(Unity's full log: {})", rel(ws, &r.log_path)));
    (s, ok)
}

// ---------------------------------------------------------------------------------------------------------------
// The bridge: a small package Lumilite writes into the project (Packages/com.lumilite.bridge). Whatever Unity has the
// project open runs it: the user's own editor, or a batch-mode Unity started here that stays open while the agent works
// (so each call costs seconds instead of a Unity start-up) and closes when the turn ends. Commands and answers are
// JSON files under Library/Lumilite.

const PKG: &str = "com.lumilite.bridge";

fn lumi_dir(ws: &Path) -> PathBuf {
    ws.join("Library").join("Lumilite")
}

fn package_files(ws: &Path) -> Vec<(PathBuf, String)> {
    let input_system = has_package(ws, "com.unity.inputsystem");
    let pkg = ws.join("Packages").join(PKG);
    let probe_refs = if input_system { r#""UnityEngine.TestRunner", "UnityEditor.TestRunner", "Unity.InputSystem""# } else { r#""UnityEngine.TestRunner", "UnityEditor.TestRunner""# };
    vec![
        (
            pkg.join("package.json"),
            format!(
                "{{\n  \"name\": \"{PKG}\",\n  \"version\": \"1.0.0\",\n  \"displayName\": \"Lumilite bridge\",\n  \"description\": \"Lets Lumilite's unity tool work through this project's editor. Written by Lumilite; safe to delete.\",\n  \"unity\": \"2022.3\"\n}}\n"
            ),
        ),
        (
            pkg.join("Editor").join("Lumilite.Bridge.Editor.asmdef"),
            r#"{
    "name": "Lumilite.Bridge.Editor",
    "references": ["UnityEditor.TestRunner"],
    "includePlatforms": ["Editor"],
    "excludePlatforms": [],
    "allowUnsafeCode": false,
    "overrideReferences": false,
    "autoReferenced": false,
    "defineConstraints": [],
    "noEngineReferences": false
}
"#
            .into(),
        ),
        (pkg.join("Editor").join("LumiliteBridge.cs"), include_str!("unity_bridge/LumiliteBridge.cs").into()),
        (
            pkg.join("Tests").join("LumiliteProbe.asmdef"),
            format!(
                r#"{{
    "name": "LumiliteProbe",
    "references": [{probe_refs}],
    "includePlatforms": [],
    "excludePlatforms": [],
    "allowUnsafeCode": false,
    "overrideReferences": true,
    "precompiledReferences": ["nunit.framework.dll"],
    "autoReferenced": false,
    "defineConstraints": ["UNITY_INCLUDE_TESTS"],
    "versionDefines": [{{"name": "com.unity.inputsystem", "expression": "1.0.0", "define": "LUMILITE_INPUT_SYSTEM"}}],
    "noEngineReferences": false
}}
"#
            ),
        ),
        (pkg.join("Tests").join("LumiliteProbe.cs"), include_str!("unity_bridge/LumiliteProbe.cs").into()),
    ]
}

/// The package's test assembly only compiles when the package is listed as testable.
fn ensure_testable(ws: &Path) -> Result<bool, ToolError> {
    let man = ws.join("Packages").join("manifest.json");
    let t = std::fs::read_to_string(&man).map_err(|e| ToolError::Failed(format!("couldn't read Packages/manifest.json: {e}")))?;
    let v: Value = serde_json::from_str(&t).map_err(|e| ToolError::Failed(format!("Packages/manifest.json isn't valid JSON: {e}")))?;
    if v["testables"].as_array().map(|a| a.iter().any(|x| x.as_str() == Some(PKG))).unwrap_or(false) {
        return Ok(false);
    }
    let t2 = if v.get("testables").is_some() {
        rx(r#""testables"\s*:\s*\["#).replace(&t, format!("\"testables\": [\n    \"{PKG}\",").as_str()).to_string()
    } else {
        t.replacen('{', &format!("{{\n  \"testables\": [\"{PKG}\"],"), 1)
    };
    serde_json::from_str::<Value>(&t2).map_err(|_| ToolError::Failed("couldn't add Lumilite's bridge to the testables in Packages/manifest.json".into()))?;
    std::fs::write(&man, t2).map_err(|e| ToolError::Failed(format!("couldn't write Packages/manifest.json: {e}")))?;
    Ok(true)
}

/// Puts the bridge package in the project (and the manifest entries it needs). Returns what it changed, for the result.
fn install(editor: &Path, ws: &Path) -> Result<Vec<String>, ToolError> {
    let mut notes = vec![];
    if let Some(v) = ensure_test_framework(editor, ws)? {
        notes.push(format!("Added the Unity Test Framework {v} to Packages/manifest.json."));
    }
    let mut changed = ensure_testable(ws)?;
    let fresh = !ws.join("Packages").join(PKG).is_dir();
    for (p, text) in package_files(ws) {
        if std::fs::read_to_string(&p).map(|t| t != text).unwrap_or(true) {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            std::fs::write(&p, text).map_err(|e| ToolError::Failed(format!("couldn't write {}: {e}", p.display())))?;
            changed = true;
        }
    }
    if fresh && changed {
        notes.push(format!("Added Lumilite's bridge to the project (Packages/{PKG}); it lets this tool work through an open Unity editor."));
    }
    Ok(notes)
}

/// The bridge's heartbeat, if it was written within `max_age`.
fn beat(ws: &Path, max_age: Duration) -> Option<Value> {
    let p = lumi_dir(ws).join("bridge.json");
    // a share can stamp it by a clock a few seconds ahead of this one: that reads as just written
    let age = std::fs::metadata(&p).ok()?.modified().ok()?.elapsed().unwrap_or(Duration::ZERO);
    if age > max_age {
        return None;
    }
    serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()
}

/// Background Unitys started here, by project folder.
static BACKGROUND: std::sync::Mutex<Vec<(PathBuf, std::process::Child)>> = std::sync::Mutex::new(Vec::new());

fn ours_alive(ws: &Path) -> Option<bool> {
    let mut bg = BACKGROUND.lock().unwrap_or_else(|e| e.into_inner());
    let (_, child) = bg.iter_mut().find(|(p, _)| p == ws)?;
    Some(matches!(child.try_wait(), Ok(None)))
}

fn cancelled() -> bool {
    crate::turns::current().map(|t| t.cancel.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false)
}

enum Way {
    Bridge,
    /// No bridge to talk to; run Unity once per call. The note says why.
    OneShot(String),
}

/// A bridge to talk to: the user's editor, a background Unity already going, or a new one.
fn connect(editor: &Path, ws: &Path) -> Result<Way, ToolError> {
    if beat(ws, Duration::from_secs(10)).is_some() {
        return Ok(Way::Bridge);
    }
    let starting = ours_alive(ws) == Some(true);
    if project_open(ws) && !starting {
        // the user's editor: it loads the bridge when it next refreshes (it does that when its window gets focus)
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(500));
            if beat(ws, Duration::from_secs(10)).is_some() {
                return Ok(Way::Bridge);
            }
            if cancelled() {
                return Err(ToolError::Failed("stopped".into()));
            }
        }
        return Err(ToolError::Failed(
            "The Unity editor has this project open, but Lumilite's bridge isn't running in it yet. Ask your user to click into the \
Unity editor window once (it picks up new packages when it gets focus), and to check its Console for compile errors, then try again."
                .into(),
        ));
    }
    let mut tries = 0;
    let mut starting = starting;
    'start: loop {
    tries += 1;
    if !starting {
        let logs = ws.join("Logs");
        let _ = std::fs::create_dir_all(&logs);
        let mut c = sys::command(editor);
        c.arg("-batchmode").arg("-ignorecompilererrors").arg("-projectPath").arg(ws).arg("-logFile").arg(logs.join("lumilite-bridge.log"));
        c.env("LUMILITE_BRIDGE_IDLE", "300").env("LUMILITE_PARENT_PID", std::process::id().to_string()).current_dir(ws);
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let _ = std::fs::remove_file(lumi_dir(ws).join("bridge.json"));
        match c.spawn() {
            Ok(child) => BACKGROUND.lock().unwrap_or_else(|e| e.into_inner()).push((ws.to_path_buf(), child)),
            Err(e) => return Ok(Way::OneShot(format!("couldn't start a background Unity ({e})"))),
        }
    }
    // a first start imports the project and compiles the bridge: give it a few minutes
    for _ in 0..600 {
        if beat(ws, Duration::from_secs(10)).is_some() {
            return Ok(Way::Bridge);
        }
        if ours_alive(ws) != Some(true) {
            forget(ws);
            let log = std::fs::read_to_string(ws.join("Logs").join("lumilite-bridge.log")).unwrap_or_default();
            if lock_refused(&log) {
                // on a network share the lock of a Unity that just closed lingers for a few seconds
                if tries < 4 && !project_open(ws) {
                    std::thread::sleep(Duration::from_secs(5));
                    starting = false;
                    continue 'start;
                }
                return Err(ToolError::Failed("Unity already has this project open. Ask your user to close it, or wait for the other run to finish.".into()));
            }
            return Ok(Way::OneShot("the background Unity closed before its bridge started".into()));
        }
        if cancelled() {
            return Err(ToolError::Failed("stopped".into()));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    stop(ws);
    return Ok(Way::OneShot("the background Unity didn't start its bridge within 5 minutes".into()));
    }
}

/// Unity refused to open the project because it looked open elsewhere.
fn lock_refused(log: &str) -> bool {
    log.contains("another Unity instance is running") || log.contains("Multiple Unity instances")
}

fn forget(ws: &Path) {
    BACKGROUND.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, _)| p != ws);
}

/// Ends a background Unity started here (asks it to quit, then makes sure).
fn stop(ws: &Path) {
    let child = {
        let mut bg = BACKGROUND.lock().unwrap_or_else(|e| e.into_inner());
        let Some(i) = bg.iter().position(|(p, _)| p == ws) else { return };
        bg.remove(i).1
    };
    let mut child = child;
    if matches!(child.try_wait(), Ok(None)) {
        let _ = post(ws, &json!({"action": "quit"}));
        for _ in 0..40 {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Whether a background Unity started here is running (its plays need no approval: approvals::own_view).
pub fn ours_running() -> bool {
    BACKGROUND.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().any(|(_, c)| matches!(c.try_wait(), Ok(None)))
}

/// Close every background Unity started here, so the user can open their projects (called when an agent turn ends).
pub fn release_all() {
    let all: Vec<PathBuf> = BACKGROUND.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(p, _)| p.clone()).collect();
    for ws in all {
        stop(&ws);
    }
}

/// Leaves a command for the bridge; returns its id.
fn post(ws: &Path, cmd: &Value) -> std::io::Result<String> {
    let dir = lumi_dir(ws).join("cmd");
    std::fs::create_dir_all(&dir)?;
    let id = sys::hex_id(10);
    let mut c = cmd.clone();
    c["id"] = json!(id);
    let tmp = dir.join(format!("{id}.tmp"));
    std::fs::write(&tmp, c.to_string())?;
    std::fs::rename(&tmp, dir.join(format!("{id}.json")))?;
    Ok(id)
}

/// Sends a command and waits for the answer.
fn send(ws: &Path, cmd: Value, timeout: u64) -> Result<Value, ToolError> {
    let id = post(ws, &cmd).map_err(|e| ToolError::Failed(format!("couldn't reach Unity's bridge: {e}")))?;
    let res = lumi_dir(ws).join("res").join(format!("{id}.json"));
    let start = std::time::Instant::now();
    loop {
        if let Ok(t) = std::fs::read_to_string(&res) {
            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                let _ = std::fs::remove_file(&res);
                return Ok(v);
            }
        }
        if cancelled() {
            return Err(ToolError::Failed("stopped: your user pressed Stop (Unity finishes what it was doing on its own)".into()));
        }
        match ours_alive(ws) {
            Some(false) => {
                forget(ws);
                return Err(ToolError::Failed("the background Unity closed in the middle of this (its log: Logs/lumilite-bridge.log)".into()));
            }
            None if beat(ws, Duration::from_secs(180)).is_none() => {
                return Err(ToolError::Failed("the Unity editor stopped answering (it may be showing a dialog, or busy importing)".into()));
            }
            _ => {}
        }
        if start.elapsed() > Duration::from_secs(timeout) {
            return Err(ToolError::Failed(format!("Unity didn't finish within {timeout}s")));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The same message logged every frame reads once, with how many times it was seen.
fn counted(lines: &[String]) -> Vec<String> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for l in lines {
        match out.iter_mut().find(|(x, _)| x == l) {
            Some((_, n)) => *n += 1,
            None => out.push((l.clone(), 1)),
        }
    }
    out.into_iter().map(|(l, n)| if n > 1 { format!("{l} (×{n})") } else { l }).collect()
}

/// Why the play probe's test failed, from the test runner's results: its message and where it happened.
fn probe_failure(xml: &str) -> Option<String> {
    let i = xml.find("name=\"Play\"")?;
    let case = &xml[i..xml[i..].find("</test-case>").map(|j| i + j).unwrap_or(xml.len())];
    let grab = |tag: &str| -> Option<String> {
        let a = case.find(&format!("<{tag}><![CDATA["))? + tag.len() + 11;
        let b = a + case[a..].find("]]>")?;
        Some(case[a..b].trim().to_string())
    };
    let msg = grab("message")?;
    let stack: Vec<String> = grab("stack-trace").unwrap_or_default().lines().filter(|l| l.contains("(at Assets/")).take(4).map(|l| format!("  {}", l.trim())).collect();
    Some(if stack.is_empty() { msg } else { format!("{msg}\n{}", stack.join("\n")) })
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).filter(|x| !x.starts_with("Saving results to:")).collect())
        .unwrap_or_default()
}

/// The common part of a bridge answer: compile errors, a failure, errors and logs. Returns (text, ok).
fn bridge_report(r: &Value) -> (String, bool) {
    let mut s = String::new();
    let errs = strings(&r["compileErrors"]);
    if !errs.is_empty() {
        s.push_str(&format!("The scripts don't compile ({} error{}):\n", errs.len(), if errs.len() == 1 { "" } else { "s" }));
        s.push_str(&errs.iter().take(25).map(|e| format!("- {}", clip(&e.replace('\\', "/"), 400))).collect::<Vec<_>>().join("\n"));
        s.push('\n');
    }
    let failed = r["status"].as_str() == Some("error");
    let why = r["error"].as_str().unwrap_or("");
    if failed && why != "compile" && !why.is_empty() {
        s.push_str(&format!("Failed: {why}\n"));
    }
    // compile errors also reach Unity's log as errors: they're listed above already
    let probs: Vec<String> = strings(&r["errors"]).into_iter().filter(|e| !(errs.len() > 0 && e.contains(": error CS"))).collect();
    if !probs.is_empty() {
        s.push_str("Errors and exceptions:\n");
        s.push_str(&probs.iter().take(15).map(|e| format!("- {}", clip(e, 300))).collect::<Vec<_>>().join("\n"));
        s.push('\n');
    }
    let said = strings(&r["logged"]);
    if !said.is_empty() {
        s.push_str("It logged:\n");
        s.push_str(&said.iter().take(30).map(|e| format!("- {}", clip(e, 300))).collect::<Vec<_>>().join("\n"));
        s.push('\n');
    }
    (s, !failed && errs.is_empty())
}

fn with_notes(notes: &[String], body: String) -> String {
    let mut s = notes.iter().map(|n| format!("{n}\n")).collect::<String>();
    s.push_str(&body);
    s.trim_end().to_string()
}

// ---------------------------------------------------------------------------------------------------------------
// Actions

fn check(editor: &Path, ws: &Path) -> Result<String, ToolError> {
    let notes = install(editor, ws)?;
    match connect(editor, ws)? {
        Way::Bridge => {
            let r = send(ws, json!({"action": "check"}), 600)?;
            let (body, ok) = bridge_report(&r);
            Ok(with_notes(&notes, if ok && strings(&r["errors"]).is_empty() { format!("Compiles with no errors.\n{body}") } else { body }))
        }
        Way::OneShot(why) => {
            let r = run_unity(editor, ws, &["-quit".into(), "-nographics".into()], "check", 600)?;
            let (body, ok) = report_run(ws, &r, 600);
            let warn = warnings_count(&r.log);
            let head = if ok && problems(&r.log).is_empty() {
                format!("Compiles with no errors{}.\n", if warn > 0 { format!(" ({warn} warnings)") } else { String::new() })
            } else {
                String::new()
            };
            Ok(with_notes(&notes, format!("(Ran Unity once for this: {why}.)\n{head}{body}")))
        }
    }
}

fn run_method(editor: &Path, ws: &Path, method: &str) -> Result<String, ToolError> {
    if !rx(r"^[A-Za-z_][\w]*(\.[A-Za-z_][\w]*)+$").is_match(method) {
        return Err(ToolError::Failed("method must be the full name of a static method, like MyEditorScript.Build or MyGame.Tools.BuildScene.Run".into()));
    }
    let notes = install(editor, ws)?;
    match connect(editor, ws)? {
        Way::Bridge => {
            let r = send(ws, json!({"action": "run", "method": method}), 600)?;
            let (body, ok) = bridge_report(&r);
            Ok(with_notes(&notes, if ok && strings(&r["errors"]).is_empty() { format!("Ran {method} with no errors.\n{body}") } else { body }))
        }
        Way::OneShot(why) => {
            let r = run_unity(editor, ws, &["-quit".into(), "-nographics".into(), "-executeMethod".into(), method.into()], "run", 600)?;
            let (body, ok) = report_run(ws, &r, 600);
            let said = logged(&r.log);
            let mut s = format!("(Ran Unity once for this: {why}.)\n");
            if ok && problems(&r.log).is_empty() {
                s.push_str(&format!("Ran {method} with no errors (Unity exit code {}).\n", r.code.unwrap_or(-1)));
            }
            if !said.is_empty() {
                s.push_str("It logged:\n");
                s.push_str(&said.iter().take(40).map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n"));
                s.push('\n');
            }
            s.push_str(&body);
            Ok(with_notes(&notes, s))
        }
    }
}

/// The project's scenes: the enabled ones in Build Settings first, then any others under Assets.
fn scenes(ws: &Path) -> Vec<String> {
    let mut out = vec![];
    if let Ok(t) = std::fs::read_to_string(ws.join("ProjectSettings").join("EditorBuildSettings.asset")) {
        let mut enabled = false;
        for l in t.lines() {
            let l = l.trim();
            if let Some(v) = l.strip_prefix("- enabled:") {
                enabled = v.trim() == "1";
            } else if let Some(p) = l.strip_prefix("path:") {
                let p = p.trim().to_string();
                if enabled && p.ends_with(".unity") && !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    let mut stack = vec![ws.join("Assets")];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|x| x == "unity").unwrap_or(false) {
                let r = rel(ws, &p);
                if !out.contains(&r) {
                    out.push(r);
                }
            }
        }
    }
    out
}

/// A key name as the Input System's Key enum member.
fn key_name(k: &str) -> Option<String> {
    let k = k.trim().to_lowercase();
    let named = match k.as_str() {
        "space" => "Space",
        "shift" | "leftshift" => "LeftShift",
        "ctrl" | "control" | "leftctrl" => "LeftCtrl",
        "alt" | "leftalt" => "LeftAlt",
        "up" | "uparrow" => "UpArrow",
        "down" | "downarrow" => "DownArrow",
        "left" | "leftarrow" => "LeftArrow",
        "right" | "rightarrow" => "RightArrow",
        "enter" | "return" => "Enter",
        "escape" | "esc" => "Escape",
        "tab" => "Tab",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.into());
    }
    let mut cs = k.chars();
    match (cs.next(), cs.next()) {
        (Some(c), None) if c.is_ascii_lowercase() => Some(c.to_ascii_uppercase().to_string()),
        (Some(c), None) if c.is_ascii_digit() => Some(format!("Digit{c}")),
        _ => None,
    }
}

fn keys_of(a: &Value) -> Vec<String> {
    match a.get("keys") {
        Some(Value::Array(v)) => v.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Some(Value::String(s)) => s.split([',', ' ', '+']).filter(|x| !x.trim().is_empty()).map(String::from).collect(),
        _ => vec![],
    }
}

/// The bundled Test Framework version (play runs as a PlayMode test), added to the manifest when it's missing.
fn ensure_test_framework(editor: &Path, ws: &Path) -> Result<Option<String>, ToolError> {
    if has_package(ws, "com.unity.test-framework") {
        return Ok(None);
    }
    let ver = editor_data(editor)
        .map(|d| d.join("Resources").join("PackageManager").join("BuiltInPackages").join("com.unity.test-framework").join("package.json"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["version"].as_str().map(String::from))
        .ok_or_else(|| ToolError::Failed("this needs the Unity Test Framework package, and it isn't in Packages/manifest.json or bundled with this editor".into()))?;
    let man = ws.join("Packages").join("manifest.json");
    let t = std::fs::read_to_string(&man).map_err(|e| ToolError::Failed(format!("couldn't read Packages/manifest.json: {e}")))?;
    let t2 = t.replacen("\"dependencies\": {", &format!("\"dependencies\": {{\n    \"com.unity.test-framework\": \"{ver}\","), 1);
    if t2 == t {
        return Err(ToolError::Failed("couldn't add the Unity Test Framework to Packages/manifest.json (no \"dependencies\" block)".into()));
    }
    std::fs::write(&man, t2).map_err(|e| ToolError::Failed(format!("couldn't write Packages/manifest.json: {e}")))?;
    Ok(Some(ver))
}

fn play(editor: &Path, ws: &Path, a: &Value, ctx: &mut Ctx) -> Result<String, ToolError> {
    let all = scenes(ws);
    let scene = match a["scene"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            let s = s.replace('\\', "/");
            let s = if s.ends_with(".unity") { s } else { format!("{s}.unity") };
            let s = if s.starts_with("Assets/") { s } else { all.iter().find(|x| x.ends_with(&format!("/{s}"))).cloned().unwrap_or(s) };
            if !ws.join(&s).is_file() && a["build"].as_str().unwrap_or("").is_empty() {
                return Err(ToolError::Failed(format!("there's no scene {s}. Scenes: {}", list_or_none(&all))));
            }
            s
        }
        None => all.first().cloned().ok_or_else(|| ToolError::Failed("the project has no scenes yet (pass scene, and build to make it first)".into()))?,
    };
    let build = a["build"].as_str().unwrap_or("").trim().to_string();
    if !build.is_empty() && !rx(r"^[A-Za-z_][\w]*(\.[A-Za-z_][\w]*)+$").is_match(&build) {
        return Err(ToolError::Failed("build must be the full name of a static method, like MyEditorScript.Build".into()));
    }
    let raw_keys = keys_of(a);
    let mut keys = vec![];
    for k in &raw_keys {
        match key_name(k) {
            Some(n) => keys.push(n),
            None => return Err(ToolError::Failed(format!("unknown key {k:?}: use letters, digits, space, shift, ctrl, alt, up, down, left, right, enter, escape or tab"))),
        }
    }
    let input_system = has_package(ws, "com.unity.inputsystem") && input_handler(ws) != 0;
    let mut notes = install(editor, ws)?;
    if !keys.is_empty() && !input_system {
        notes.push("Keys can only be pressed for games that read the Input System package; this project uses the old Input Manager, so no keys were pressed.".into());
    }
    let seconds = a["seconds"].as_f64().unwrap_or(5.0).clamp(1.0, 30.0);
    let shots = a["shots"].as_u64().unwrap_or(2).min(4);
    let out = crate::paths::sub("unity_play").join(sys::hex_id(8));
    let _ = std::fs::create_dir_all(&out);
    let params = json!({
        "scene": scene, "seconds": seconds, "keys": if input_system { keys.clone() } else { vec![] }, "watch": a["watch"].as_str().unwrap_or("").trim(),
        "shots": shots, "outDir": out.to_string_lossy(),
    });
    let probe = lumi_dir(ws).join("probe.json");
    let _ = std::fs::create_dir_all(lumi_dir(ws));
    std::fs::write(&probe, params.to_string()).map_err(|e| ToolError::Failed(format!("couldn't write {}: {e}", probe.display())))?;
    let mut xml: Option<String> = None;
    let ran = (|| -> Result<String, ToolError> {
        match connect(editor, ws)? {
            Way::Bridge => {
                let r = send(ws, json!({"action": "play", "method": build, "limit": seconds as u64 + 180}), seconds as u64 + 240)?;
                xml = r["xml"].as_str().filter(|x| !x.is_empty()).and_then(|x| std::fs::read_to_string(x).ok());
                if let Some(n) = r["note"].as_str().filter(|n| !n.is_empty()) {
                    notes.push(n.to_string());
                }
                let (body, ok) = bridge_report(&r);
                // when it played, its own report has the errors; otherwise say why it didn't
                Ok(if ok { String::new() } else { body })
            }
            Way::OneShot(why) => {
                notes.push(format!("(Ran Unity once per step for this: {why}.)"));
                if !build.is_empty() {
                    let b = run_unity(editor, ws, &["-quit".into(), "-nographics".into(), "-executeMethod".into(), build.clone()], "run", 600)?;
                    let (body, ok) = report_run(ws, &b, 600);
                    if !ok || !problems(&b.log).is_empty() {
                        return Ok(format!("The build method {build} failed, so the scene wasn't played:\n{body}"));
                    }
                }
                let results = out.join("results.xml");
                let run = run_unity(
                    editor,
                    ws,
                    &["-runTests".into(), "-testPlatform".into(), "PlayMode".into(), "-assemblyNames".into(), "LumiliteProbe".into(), "-testResults".into(), results.to_string_lossy().to_string()],
                    "play",
                    900,
                )?;
                let (body, ok) = report_run(ws, &run, 900);
                Ok(if ok && problems(&run.log).is_empty() { String::new() } else { body })
            }
        }
    })();
    let _ = std::fs::remove_file(&probe);
    let extra = ran?;
    let result = std::fs::read_to_string(out.join("result.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let s = match result {
        Some(r) => play_report(&r, &scene, seconds, &raw_keys, input_system, a, ctx),
        None => {
            let xml = xml.or_else(|| std::fs::read_to_string(out.join("results.xml")).ok()).unwrap_or_default();
            match probe_failure(&xml) {
                Some(why) => format!("The play stopped early, so there's nothing to report on how it ran. The reason:\n{why}"),
                None => "The scene didn't play, so there's nothing to report on how it ran.".to_string(),
            }
        }
    };
    let _ = std::fs::remove_dir_all(&out);
    Ok(with_notes(&notes, format!("{s}\n{extra}")))
}

fn play_report(r: &Value, scene: &str, seconds: f64, raw_keys: &[String], input_system: bool, a: &Value, ctx: &mut Ctx) -> String {
    let mut s = String::new();
    if let Some(b) = a["build"].as_str().filter(|b| !b.trim().is_empty()) {
        s.push_str(&format!("Ran {} first, then played", b.trim()));
    } else {
        s.push_str("Played");
    }
    let held = if raw_keys.is_empty() || !input_system { "no keys".to_string() } else { format!("{} held", raw_keys.join("+")) };
    s.push_str(&format!(" {} for {seconds}s with {held}.\n", r["scene"].as_str().filter(|x| !x.is_empty()).unwrap_or(scene)));
    match r["watch"].as_str() {
        Some(w) => {
            let comps = strings(&r["components"]).join(", ");
            s.push_str(&format!("{w} ({comps}): started at {} and ended at {}; height ranged {} to {}.\n", r["start"], r["end"], r["minY"], r["maxY"]));
            if let Some(tr) = r["track"].as_array() {
                s.push_str("Its path (time, position, its up and forward directions):\n");
                for p in tr {
                    s.push_str(&format!("  t={}s pos={} up={} forward={}\n", p["t"], p["pos"], p["up"], p["forward"]));
                }
            }
            let (anim, still) = (strings(&r["animated"]), strings(&r["still"]));
            if !anim.is_empty() {
                s.push_str(&format!("Parts that moved relative to it: {}\n", clip(&anim.join(", "), 800)));
            }
            if !still.is_empty() {
                s.push_str(&format!("Parts that didn't move: {}\n", clip(&still.join(", "), 800)));
            }
        }
        None => {
            let w = a["watch"].as_str().unwrap_or("").trim();
            if w.is_empty() {
                s.push_str("Nothing was watched (pass watch with the name of the object to follow, e.g. the player).\n");
            } else {
                s.push_str(&format!("There's no active GameObject named {w} in the scene.\n"));
            }
        }
    }
    let moved = strings(&r["moved"]);
    if moved.is_empty() {
        s.push_str("No top-level object in the scene moved.\n");
    } else {
        s.push_str(&format!("Top-level objects that moved: {}\n", moved.iter().take(12).cloned().collect::<Vec<_>>().join("; ")));
    }
    let cams = strings(&r["cameras"]);
    s.push_str(&format!("Cameras: {}\n", if cams.is_empty() { "none (the pictures are from a stand-in camera)".into() } else { cams.join(", ") }));
    let errs = strings(&r["errors"]);
    if errs.is_empty() {
        s.push_str("No errors or exceptions while it played.\n");
    } else {
        s.push_str("Errors while it played:\n");
        s.push_str(&counted(&errs).iter().map(|e| format!("- {}", clip(e, 300))).collect::<Vec<_>>().join("\n"));
        s.push('\n');
    }
    let said = strings(&r["logged"]);
    if !said.is_empty() {
        s.push_str("It logged:\n");
        s.push_str(&said.iter().take(20).map(|e| format!("- {}", clip(e, 200))).collect::<Vec<_>>().join("\n"));
        s.push('\n');
    }
    let mut pics = 0;
    for shot in r["shots"].as_array().cloned().unwrap_or_default() {
        let Some(f) = shot["file"].as_str() else { continue };
        if let Some(id) = std::fs::read(f).ok().and_then(|b| shots::save_image(&b)) {
            ctx.images.push(json!({"id": id, "label": format!("{scene} at {}s, from the game camera", shot["t"])}));
            pics += 1;
        }
    }
    if pics > 0 {
        s.push_str(&format!("{pics} picture{} from the game camera follow{}.\n", if pics == 1 { "" } else { "s" }, if pics == 1 { "s" } else { "" }));
    }
    s
}

/// A test results file, summarised.
fn test_summary(xml: &str, platform: &str) -> String {
    let attr = |tag: &str, name: &str| rx(&format!(r#"{name}="([^"]*)""#)).captures(tag).map(|c| c[1].to_string()).unwrap_or_default();
    let head = rx(r"<test-run[^>]*>").find(xml).map(|m| m.as_str().to_string()).unwrap_or_default();
    let mut s = format!(
        "{platform} tests: {} run, {} passed, {} failed, {} skipped.\n",
        attr(&head, "total"),
        attr(&head, "passed"),
        attr(&head, "failed"),
        attr(&head, "skipped")
    );
    let case = rx(r#"(?s)<test-case [^>]*result="Failed"[^>]*>.*?</test-case>"#);
    let msg = rx(r"(?s)<message><!\[CDATA\[(.*?)\]\]></message>");
    for c in case.find_iter(xml).take(15) {
        let full = attr(c.as_str(), "fullname");
        let m = msg.captures(c.as_str()).map(|m| m[1].trim().to_string()).unwrap_or_default();
        s.push_str(&format!("- FAILED {full}: {}\n", clip(&m, 400)));
    }
    if platform == "PlayMode" && attr(&head, "total") == "0" {
        s.push_str("(No PlayMode tests were found: they need an assembly definition that references UnityEngine.TestRunner and UnityEditor.TestRunner, and the Unity Test Framework package.)\n");
    }
    s
}

fn test(editor: &Path, ws: &Path, a: &Value) -> Result<String, ToolError> {
    let platform = match a["platform"].as_str().unwrap_or("PlayMode").to_lowercase().as_str() {
        "editmode" | "edit" => "EditMode",
        _ => "PlayMode",
    };
    let filter = a["filter"].as_str().map(str::trim).unwrap_or("").to_string();
    let notes = install(editor, ws)?;
    match connect(editor, ws)? {
        Way::Bridge => {
            let r = send(ws, json!({"action": "test", "platform": platform, "filter": filter}), 900)?;
            let (body, _) = bridge_report(&r);
            let xml = r["xml"].as_str().and_then(|p| std::fs::read_to_string(p).ok().map(|t| (p.to_string(), t)));
            let s = match xml {
                Some((p, t)) => {
                    let _ = std::fs::remove_file(p);
                    format!("{}{body}", test_summary(&t, platform))
                }
                None => format!("No test results came back ({platform}).\n{body}"),
            };
            Ok(with_notes(&notes, s))
        }
        Way::OneShot(why) => {
            let out = crate::paths::sub("unity_play").join(sys::hex_id(8));
            let _ = std::fs::create_dir_all(&out);
            let results = out.join("results.xml");
            let mut args: Vec<String> = vec!["-runTests".into(), "-testPlatform".into(), platform.into(), "-testResults".into(), results.to_string_lossy().to_string()];
            if !filter.is_empty() {
                args.push("-testFilter".into());
                args.push(filter);
            }
            let run = run_unity(editor, ws, &args, "test", 900)?;
            let (body, _) = report_run(ws, &run, 900);
            let xml = std::fs::read_to_string(&results).unwrap_or_default();
            let _ = std::fs::remove_dir_all(&out);
            let s = if xml.is_empty() { format!("No test results came back ({platform}).\n{body}") } else { format!("{}{body}", test_summary(&xml, platform)) };
            Ok(with_notes(&notes, format!("(Ran Unity once for this: {why}.)\n{s}")))
        }
    }
}

fn run(a: &Value, ctx: &mut Ctx) -> Result<String, ToolError> {
    let p = project(&ctx.workspace).ok_or_else(|| ToolError::Failed("this workspace isn't a Unity project".into()))?;
    let ws = p.root.clone();
    let editor = p.editor.ok_or_else(|| {
        ToolError::Failed(format!(
            "Unity {} isn't installed (installed through Unity Hub: {}). Ask your user to install it with Unity Hub.",
            p.version,
            list_or_none(&installed_versions())
        ))
    })?;
    match a["action"].as_str().unwrap_or("") {
        "check" => check(&editor, &ws),
        "run" => run_method(&editor, &ws, a["method"].as_str().unwrap_or("").trim()),
        "play" => play(&editor, &ws, a, ctx),
        "test" => test(&editor, &ws, a),
        _ => Err(ToolError::Failed("action must be check, run, play or test".into())),
    }
}

pub struct UnityTool;

impl Tool for UnityTool {
    fn name(&self) -> &str {
        NAME
    }

    fn schema(&self) -> Value {
        json!({"type": "function", "function": {"name": NAME, "description":
            "Use Unity for this project and get back only what matters. It works through the Unity editor if it's open, otherwise through \
a Unity it keeps open in the background while you work (the first call starts it, which takes a minute or so). action: check (compile; lists errors with file and line), run (call a static method of an editor script, \
e.g. MyBuilder.Build to build and save a scene; method: its full name; says what it logged and any errors), play (play a scene for \
`seconds` (default 5) with `keys` held, e.g. [\"w\"] or [\"w\",\"space\"]; `watch`: the GameObject to follow, e.g. the player; reports its path, \
height and facing over time, which of its child parts moved, which objects moved, errors, and shows pictures from the game camera; \
`shots`: how many pictures, 0-4, default 2; `build`: a static method to run first, e.g. MyBuilder.Build, so a rebuilt scene plays \
in one go), test (run the project's own tests; platform: PlayMode or EditMode; filter: a test name).",
            "parameters": {"type": "object", "properties": {
                "action": {"type": "string", "enum": ["check", "run", "play", "test"]},
                "method": {"type": "string"},
                "scene": {"type": "string"},
                "seconds": {"type": "number"},
                "keys": {"type": "array", "items": {"type": "string"}},
                "watch": {"type": "string"},
                "shots": {"type": "integer"},
                "build": {"type": "string"},
                "platform": {"type": "string", "enum": ["PlayMode", "EditMode"]},
                "filter": {"type": "string"}},
                "required": ["action"]}}})
    }

    fn gate(&self, a: &Value, _ctx: &Ctx) -> Result<(String, String, String, bool, String), ToolError> {
        let action = a["action"].as_str().unwrap_or("");
        let summary = match action {
            "run" => format!("unity run {}", a["method"].as_str().unwrap_or("")),
            "play" => {
                let keys = keys_of(a);
                let scene = a["scene"].as_str().unwrap_or("");
                let build = a["build"].as_str().unwrap_or("").trim();
                // a build method runs editor code first, like `run`: it isn't only a look at the game (approvals::own_view)
                let verb = if build.is_empty() { "unity play".to_string() } else { format!("unity build with {build}, then play") };
                format!("{verb} {}{}", if scene.is_empty() { "the first scene".into() } else { scene.to_string() }, if keys.is_empty() { String::new() } else { format!(" holding {}", keys.join("+")) })
            }
            _ => format!("unity {action}"),
        };
        // Unity runs the project's own code (editor scripts, the game): the same approval as running a command
        Ok((summary.clone(), "Runs this project in Unity (the open editor, or one in the background); it runs the project's own scripts.".into(), summary, false, String::new()))
    }

    fn call(&self, a: &Value, ctx: &mut Ctx) -> Result<String, ToolError> {
        run(a, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_errors_are_deduplicated() {
        let log = "Assets\\A.cs(3,5): error CS0103: The name 'x' does not exist\nAssets\\A.cs(3,5): error CS0103: The name 'x' does not exist\nAssets/B.cs(1,1): warning CS0168: unused\n";
        assert_eq!(compile_errors(log), vec!["Assets/A.cs(3,5): CS0103 The name 'x' does not exist".to_string()]);
        assert_eq!(warnings_count(log), 1);
    }

    #[test]
    fn probe_failures_are_explained() {
        let xml = r#"<test-case id="1002" name="Play" result="Failed"><failure><message><![CDATA[Unhandled log message: '[Exception] NullReferenceException: boom'.]]></message><stack-trace><![CDATA[MechController.AnimateLegs (System.Boolean moving) (at Assets/Scripts/MechController.cs:107)
UnityEngine.Something ()
]]></stack-trace></failure></test-case>"#;
        assert_eq!(counted(&["a".into(), "b".into(), "a".into()]), vec!["a (×2)".to_string(), "b".to_string()]);
        let why = probe_failure(xml).unwrap();
        assert!(why.contains("NullReferenceException: boom") && why.contains("MechController.cs:107"), "{why}");
        assert!(probe_failure("<test-run></test-run>").is_none());
    }

    #[test]
    fn exceptions_skip_unity_noise() {
        let log = "InvalidOperationException: Sequence contains no elements\n  at UnityEditor.Search.SearchDatabase.GetDefaultSearchDatabase ()\n\n\
NullReferenceException: Object reference not set\nMech.Update () (at Assets/Scripts/Mech.cs:12)\n\n";
        let p = problems(log);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains("NullReference") && p[0].contains("Assets/Scripts/Mech.cs:12"), "{p:?}");
    }

    #[test]
    fn debug_log_messages_are_found() {
        let log = "noise\n\nBuilt the scene\nUnityEngine.Debug:Log (object)\nBuilder:Build () (at Assets/Editor/Builder.cs:9)\n\n";
        assert_eq!(logged(log), vec!["Built the scene".to_string()]);
        let log = "\nMade 4 legs\nUnityEngine.StackTraceUtility:ExtractStackTrace ()\nUnityEngine.DebugLogHandler:LogFormat (UnityEngine.LogType,UnityEngine.Object,string,object[])\nUnityEngine.Logger:Log (UnityEngine.LogType,object)\nUnityEngine.Debug:Log (object)\nMechBuilder:Build () (at Assets/Editor/MechBuilder.cs:20)\n\n";
        assert_eq!(logged(log), vec!["Made 4 legs".to_string()]);
    }

    #[test]
    fn keys() {
        assert_eq!(key_name("w").as_deref(), Some("W"));
        assert_eq!(key_name("Space").as_deref(), Some("Space"));
        assert_eq!(key_name("3").as_deref(), Some("Digit3"));
        assert!(key_name("w; rm").is_none());
        assert_eq!(keys_of(&json!({"keys": "w+space"})), vec!["w", "space"]);
    }

    #[test]
    fn methods_must_be_plain_names() {
        let ws = Path::new(".");
        assert!(run_method(Path::new("nope"), ws, "Build; rm -rf").is_err());
    }

    /// Runs Unity for real: LUMILITE_UNITY_PROJECT=<a Unity project with a Mech> cargo test unity::tests::live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live() {
        let ws = std::env::var("LUMILITE_UNITY_PROJECT").expect("set LUMILITE_UNITY_PROJECT");
        let mut ctx = Ctx { workspace: ws.clone(), settings: json!({}), images: vec![], conversation: String::new() };
        println!("GUIDE:\n{}\n", guide(&ws).unwrap());
        for a in [
            json!({"action": "check"}),
            json!({"action": "play", "keys": ["w"], "watch": "Mech", "seconds": 4}),
            json!({"action": "check"}),
            json!({"action": "run", "method": "Nope.Build"}),
            json!({"action": "play", "watch": "Nope", "shots": 0, "seconds": 1}),
            json!({"action": "test", "platform": "EditMode"}),
            json!({"action": "play", "build": std::env::var("LUMILITE_UNITY_BUILD").unwrap_or("Nope.Build".into()), "keys": "w", "watch": "Mech", "seconds": 2, "shots": 1}),
        ] {
            let t0 = std::time::Instant::now();
            let r = run(&a, &mut ctx);
            println!("=== {a} ({:.0}s)\n{}\n", t0.elapsed().as_secs_f32(), match r { Ok(t) => t, Err(e) => format!("ERR {e}") });
        }
        println!("IMAGES: {:?}", ctx.images);
        assert!(!Path::new(&ws).join("Library").join("Lumilite").join("probe.json").exists(), "the probe's orders were left behind");
        release_all();
    }

    #[test]
    fn finds_a_project() {
        let dir = std::env::temp_dir().join(format!("ln-unity-{}", sys::hex_id(6)));
        std::fs::create_dir_all(dir.join("Assets").join("Scenes")).unwrap();
        std::fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        std::fs::write(dir.join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 6000.3.30f1\nm_EditorVersionWithRevision: x\n").unwrap();
        std::fs::write(dir.join("Assets/Scenes/Main.unity"), "").unwrap();
        let ws = dir.to_string_lossy().to_string();
        assert_eq!(project(&ws).unwrap().version, "6000.3.30f1");
        assert_eq!(scenes(&dir), vec!["Assets/Scenes/Main.unity".to_string()]);
        assert!(guide(&ws).unwrap().contains("unity tool"));
        // a workspace holding the project in a folder
        let outer = std::env::temp_dir().join(format!("ln-gamedev-{}", sys::hex_id(6)));
        std::fs::create_dir_all(outer.join("godot")).unwrap();
        std::fs::rename(&dir, outer.join("unity")).unwrap();
        let o = outer.to_string_lossy().to_string();
        assert_eq!(project(&o).unwrap().root, outer.join("unity"));
        assert!(guide(&o).unwrap().contains("folder unity/"), "{}", guide(&o).unwrap());
        assert!(!available(&outer.join("godot").to_string_lossy()));
        let _ = std::fs::remove_dir_all(outer);
    }
}
