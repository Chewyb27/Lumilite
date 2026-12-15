//! Language servers for the code tab: errors and warnings as you type (diagnostics) and colours that know what each
//! name is (semantic tokens: a type, a function, a macro...), which a grammar alone can't tell.
//!
//! Lumilite brings its own servers rather than depending on what a PC happens to have: a pinned release of each,
//! downloaded from the project's official GitHub releases into <components>/lsp/<id> the first time it's wanted (the
//! code tab offers it), checked against its SHA-256 before it is unpacked. settings.lsp.<id>.path can point at another
//! build instead.
//!
//!   clangd         C and C++ (and Unreal projects, once compile_commands.json exists: see unreal_compile_db)
//!   rust-analyzer  Rust
//!   ty             Python (Astral's type checker: one exe, no Python needed to run it)
//!   omnisharp      C#, run on a private copy of Microsoft's .NET runtime downloaded with it. Whole projects load
//!                  when a .NET SDK is installed; without one each file is still checked on its own.
//!
//! One server runs per language and workspace; the code tab sends whole-document syncs (POST /api/lsp/sync) and reads
//! diagnostics and tokens back (GET /api/lsp/diagnostics, /api/lsp/tokens). Servers stop when Lumilite does, or when
//! another workspace starts one.

use crate::model_fetch::{self, FileInfo};
use crate::{paths, settings, sys};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::Duration;

// ---------------------------------------------------------------- the servers Lumilite knows
pub struct Def {
    pub id: &'static str,
    pub name: &'static str,
    /// What it's for, in the words the code tab uses ("C++ errors and type colours").
    pub what: &'static str,
    exts: &'static [&'static str],
    /// The program to run, found by name in the install folder.
    exe: &'static str,
    /// Arguments before `args` when Lumilite's own copy runs ({dir}: its install folder), e.g. the .dll that a
    /// private dotnet.exe runs. A path from settings runs the server directly, with `args` only.
    own_args: &'static [&'static str],
    args: &'static [&'static str],
    version: &'static str,
    pkgs: &'static [Pkg],
}

/// One download: a zip, unpacked into <install folder>/<into>.
struct Pkg {
    url: &'static str,
    bytes: u64,
    sha256: &'static str,
    into: &'static str,
}

impl Def {
    fn bytes(&self) -> u64 {
        self.pkgs.iter().map(|p| p.bytes).sum()
    }
}

pub const DEFS: &[Def] = &[
    Def {
        id: "clangd",
        name: "clangd",
        what: "C and C++",
        exts: &["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "hxx", "inl", "ino"],
        exe: "clangd.exe",
        own_args: &[],
        // no background index: errors and colours only need the open file, and indexing a whole Unreal engine takes
        // hours and gigabytes
        args: &["--background-index=false", "--header-insertion=never", "--log=error", "--pch-storage=memory"],
        version: "23.1.0",
        pkgs: &[Pkg {
            url: "https://github.com/clangd/clangd/releases/download/23.1.0/clangd-windows-23.1.0.zip",
            bytes: 29_690_805,
            sha256: "23412a240756a162e7b98a282f36aa2a23a88db5ce16a0cbc4fef7253768c810",
            into: "",
        }],
    },
    Def {
        id: "rust-analyzer",
        name: "rust-analyzer",
        what: "Rust",
        exts: &["rs"],
        exe: "rust-analyzer.exe",
        own_args: &[],
        args: &[],
        version: "2026-12-07",
        pkgs: &[Pkg {
            url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-07/rust-analyzer-x86_64-pc-windows-msvc.zip",
            bytes: 18_181_703,
            sha256: "d64c934956b50792f121edc8286c1995c8d54ab127de6c061b6e5ded99a18fe5",
            into: "",
        }],
    },
    Def {
        id: "ty",
        name: "ty",
        what: "Python",
        exts: &["py", "pyi", "pyw"],
        exe: "ty.exe",
        own_args: &[],
        args: &["server"],
        version: "1.3.0",
        pkgs: &[Pkg {
            url: "https://github.com/astral-sh/ty/releases/download/1.3.0/ty-x86_64-pc-windows-msvc.zip",
            bytes: 15_811_079,
            sha256: "510d563c43348b9166f7ffd2db83910855f14867b5db00ef91a2ae5867cd862f",
            into: "",
        }],
    },
    Def {
        id: "omnisharp",
        name: "OmniSharp",
        what: "C#",
        exts: &["cs", "csx"],
        exe: "dotnet.exe",
        own_args: &["{dir}\\omnisharp\\OmniSharp.dll"],
        // no NuGet restores behind the user's back: errors and colours don't need them
        args: &["-lsp", "DotNet:enablePackageRestore=false"],
        version: "2.0.0+10.0.16",
        pkgs: &[
            Pkg {
                url: "https://github.com/OmniSharp/omnisharp-roslyn/releases/download/v2.0.0/omnisharp-win-x64.zip",
                bytes: 53_352_231,
                sha256: "05e961233b4b620f46e6bd46d762122e3008f49b01e6fd31c8d7a70e917f7bfb",
                into: "omnisharp",
            },
            // OmniSharp 2 is built for .NET 10 and doesn't carry it: Microsoft's runtime zip (MIT), run privately
            Pkg {
                url: "https://builds.dotnet.microsoft.com/dotnet/Runtime/10.0.16/dotnet-runtime-10.0.16-win-x64.zip",
                bytes: 36_983_775,
                sha256: "d1259eddbd6dcbceee3ec848373bbd22dffc49961807fea1912e2da29ce61e74",
                into: "dotnet",
            },
        ],
    },
];

fn def_for(path: &str) -> Option<&'static Def> {
    let ext = Path::new(path).extension()?.to_string_lossy().to_lowercase();
    DEFS.iter().find(|d| d.exts.contains(&ext.as_str()))
}

fn def(id: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.id == id)
}

fn dir(d: &Def) -> PathBuf {
    paths::components_dir().join("lsp").join(d.id)
}

fn find_in(dir: &Path, name: &str) -> Option<PathBuf> {
    walkdir::WalkDir::new(dir).max_depth(4).into_iter().flatten().find(|e| e.file_type().is_file() && e.file_name().eq_ignore_ascii_case(name)).map(|e| e.into_path())
}

/// The server to run: settings.lsp.<id>.path if it is set and exists, else Lumilite's own installed copy.
fn exe_for(d: &Def) -> Option<PathBuf> {
    let st = settings::load();
    let custom = st["lsp"][d.id]["path"].as_str().unwrap_or("").trim().to_string();
    if !custom.is_empty() {
        return Some(PathBuf::from(custom)).filter(|p| p.is_file());
    }
    let v = std::fs::read_to_string(dir(d).join(".version")).unwrap_or_default();
    if v.trim() != d.version {
        return None;
    }
    find_in(&dir(d), d.exe)
}

fn enabled(d: &Def) -> bool {
    settings::load()["lsp"][d.id]["enabled"].as_bool().unwrap_or(true)
}

// ---------------------------------------------------------------- installing
static INSTALL: LazyLock<Mutex<HashMap<&'static str, Value>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static CANCEL: AtomicBool = AtomicBool::new(false);

/// Download and unpack a server (in the background; install_state says how it's going).
pub fn install(id: &str) -> Result<(), String> {
    let d = def(id).ok_or("no such language server")?;
    {
        let mut jobs = INSTALL.lock().unwrap();
        if jobs.get(d.id).is_some_and(|j| j["state"] == "running") {
            return Ok(());
        }
        jobs.insert(d.id, json!({"state": "running", "done": 0, "total": d.bytes()}));
    }
    std::thread::spawn(move || {
        let r = (|| -> Result<(), String> {
            let target = dir(d);
            let lsp = paths::components_dir().join("lsp");
            std::fs::create_dir_all(&lsp).map_err(|e| e.to_string())?;
            // everything is downloaded and checked before the old copy is touched
            let mut zips = vec![];
            let mut before = 0;
            for (i, p) in d.pkgs.iter().enumerate() {
                let zip = lsp.join(format!("{}-{}-{i}.zip", d.id, d.version.replace('+', "-")));
                let name = p.url.rsplit('/').next().unwrap_or("server.zip").to_string();
                let info = FileInfo { name, size: p.bytes, sha256: Some(p.sha256.into()) };
                let set = |n: u64| {
                    if let Some(j) = INSTALL.lock().unwrap().get_mut(d.id) {
                        j["done"] = json!(before + n);
                    }
                };
                model_fetch::fetch(p.url, &zip, &info, &set, &|l| sys::log(&format!("lsp: {l}")), &CANCEL)?;
                before += p.bytes;
                zips.push((zip, p.into));
            }
            let _ = std::fs::remove_dir_all(&target);
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            for (zip, into) in zips {
                crate::zip::unzip_into(&zip, &target.join(into))?;
                let _ = std::fs::remove_file(&zip);
            }
            if find_in(&target, d.exe).is_none() {
                return Err(format!("the download unpacked without {}", d.exe));
            }
            std::fs::write(target.join(".version"), d.version).map_err(|e| e.to_string())?;
            sys::log(&format!("lsp: installed {} {}", d.id, d.version));
            Ok(())
        })();
        INSTALL.lock().unwrap().insert(d.id, match r {
            Ok(()) => json!({"state": "done"}),
            Err(e) => {
                sys::log(&format!("lsp: installing {} failed: {e}", d.id));
                json!({"state": "failed", "error": e})
            }
        });
    });
    Ok(())
}

// ---------------------------------------------------------------- talking to a server (JSON-RPC over stdio)
struct Conn {
    def: &'static Def,
    ws: String,
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    ready: AtomicBool,
    alive: AtomicBool,
    /// What the server is doing, in a few words ("starting", "ready", "indexing 40%"...), or why it stopped.
    status: Mutex<String>,
    /// Token kinds, in the order the server numbers them (from its initialize reply).
    legend: Mutex<Vec<String>>,
    /// Open documents: path key -> version.
    docs: Mutex<HashMap<String, (i64, String)>>,
    /// Servers that give a file's diagnostics when asked (textDocument/diagnostic, ty) rather than sending them:
    /// keys of files to ask about go to a thread that asks, one at a time.
    pull: AtomicBool,
    pull_tx: Mutex<mpsc::Sender<String>>,
    /// Documents sent before the server was ready: path key -> (uri, language, text).
    queued: Mutex<HashMap<String, (String, String, String)>>,
    /// Diagnostics by path key, each with the sequence number they arrived at.
    diags: Mutex<HashMap<String, (u64, Vec<Value>)>>,
    seq: AtomicU64,
    /// Work the server has said it is doing ($/progress): token -> (title, percentage), in the order it began.
    work: Mutex<Vec<(String, String, Option<u64>)>>,
}

static SERVERS: LazyLock<Mutex<Vec<Arc<Conn>>>> = LazyLock::new(|| Mutex::new(vec![]));

/// A path in one spelling, for matching what the server says to what the editor has open.
fn key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    if cfg!(windows) { s.to_lowercase() } else { s }
}

fn uri_of(p: &Path) -> String {
    url::Url::from_file_path(p).map(|u| u.to_string()).unwrap_or_default()
}

fn key_of_uri(uri: &str) -> Option<String> {
    url::Url::parse(uri).ok()?.to_file_path().ok().map(|p| key(&p))
}

fn language_id(path: &Path) -> String {
    match path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("rs") => "rust",
        Some("c") => "c",
        Some("py" | "pyi" | "pyw") => "python",
        Some("cs" | "csx") => "csharp",
        _ => "cpp",
    }
    .into()
}

impl Conn {
    fn send(&self, msg: &Value) -> Result<(), String> {
        let body = msg.to_string();
        let mut w = self.stdin.lock().unwrap();
        write!(w, "Content-Length: {}\r\n\r\n{body}", body.len()).and_then(|_| w.flush()).map_err(|e| {
            self.alive.store(false, Ordering::Relaxed);
            format!("{} stopped ({e})", self.def.name)
        })
    }

    fn notify(&self, method: &str, params: Value) {
        let _ = self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().insert(id, tx);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let r = rx.recv_timeout(timeout);
        self.pending.lock().unwrap().remove(&id);
        let msg = r.map_err(|_| format!("{} didn't answer {method} in time", self.def.name))?;
        if let Some(e) = msg.get("error") {
            return Err(e["message"].as_str().unwrap_or("error").to_string());
        }
        Ok(msg["result"].clone())
    }

    fn set_status(&self, s: impl Into<String>) {
        *self.status.lock().unwrap() = s.into();
    }

    /// Everything the server sends, until its output closes.
    fn read_loop(self: Arc<Self>, out: impl Read) {
        let mut r = BufReader::new(out);
        loop {
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) | Err(_) => return self.died(),
                    Ok(_) => {}
                }
                let line = line.trim();
                if line.is_empty() {
                    break;
                }
                if let Some(v) = line.strip_prefix("Content-Length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; len];
            if r.read_exact(&mut body).is_err() {
                return self.died();
            }
            let Ok(msg) = serde_json::from_slice::<Value>(&body) else { continue };
            self.handle(msg);
        }
    }

    fn died(&self) {
        self.alive.store(false, Ordering::Relaxed);
        let was = self.status.lock().unwrap().clone();
        if !was.starts_with("stopped") {
            self.set_status(format!("stopped (see {})", log_path(self.def).display()));
        }
        // anyone still waiting hears nothing more
        self.pending.lock().unwrap().clear();
    }

    fn handle(&self, msg: Value) {
        let method = msg["method"].as_str().unwrap_or("");
        if std::env::var_os("LUMILITE_LSP_TRACE").is_some() {
            sys::log(&format!("lsp {} <- {}", self.def.id, msg.to_string().chars().take(400).collect::<String>()));
        }
        match (msg.get("id"), method) {
            // a reply to one of our requests
            (Some(id), "") => {
                if let Some(tx) = id.as_u64().and_then(|i| self.pending.lock().unwrap().remove(&i)) {
                    let _ = tx.send(msg);
                }
            }
            // the server asks us something: answer so it never waits
            (Some(id), m) => {
                let result = match m {
                    "workspace/configuration" => json!(vec![Value::Null; msg["params"]["items"].as_array().map_or(0, Vec::len)]),
                    "workspace/workspaceFolders" => json!([{"uri": uri_of(Path::new(&self.ws)), "name": "workspace"}]),
                    // the server knows more now (a project finished loading): ask again about every open file
                    "workspace/diagnostic/refresh" => {
                        let tx = self.pull_tx.lock().unwrap();
                        for k in self.docs.lock().unwrap().keys() {
                            let _ = tx.send(k.clone());
                        }
                        Value::Null
                    }
                    _ => Value::Null,
                };
                let _ = self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            (None, "textDocument/publishDiagnostics") => {
                let p = &msg["params"];
                if let Some(k) = p["uri"].as_str().and_then(key_of_uri) {
                    let n = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
                    self.diags.lock().unwrap().insert(k, (n, p["diagnostics"].as_array().cloned().unwrap_or_default()));
                }
            }
            (None, "$/progress") => {
                let p = &msg["params"];
                let token = p["token"].to_string();
                let v = &p["value"];
                let mut work = self.work.lock().unwrap();
                match v["kind"].as_str() {
                    Some("begin") => {
                        work.retain(|w| w.0 != token);
                        work.push((token, v["title"].as_str().unwrap_or("working").to_lowercase(), v["percentage"].as_u64()));
                    }
                    Some("report") => {
                        if let Some(w) = work.iter_mut().find(|w| w.0 == token) {
                            w.2 = v["percentage"].as_u64().or(w.2);
                        }
                    }
                    Some("end") => work.retain(|w| w.0 != token),
                    _ => {}
                }
                if self.ready.load(Ordering::Relaxed) {
                    let s = match work.last() {
                        Some((_, title, Some(pct))) => format!("{title} {pct}%"),
                        Some((_, title, None)) => title.clone(),
                        None => "ready".into(),
                    };
                    drop(work);
                    self.set_status(s);
                }
            }
            _ => {}
        }
    }

    fn open_now(&self, k: &str, uri: &str, lang: &str, text: &str) {
        let mut docs = self.docs.lock().unwrap();
        match docs.get_mut(k) {
            Some((v, _)) => {
                *v += 1;
                self.notify("textDocument/didChange", json!({"textDocument": {"uri": uri, "version": *v}, "contentChanges": [{"text": text}]}));
            }
            None => {
                docs.insert(k.to_string(), (1, uri.to_string()));
                self.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": lang, "version": 1, "text": text}}));
            }
        }
        drop(docs);
        if self.pull.load(Ordering::Relaxed) {
            let _ = self.pull_tx.lock().unwrap().send(k.to_string());
        }
    }

    /// Ask the server for the diagnostics of each file sent here, newest text first; what it says is kept only if
    /// the file hasn't changed again meanwhile (the next ask covers that).
    fn pull_loop(self: Arc<Self>, rx: mpsc::Receiver<String>) {
        while let Ok(first) = rx.recv() {
            let mut keys = vec![first];
            while let Ok(k) = rx.try_recv() {
                keys.push(k);
            }
            keys.dedup();
            let mut seen = std::collections::HashSet::new();
            for k in keys.into_iter().rev().filter(|k| seen.insert(k.clone())) {
                if !self.alive.load(Ordering::Relaxed) {
                    return;
                }
                let Some((ver, uri)) = self.docs.lock().unwrap().get(&k).cloned() else { continue };
                let Ok(r) = self.request("textDocument/diagnostic", json!({"textDocument": {"uri": uri}}), Duration::from_secs(60)) else { continue };
                if self.docs.lock().unwrap().get(&k).map(|d| d.0) != Some(ver) || r["kind"] != "full" {
                    continue;
                }
                let n = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
                self.diags.lock().unwrap().insert(k, (n, r["items"].as_array().cloned().unwrap_or_default()));
            }
        }
    }
}

/// What each server is told at the start, beyond the standard.
fn init_options(d: &Def) -> Value {
    match d.id {
        // cargo check after each save: the borrow checker's and the compiler's errors, not only rust-analyzer's own
        "rust-analyzer" => json!({"checkOnSave": true}),
        _ => json!({}),
    }
}

fn log_path(d: &Def) -> PathBuf {
    paths::components_dir().join("lsp").join(format!("{}.log", d.id))
}

fn start(d: &'static Def, ws: &str) -> Result<Arc<Conn>, String> {
    let exe = exe_for(d).ok_or_else(|| format!("{} isn't installed", d.name))?;
    let log = std::fs::File::create(log_path(d)).map_err(|e| e.to_string())?;
    let mut cmd = sys::command(&exe);
    if exe.starts_with(dir(d)) {
        let own = dir(d).to_string_lossy().into_owned();
        cmd.args(d.own_args.iter().map(|a| a.replace("{dir}", &own)));
    }
    cmd.env("DOTNET_CLI_TELEMETRY_OPTOUT", "1").env("DOTNET_NOLOGO", "1");
    cmd.args(d.args).current_dir(ws).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::from(log));
    let mut child = cmd.spawn().map_err(|e| format!("{} couldn't start: {e}", d.name))?;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (pull_tx, pull_rx) = mpsc::channel();
    let c = Arc::new(Conn {
        def: d,
        ws: ws.to_string(),
        stdin: Mutex::new(stdin),
        child: Mutex::new(child),
        next_id: AtomicU64::new(1),
        pending: Mutex::new(HashMap::new()),
        ready: AtomicBool::new(false),
        alive: AtomicBool::new(true),
        status: Mutex::new("starting".into()),
        legend: Mutex::new(vec![]),
        docs: Mutex::new(HashMap::new()),
        pull: AtomicBool::new(false),
        pull_tx: Mutex::new(pull_tx),
        queued: Mutex::new(HashMap::new()),
        diags: Mutex::new(HashMap::new()),
        seq: AtomicU64::new(0),
        work: Mutex::new(vec![]),
    });
    let reader = c.clone();
    std::thread::spawn(move || reader.read_loop(stdout));
    let puller = c.clone();
    std::thread::spawn(move || puller.pull_loop(pull_rx));
    let init = c.clone();
    std::thread::spawn(move || {
        let params = json!({
            "processId": std::process::id(),
            "rootUri": uri_of(Path::new(&init.ws)),
            "workspaceFolders": [{"uri": uri_of(Path::new(&init.ws)), "name": "workspace"}],
            "capabilities": {
                "general": {"positionEncodings": ["utf-16"]},
                "window": {"workDoneProgress": true},
                "textDocument": {
                    "synchronization": {"didSave": true},
                    "publishDiagnostics": {"relatedInformation": false},
                    "diagnostic": {"dynamicRegistration": false, "relatedDocumentSupport": false},
                    "semanticTokens": {
                        "requests": {"full": true},
                        "tokenTypes": ["namespace", "type", "class", "enum", "interface", "struct", "typeParameter", "parameter", "variable",
                            "property", "enumMember", "event", "function", "method", "macro", "keyword", "modifier", "comment", "string",
                            "number", "regexp", "operator", "decorator", "concept", "builtinType", "typeAlias", "lifetime", "selfKeyword"],
                        "tokenModifiers": ["declaration", "definition", "readonly", "static", "deprecated", "defaultLibrary"],
                        "formats": ["relative"],
                    },
                },
            },
            "initializationOptions": init_options(init.def),
        });
        match init.request("initialize", params, Duration::from_secs(120)) {
            Ok(r) => {
                let legend = r["capabilities"]["semanticTokensProvider"]["legend"]["tokenTypes"].as_array().cloned().unwrap_or_default();
                *init.legend.lock().unwrap() = legend.iter().filter_map(|t| t.as_str().map(String::from)).collect();
                init.pull.store(!r["capabilities"]["diagnosticProvider"].is_null(), Ordering::Relaxed);
                init.notify("initialized", json!({}));
                init.ready.store(true, Ordering::Relaxed);
                init.set_status("ready");
                let queued: Vec<_> = init.queued.lock().unwrap().drain().collect();
                for (k, (uri, lang, text)) in queued {
                    init.open_now(&k, &uri, &lang, &text);
                }
            }
            Err(e) => {
                init.set_status(format!("stopped: {e}"));
                init.alive.store(false, Ordering::Relaxed);
                let _ = init.child.lock().unwrap().kill();
            }
        }
    });
    Ok(c)
}

/// The running server for this file's language in this workspace, started if it isn't running.
fn conn_for(d: &'static Def, ws: &str) -> Result<Arc<Conn>, String> {
    let mut list = SERVERS.lock().unwrap();
    // servers of other workspaces, and ones that died, are let go
    list.retain(|c| {
        let keep = c.alive.load(Ordering::Relaxed) && (c.ws.eq_ignore_ascii_case(ws) || c.def.id != d.id);
        if !keep {
            stop(c);
        }
        keep
    });
    if let Some(c) = list.iter().find(|c| c.def.id == d.id) {
        return Ok(c.clone());
    }
    let c = start(d, ws)?;
    list.push(c.clone());
    Ok(c)
}

fn stop(c: &Conn) {
    if c.alive.swap(false, Ordering::Relaxed) {
        let _ = c.send(&json!({"jsonrpc": "2.0", "id": 0, "method": "shutdown"}));
        c.notify("exit", Value::Null);
    }
    let mut child = c.child.lock().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    if !matches!(child.try_wait(), Ok(Some(_))) {
        sys::kill_tree(&mut child);
    }
}

/// Stop every server (Lumilite is closing).
pub fn shutdown() {
    for c in SERVERS.lock().unwrap().drain(..) {
        stop(&c);
    }
}

fn running(id: &str) -> Option<Arc<Conn>> {
    SERVERS.lock().unwrap().iter().find(|c| c.def.id == id && c.alive.load(Ordering::Relaxed)).cloned()
}

// ---------------------------------------------------------------- what the code tab asks
fn workspace() -> String {
    crate::conversations::effective()
}

/// Does a C/C++ workspace need a compile database clangd can't work without (an Unreal project)?
fn needs_compile_db(ws: &str) -> Option<String> {
    let root = Path::new(ws);
    if root.join("compile_commands.json").is_file() || root.join(".clangd").is_file() {
        return None;
    }
    let uproject = std::fs::read_dir(root).ok()?.flatten().find(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("uproject")))?;
    Some(uproject.path().to_string_lossy().into_owned())
}

fn has_cs_project(ws: &str) -> bool {
    walkdir::WalkDir::new(ws)
        .max_depth(4)
        .into_iter()
        .filter_entry(|e| !(e.file_type().is_dir() && [".git", "node_modules", "bin", "obj", "Library", "Temp", "target"].iter().any(|n| e.file_name() == *n)))
        .flatten()
        .any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("csproj") || x.eq_ignore_ascii_case("sln") || x.eq_ignore_ascii_case("slnx")))
}

/// The state of the server for a file, for the code tab's chip: {server, name, what, state, message, progress}.
/// state: none (no server for this language) | off | missing | installing | failed | needs_setup | no_project | starting | ready | stopped
pub fn state_for(path: &str) -> Value {
    let Some(d) = def_for(path) else { return json!({"state": "none"}) };
    let base = |state: &str, message: String| json!({"server": d.id, "name": d.name, "what": d.what, "state": state, "message": message});
    if !enabled(d) {
        return base("off", format!("{} is turned off for {}.", d.name, d.what));
    }
    if let Some(j) = INSTALL.lock().unwrap().get(d.id).filter(|j| j["state"] != "done") {
        let mut v = base(if j["state"] == "running" { "installing" } else { "failed" }, j["error"].as_str().unwrap_or("").to_string());
        v["progress"] = json!((j["done"].as_f64().unwrap_or(0.0) / j["total"].as_f64().unwrap_or(1.0) * 100.0).round());
        return v;
    }
    if exe_for(d).is_none() {
        return base("missing", format!("Errors and type colours for {} come from {} ({} MB download).", d.what, d.name, d.bytes() >> 20));
    }
    let ws = workspace();
    if d.id == "clangd" && !ws.is_empty() {
        if let Some(up) = needs_compile_db(&ws) {
            let mut v = base("needs_setup", "This is an Unreal project: clangd needs its compile_commands.json, which Unreal's build tool makes.".into());
            v["uproject"] = json!(up);
            if let Some(j) = DB_JOB.lock().unwrap().clone() {
                v["db_job"] = j;
            }
            return v;
        }
    }
    // OmniSharp only checks files that belong to a project: without one it would say nothing, which looks like
    // "no problems"
    if d.id == "omnisharp" && !ws.is_empty() && !has_cs_project(&ws) {
        return base("no_project", "No C# project here (.csproj or .sln), so there's nothing to check against".into());
    }
    match running(d.id) {
        Some(c) => base(if c.ready.load(Ordering::Relaxed) { "ready" } else { "starting" }, c.status.lock().unwrap().clone()),
        None => base("stopped", String::new()),
    }
}

/// The editor's text of a workspace file (the whole document): open it with its server, or send the change.
pub fn sync(rel: &str, text: &str) -> Value {
    let st = state_for(rel);
    if !matches!(st["state"].as_str(), Some("ready" | "starting" | "stopped")) {
        return st;
    }
    let ws = workspace();
    let Ok(p) = crate::tools::resolve(&ws, rel, false) else { return st };
    let d = def_for(rel).unwrap();
    let c = match conn_for(d, &ws) {
        Ok(c) => c,
        Err(e) => return json!({"server": d.id, "name": d.name, "what": d.what, "state": "failed", "message": e}),
    };
    let (k, uri, lang) = (key(&p), uri_of(&p), language_id(&p));
    if c.ready.load(Ordering::Relaxed) {
        c.open_now(&k, &uri, &lang, text);
    } else {
        c.queued.lock().unwrap().insert(k, (uri, lang, text.to_string()));
    }
    state_for(rel)
}

pub fn saved(rel: &str) {
    let ws = workspace();
    let (Some(d), Ok(p)) = (def_for(rel), crate::tools::resolve(&ws, rel, false)) else { return };
    if let Some(c) = running(d.id) {
        if c.docs.lock().unwrap().contains_key(&key(&p)) {
            c.notify("textDocument/didSave", json!({"textDocument": {"uri": uri_of(&p)}}));
        }
    }
}

pub fn close(rel: &str) {
    let ws = workspace();
    let (Some(d), Ok(p)) = (def_for(rel), crate::tools::resolve(&ws, rel, false)) else { return };
    if let Some(c) = running(d.id) {
        if c.docs.lock().unwrap().remove(&key(&p)).is_some() {
            c.notify("textDocument/didClose", json!({"textDocument": {"uri": uri_of(&p)}}));
        }
        c.diags.lock().unwrap().remove(&key(&p));
    }
}

/// The file's diagnostics: {seq, items: [{line, ch, end_line, end_ch, severity, message, source}]} (lines and
/// characters from 0, characters in UTF-16 units, as the editor counts them). seq changes when they do.
pub fn diagnostics(rel: &str) -> Value {
    let ws = workspace();
    let (Some(d), Ok(p)) = (def_for(rel), crate::tools::resolve(&ws, rel, false)) else { return json!({"seq": 0, "items": []}) };
    let Some(c) = running(d.id) else { return json!({"seq": 0, "items": []}) };
    let Some((seq, list)) = c.diags.lock().unwrap().get(&key(&p)).cloned() else { return json!({"seq": 0, "items": []}) };
    let sev = |n: u64| match n { 1 => "error", 2 => "warning", 3 => "info", _ => "hint" };
    let items: Vec<Value> = list
        .iter()
        .map(|x| {
            let r = &x["range"];
            json!({"line": r["start"]["line"], "ch": r["start"]["character"], "end_line": r["end"]["line"], "end_ch": r["end"]["character"],
                   "severity": sev(x["severity"].as_u64().unwrap_or(1)), "message": x["message"],
                   "source": x["source"].as_str().unwrap_or(d.name), "code": x["code"]})
        })
        .collect();
    json!({"seq": seq, "items": items})
}

/// What each name in the file is: {types: [kind names], data: [line, ch, length, kind, ...]} (absolute positions).
pub fn tokens(rel: &str) -> Result<Value, String> {
    let ws = workspace();
    let d = def_for(rel).ok_or("no language server for this file")?;
    let p = crate::tools::resolve(&ws, rel, false).map_err(|_| "not in the workspace")?;
    let c = running(d.id).filter(|c| c.ready.load(Ordering::Relaxed)).ok_or("the language server isn't ready")?;
    if !c.docs.lock().unwrap().contains_key(&key(&p)) {
        return Err("that file isn't open with its language server".into());
    }
    let r = c.request("textDocument/semanticTokens/full", json!({"textDocument": {"uri": uri_of(&p)}}), Duration::from_secs(30))?;
    let raw: Vec<u64> = r["data"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
    Ok(json!({"types": *c.legend.lock().unwrap(), "data": absolute(&raw)}))
}

/// Semantic tokens come as (line delta, start delta, length, type, modifiers); the editor wants absolute positions.
fn absolute(raw: &[u64]) -> Vec<u64> {
    let (mut line, mut ch) = (0u64, 0u64);
    let mut out = Vec::with_capacity(raw.len() / 5 * 4);
    for t in raw.chunks_exact(5) {
        if t[0] > 0 {
            line += t[0];
            ch = t[1];
        } else {
            ch += t[1];
        }
        out.extend([line, ch, t[2], t[3]]);
    }
    out
}

/// Restart a language's server (after changing its settings, or when it got stuck).
pub fn restart(id: &str) {
    let mut list = SERVERS.lock().unwrap();
    list.retain(|c| {
        if c.def.id == id {
            stop(c);
            false
        } else {
            true
        }
    });
}

/// Every server: for Settings and the chip's menu.
pub fn status() -> Value {
    json!(DEFS.iter().map(|d| json!({
        "id": d.id, "name": d.name, "what": d.what, "version": d.version, "enabled": enabled(d),
        "installed": exe_for(d).map(|p| p.to_string_lossy().into_owned()),
        "running": running(d.id).map(|c| c.status.lock().unwrap().clone()),
    })).collect::<Vec<_>>())
}

// ---------------------------------------------------------------- Unreal: making compile_commands.json
static DB_JOB: LazyLock<Mutex<Option<Value>>> = LazyLock::new(|| Mutex::new(None));

/// Where the Unreal engine a project uses is installed: EngineAssociation in the .uproject names a launcher version
/// ("5.4", found in the registry) or a source build (a GUID, listed under HKCU Builds).
fn engine_dir(uproject: &Path) -> Option<PathBuf> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(uproject).ok()?).ok()?;
    let assoc = v["EngineAssociation"].as_str().unwrap_or("").to_string();
    let reg = |key: &str, value: &str| -> Option<String> {
        let mut c = sys::command("reg");
        c.args(["query", key, "/v", value]);
        let o = sys::run_capture(c, Duration::from_secs(10)).ok()?;
        o.stdout.lines().find(|l| l.contains("REG_SZ")).and_then(|l| l.split("REG_SZ").nth(1)).map(|s| s.trim().to_string())
    };
    let found = if assoc.starts_with('{') {
        reg(r"HKCU\Software\Epic Games\Unreal Engine\Builds", &assoc)
    } else {
        reg(&format!(r"HKLM\SOFTWARE\EpicGames\Unreal Engine\{assoc}"), "InstalledDirectory")
    };
    found.map(PathBuf::from).filter(|p| p.join("Engine").is_dir()).or_else(|| {
        // a project inside an engine source tree
        uproject.ancestors().find(|a| a.join("Engine").join("Build").join("BatchFiles").is_dir()).map(Path::to_path_buf)
    })
}

/// Run Unreal's build tool to write the project's compile_commands.json (a minute or two; in the background).
pub fn unreal_compile_db() -> Result<(), String> {
    let ws = workspace();
    let up = needs_compile_db(&ws).ok_or("This doesn't look like an Unreal project that needs one.")?;
    let up = PathBuf::from(up);
    let engine = engine_dir(&up).ok_or("Couldn't find the Unreal Engine this project uses (its EngineAssociation in the .uproject).")?;
    let ubt = engine.join("Engine").join("Build").join("BatchFiles").join("RunUBT.bat");
    if !ubt.is_file() {
        return Err(format!("Unreal's build tool isn't where it should be: {}", ubt.display()));
    }
    let name = up.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    {
        let mut j = DB_JOB.lock().unwrap();
        if j.as_ref().is_some_and(|j| j["state"] == "running") {
            return Ok(());
        }
        *j = Some(json!({"state": "running"}));
    }
    std::thread::spawn(move || {
        let mut c = sys::command("cmd");
        c.args(["/c"]).arg(&ubt).args(["-mode=GenerateClangDatabase", &format!("-project={}", up.display()), &format!("{name}Editor"), "Win64", "Development",
            &format!("-OutputDir={}", ws)]);
        c.current_dir(&ws);
        let r = sys::run_capture(c, Duration::from_secs(900));
        let ok = Path::new(&ws).join("compile_commands.json").is_file();
        let job = match r {
            Ok(_) if ok => {
                restart("clangd");
                json!({"state": "done"})
            }
            Ok(o) => {
                let tail: String = format!("{}\n{}", o.stdout, o.stderr).lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
                sys::log(&format!("lsp: GenerateClangDatabase didn't write compile_commands.json:\n{tail}"));
                json!({"state": "failed", "error": format!("Unreal's build tool finished without writing compile_commands.json. Its last words:\n{tail}")})
            }
            Err(e) => json!({"state": "failed", "error": e.to_string()}),
        };
        *DB_JOB.lock().unwrap() = Some(job);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens_become_absolute() {
        // two tokens on line 2 (cols 4 and 10), one on line 5 col 1
        let raw = [2, 4, 3, 1, 0, 0, 6, 2, 0, 0, 3, 1, 5, 7, 0];
        assert_eq!(absolute(&raw), vec![2, 4, 3, 1, 2, 10, 2, 0, 5, 1, 5, 7]);
    }
    #[test]
    fn picks_servers_by_extension() {
        assert_eq!(def_for("Source/Game/Player.cpp").unwrap().id, "clangd");
        assert_eq!(def_for("src/main.rs").unwrap().id, "rust-analyzer");
        assert!(def_for("README.md").is_none());
        #[cfg(windows)]
        assert_eq!(key_of_uri(&uri_of(Path::new(r"C:\A b\x.cpp"))), Some(key(Path::new(r"c:\a B\X.cpp"))));
        #[cfg(not(windows))]
        assert_eq!(key_of_uri(&uri_of(Path::new("/A b/x.cpp"))), Some(key(Path::new("/A b/x.cpp"))));
    }
}
