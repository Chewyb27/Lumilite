//! Small things the rest of the app needs from the operating system: processes with timeouts, the graphics card,
//! memory, disk space, random ids, the time, and a message box for when there is no window to say something in.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// A command that never flashes a console window.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// The command ended, but something it started is still running and still holds its output open (a server
    /// started in the background, say). What it printed up to then is in stdout/stderr.
    pub left_running: bool,
    /// Ended because the cancel flag was raised (the user pressed Stop).
    pub cancelled: bool,
}

/// How long to keep reading output after the process itself has ended. Anything it started in the background
/// inherits the output pipes and may hold them open for hours; past this, what has arrived is what we return.
const PIPE_GRACE: Duration = Duration::from_secs(2);

/// Read a pipe on its own thread into a shared buffer. The receiver hears once the pipe is closed.
fn pipe_reader(mut r: impl Read + Send + 'static) -> (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = mpsc::channel();
    let b = buf.clone();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = r.read(&mut chunk) {
            if n == 0 {
                break;
            }
            b.lock().unwrap().extend_from_slice(&chunk[..n]);
        }
        let _ = tx.send(());
    });
    (buf, rx)
}

/// Run to completion (or until `timeout`), capturing stdout and stderr as text. stdin is closed.
/// Returns soon after the process ends even when a process it started keeps the output pipes open.
pub fn run_capture(cmd: Command, timeout: Duration) -> std::io::Result<Output> {
    run_capture_until(cmd, timeout, &AtomicBool::new(false))
}

/// run_capture that also ends the process (and everything it started) as soon as `cancel` is raised.
pub fn run_capture_until(cmd: Command, timeout: Duration, cancel: &AtomicBool) -> std::io::Result<Output> {
    run_capture_live(cmd, timeout, cancel, None)
}

/// New output since the last look, as text: whole characters only (a character cut in two waits for its rest).
fn take_new(buf: &Arc<Mutex<Vec<u8>>>, sent: &mut usize) -> String {
    let b = buf.lock().unwrap();
    let new = &b[*sent..];
    let whole = match std::str::from_utf8(new) {
        Ok(_) => new.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(), // cut short: the rest comes next time
        Err(_) => new.len(),                                  // not UTF-8 at all: pass it on as it is
    };
    *sent += whole;
    String::from_utf8_lossy(&new[..whole]).into_owned()
}

/// run_capture_until that also passes on the output as it comes (a few times a second), for watching it run.
pub fn run_capture_live(mut cmd: Command, timeout: Duration, cancel: &AtomicBool, on_output: Option<&dyn Fn(&str)>) -> std::io::Result<Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let (b1, r1) = pipe_reader(child.stdout.take().unwrap());
    let (b2, r2) = pipe_reader(child.stderr.take().unwrap());
    let start = Instant::now();
    let (mut timed_out, mut cancelled) = (false, false);
    let (mut sent1, mut sent2, mut told) = (0usize, 0usize, Instant::now());
    let pass_on = |sent1: &mut usize, sent2: &mut usize| {
        if let Some(f) = on_output {
            let t = take_new(&b1, sent1) + &take_new(&b2, sent2);
            if !t.is_empty() {
                f(&t);
            }
        }
    };
    let code = loop {
        if let Some(st) = child.try_wait()? {
            break st.code();
        }
        if on_output.is_some() && told.elapsed() >= Duration::from_millis(250) {
            told = Instant::now();
            pass_on(&mut sent1, &mut sent2);
        }
        if start.elapsed() > timeout {
            timed_out = true;
            kill_tree(&mut child);
            let _ = child.wait();
            break None;
        }
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            kill_tree(&mut child);
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let until = Instant::now() + PIPE_GRACE;
    let closed = [r1, r2].iter().all(|r| r.recv_timeout(until.saturating_duration_since(Instant::now())).is_ok());
    pass_on(&mut sent1, &mut sent2);
    let text = |b: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&b.lock().unwrap()).into_owned();
    Ok(Output { code, stdout: text(&b1), stderr: text(&b2), timed_out, left_running: !closed, cancelled })
}

/// Start a command that is meant to keep running (a dev server, a watcher), with its output going to `log`.
/// It isn't waited for and isn't stopped when the returned Child is dropped.
pub fn spawn_logged(mut cmd: Command, log: &Path) -> std::io::Result<Child> {
    if let Some(p) = log.parent() {
        std::fs::create_dir_all(p)?;
    }
    let f = std::fs::File::create(log)?;
    cmd.stdin(Stdio::null()).stdout(Stdio::from(f.try_clone()?)).stderr(Stdio::from(f));
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    cmd.spawn()
}

/// End a process and everything it started.
pub fn kill_tree(child: &mut Child) {
    if let Ok(Some(_)) = child.try_wait() {
        return;
    }
    #[cfg(windows)]
    {
        let ok = command("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return;
        }
    }
    let _ = child.kill();
}

pub fn which(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or(".EXE;.CMD;.BAT".into()).split(';').map(|s| s.to_lowercase()).collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        let base = dir.join(name);
        if base.is_file() && !cfg!(windows) {
            return Some(base);
        }
        for e in &exts {
            let p = dir.join(format!("{name}{e}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

// ---------------------------------------------------------------- ids, time

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    rand::fill(&mut v[..]);
    v
}

pub fn hex_id(chars: usize) -> String {
    random_bytes(chars.div_ceil(2)).iter().map(|b| format!("{b:02x}")).collect::<String>()[..chars].to_string()
}

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

// ---------------------------------------------------------------- hardware

#[derive(Clone, Debug, serde::Serialize)]
pub struct Gpu {
    pub name: String,
    pub total_mb: u64,
    pub free_mb: u64,
    /// In use by every program, as the driver counts it (0 when not reported).
    pub used_mb: u64,
    /// The driver's version, e.g. "610.88" (empty when not reported).
    pub driver: String,
}

pub fn parse_gpus(text: &str) -> Vec<Gpu> {
    text.lines()
        .filter_map(|line| {
            let p: Vec<&str> = line.split(',').map(str::trim).collect();
            if p.len() < 3 {
                return None;
            }
            Some(Gpu {
                name: p[0].to_string(),
                total_mb: p[1].parse::<f64>().ok()? as u64,
                free_mb: p[2].parse::<f64>().ok()? as u64,
                used_mb: p.get(3).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0) as u64,
                driver: p.get(4).map(|x| x.to_string()).unwrap_or_default(),
            })
        })
        .collect()
}

fn nvidia_smi() -> Option<std::path::PathBuf> {
    which("nvidia-smi").or_else(|| {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let p = Path::new(&root).join("System32").join("nvidia-smi.exe");
        p.is_file().then_some(p)
    })
}

/// NVIDIA cards (all nvidia-smi can see); empty when there is none or no driver.
pub fn gpus() -> Vec<Gpu> {
    let Some(exe) = nvidia_smi() else { return vec![] };
    let mut c = command(exe);
    c.args(["--query-gpu=name,memory.total,memory.free,memory.used,driver_version", "--format=csv,noheader,nounits"]);
    match run_capture(c, Duration::from_secs(15)) {
        Ok(o) if o.code == Some(0) => parse_gpus(&o.stdout),
        _ => vec![],
    }
}

/// The first NVIDIA card's compute capability ("8.6" for an RTX 30), or "" when there's none.
#[cfg(feature = "lumi")]
pub fn compute_capability() -> String {
    let Some(exe) = nvidia_smi() else { return String::new() };
    let mut c = command(exe);
    c.args(["--query-gpu=compute_cap", "--format=csv,noheader"]);
    match run_capture(c, Duration::from_secs(15)) {
        Ok(o) if o.code == Some(0) => o.stdout.lines().next().unwrap_or("").trim().to_string(),
        _ => String::new(),
    }
}

/// Graphics memory free on the first NVIDIA card right now, in MiB, whatever program holds the rest (None: no card or
/// driver). Asked of the driver's own library: it takes microseconds, where starting nvidia-smi takes 50 ms.
#[cfg(windows)]
pub fn card_free_mb() -> Option<u64> {
    use std::ffi::c_void;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExA};
    #[repr(C)]
    struct Memory {
        total: u64,
        free: u64,
        used: u64,
    }
    type Init = unsafe extern "C" fn() -> i32;
    type ByIndex = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
    type MemoryInfo = unsafe extern "C" fn(*mut c_void, *mut Memory) -> i32;
    // the card's handle (an address in the library) and the call that reads it, found once
    static NVML: std::sync::OnceLock<Option<(usize, MemoryInfo)>> = std::sync::OnceLock::new();
    let (card, read) = (*NVML.get_or_init(|| unsafe {
        let lib = LoadLibraryExA(c"nvml.dll".as_ptr().cast(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() {
            return None;
        }
        let init: Init = std::mem::transmute(GetProcAddress(lib, c"nvmlInit_v2".as_ptr().cast())?);
        let by_index: ByIndex = std::mem::transmute(GetProcAddress(lib, c"nvmlDeviceGetHandleByIndex_v2".as_ptr().cast())?);
        let read: MemoryInfo = std::mem::transmute(GetProcAddress(lib, c"nvmlDeviceGetMemoryInfo".as_ptr().cast())?);
        let mut card: *mut c_void = std::ptr::null_mut();
        (init() == 0 && by_index(0, &mut card) == 0).then_some((card as usize, read))
    }))?;
    let mut m = Memory { total: 0, free: 0, used: 0 };
    (unsafe { read(card as *mut c_void, &mut m) } == 0 && m.total > 0 && m.used <= m.total).then_some(m.free >> 20)
}
#[cfg(not(windows))]
pub fn card_free_mb() -> Option<u64> {
    gpus().first().map(|g| g.free_mb)
}

pub fn ram_gb() -> f64 {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
        ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut ms) != 0 {
            return ms.ullTotalPhys as f64 / (1u64 << 30) as f64;
        }
    }
    0.0
}

/// Memory free for new programs right now, in GiB (0 when unknown).
pub fn ram_free_gb() -> f64 {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
        ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut ms) != 0 {
            return ms.ullAvailPhys as f64 / (1u64 << 30) as f64;
        }
    }
    0.0
}

/// Processor threads (logical cores).
pub fn cpu_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

/// (memory speed in MT/s, number of sticks), read once from Windows; (0, 0) when unknown. Only used to compare how
/// fast models that spill into memory will be, so a rough figure is enough.
pub fn ram_speed() -> (u32, u32) {
    static CACHE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        let mut c = command("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command",
                "Get-CimInstance Win32_PhysicalMemory | ForEach-Object { \"$($_.ConfiguredClockSpeed) $($_.Speed)\" }"]);
        match run_capture(c, Duration::from_secs(20)) {
            Ok(o) if o.code == Some(0) => parse_ram_speed(&o.stdout),
            _ => (0, 0),
        }
    })
}

pub fn parse_ram_speed(text: &str) -> (u32, u32) {
    let mut sticks = 0;
    let mut speed = 0;
    for line in text.lines() {
        let nums: Vec<u32> = line.split_whitespace().filter_map(|w| w.parse().ok()).filter(|n| *n > 0).collect();
        if let Some(n) = nums.first() {
            sticks += 1;
            speed = if speed == 0 { *n } else { speed.min(*n) };
        }
    }
    (speed, sticks)
}

/// Make `child` end when this app ends, however it ends (a crash included): it joins a job object that Windows
/// closes, killing everything in it, when the app's last handle goes. For servers with no parent watch of their own.
pub fn end_with_app(child: &Child) {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::*;
        static JOB: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let job = *JOB.get_or_init(|| {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return 0;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(h, JobObjectExtendedLimitInformation, &info as *const _ as *const _,
                                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
            h as usize
        });
        if job != 0 {
            AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
        }
    }
}

pub fn disk_free(p: &Path) -> u64 {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free: u64 = 0;
        if GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
            return free;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) {
            let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0 {
                return (s.f_bavail as u64).saturating_mul(s.f_frsize as u64);
            }
        }
    }
    let _ = p;
    0
}

// ---------------------------------------------------------------- talking to the user without a window

pub fn message_box(text: &str) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        let t: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let c: Vec<u16> = "Lumilite".encode_utf16().chain(Some(0)).collect();
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_ICONERROR);
    }
    #[cfg(not(windows))]
    eprintln!("{text}");
}

/// Open an http(s) link in the user's own browser (never in the app's window, which holds the API token).
pub fn open_url(url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    #[cfg(windows)]
    let _ = command("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(not(windows))]
    let _ = Command::new("xdg-open").arg(url).spawn();
}

/// Show a folder in Explorer.
pub fn reveal(path: &Path) {
    #[cfg(windows)]
    let _ = Command::new("explorer").arg(path).spawn();
    #[cfg(not(windows))]
    let _ = Command::new("xdg-open").arg(path).spawn();
}

pub fn log(line: &str) {
    use std::io::Write;
    let p = crate::paths::data_dir().join("lumilite.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A command that leaves a process running with its output pipes must still come back, with what it printed.
    #[test]
    fn background_child_does_not_hang_capture() {
        let mut c = command("cmd");
        c.args(["/c", "start /b ping -n 20 127.0.0.1 & echo finished"]);
        let t = Instant::now();
        let o = run_capture(c, Duration::from_secs(60)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(10), "took {:?}", t.elapsed());
        assert!(!o.timed_out);
        assert!(o.stdout.contains("finished"), "{}", o.stdout);
        assert!(o.left_running);
    }

    #[test]
    fn cancel_ends_a_running_command() {
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        let f2 = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            f2.store(true, Ordering::Relaxed);
        });
        let mut c = command("cmd");
        c.args(["/c", "echo started & ping -n 30 127.0.0.1 >nul"]);
        let t = Instant::now();
        let o = run_capture_until(c, Duration::from_secs(60), &flag).unwrap();
        assert!(t.elapsed() < Duration::from_secs(6), "took {:?}", t.elapsed());
        assert!(o.cancelled && !o.timed_out);
        assert!(o.stdout.contains("started"));
    }

    #[test]
    fn plain_command_closes_cleanly() {
        let mut c = command("cmd");
        c.args(["/c", "echo hello"]);
        let o = run_capture(c, Duration::from_secs(30)).unwrap();
        assert_eq!(o.code, Some(0));
        assert!(o.stdout.contains("hello"));
        assert!(!o.left_running);
    }

    #[test]
    fn logged_spawn_returns_at_once() {
        let log = std::env::temp_dir().join(format!("lumilite-spawn-test-{}.log", hex_id(4)));
        let mut c = command("cmd");
        c.args(["/c", "echo up & ping -n 4 127.0.0.1 >nul"]);
        let t = Instant::now();
        let mut child = spawn_logged(c, &log).unwrap();
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(child.try_wait().unwrap().is_none());
        let _ = child.wait();
        assert!(std::fs::read_to_string(&log).unwrap().contains("up"));
        let _ = std::fs::remove_file(log);
    }
}

// ---------------------------------------------------------------- processes and ports

/// The process listening on this TCP port on this computer, if any (IPv4 or IPv6).
pub fn listening_pid(port: u16) -> Option<u32> {
    #[cfg(windows)]
    {
        let o = command("netstat").args(["-ano", "-p", "TCP"]).output().ok()?;
        let o6 = command("netstat").args(["-ano", "-p", "TCPv6"]).output().ok();
        let text = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), o6.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default());
        listening_in_netstat(&text, port)
    }
    #[cfg(not(windows))]
    {
        // ss prints users:(("node",pid=1234,fd=20)) for sockets of processes this user can see
        let o = command("ss").args(["-ltnpH", &format!("sport = :{port}")]).output().ok()?;
        let t = String::from_utf8_lossy(&o.stdout);
        let i = t.find("pid=")?;
        t[i + 4..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
    }
}

/// The LISTENING line for `port` in `netstat -ano` output (Windows; the state word may be translated, so it goes by
/// the foreign address being a wildcard).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn listening_in_netstat(text: &str, port: u16) -> Option<u32> {
    let want = format!(":{port}");
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 5 || !f[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        let (local, foreign) = (f[1], f[2]);
        if local.ends_with(&want) && (foreign.ends_with(":0") || foreign == "*:*") {
            if let Ok(pid) = f[f.len() - 1].parse::<u32>() {
                return Some(pid);
            }
        }
    }
    None
}

/// Every running process's parent: pid -> parent pid.
pub fn parent_map() -> std::collections::HashMap<u32, u32> {
    let mut m = std::collections::HashMap::new();
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return m;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                m.insert(e.th32ProcessID, e.th32ParentProcessID);
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    #[cfg(not(windows))]
    for d in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = d.file_name().to_string_lossy().parse::<u32>() else { continue };
        // /proc/<pid>/stat: "pid (name) state ppid ...": the name may hold spaces, so read after the last ')'
        if let Ok(st) = std::fs::read_to_string(d.path().join("stat")) {
            if let Some(ppid) = st.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)).and_then(|p| p.parse().ok()) {
                m.insert(pid, ppid);
            }
        }
    }
    m
}

#[cfg(test)]
mod port_tests {
    #[test]
    fn netstat_lines() {
        let t = "\n  Proto  Local Address          Foreign Address        State           PID\n  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       1196\n  TCP    127.0.0.1:5173         0.0.0.0:0              ABHÖREN         4242\n  TCP    127.0.0.1:51730        127.0.0.1:5173         ESTABLISHED     99\n  TCP    [::1]:8080             [::]:0                 LISTENING       777\n";
        assert_eq!(super::listening_in_netstat(t, 5173), Some(4242));
        assert_eq!(super::listening_in_netstat(t, 8080), Some(777));
        assert_eq!(super::listening_in_netstat(t, 51730), None);
        assert_eq!(super::listening_in_netstat(t, 9), None);
    }

    #[test]
    fn this_process_has_a_parent() {
        let m = super::parent_map();
        assert!(m.contains_key(&std::process::id()));
    }
}
