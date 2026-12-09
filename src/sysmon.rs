//! The System tab: what is using the processor, memory, graphics card, video memory and disk, program by program.
//! A sampler thread takes one reading a second while the tab is open (it stops 30 s after the last look) and keeps
//! the last five minutes. Programs are grouped by name (all of Chrome's processes are one "chrome").
//!
//! Where the numbers come from (all Windows): the process list and each program's processor time, private memory
//! (what Task Manager calls Memory) and read/write bytes from the process APIs; the graphics card and video memory per
//! program from the same performance counters Task Manager uses; disk busy time from the PhysicalDisk counters.

use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Readings kept: five minutes at one a second.
const KEEP: usize = 300;
/// Programs named in each reading; the rest are summed as "Other programs".
const TOP: usize = 12;
/// The sampler stops when no one has asked for this long.
const IDLE: Duration = Duration::from_secs(30);

/// What isn't any program we can see: the kernel, drivers, protected processes, file cache and so on.
pub const UNSEEN: &str = "Windows & unlisted";
pub const OTHER: &str = "Other programs";
/// Memory that isn't any one program's, split the way Windows counts it.
pub const PAGED_POOL: &str = "Kernel paged pool";
pub const NONPAGED_POOL: &str = "Kernel nonpaged pool";
pub const FILE_CACHE: &str = "File cache";
pub const SHARED: &str = "Shared & driver memory";

struct Shared {
    samples: VecDeque<Value>,
    seq: u64,
    asked: Instant,
    running: bool,
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared { samples: VecDeque::new(), seq: 0, asked: Instant::now(), running: false }))
}

/// Readings newer than `since` (a sequence number from an earlier answer), starting the sampler if it isn't running.
pub fn samples(since: u64) -> Value {
    let mut s = shared().lock().unwrap();
    s.asked = Instant::now();
    if !s.running && cfg!(windows) {
        s.running = true;
        s.samples.clear(); // readings from before a pause would be joined to new ones as if nothing happened between
        std::thread::spawn(run);
    }
    let list: Vec<&Value> = s.samples.iter().filter(|v| v["seq"].as_u64().unwrap_or(0) > since).collect();
    json!({"seq": s.seq, "samples": list, "drives": drives(), "keep": KEEP, "supported": cfg!(windows)})
}

/// A text summary for the model (the system_stats tool): each measure now, its average and peak over the last
/// `seconds`, and the programs using the most of it on average; then free space per drive.
pub fn report(seconds: u64) -> String {
    if !cfg!(windows) {
        return "System stats are only available on Windows.".into();
    }
    let seconds = seconds.clamp(5, KEEP as u64);
    // the sampler may only just have started: give it a few readings
    let mut v = samples(0);
    for _ in 0..30 {
        if v["samples"].as_array().is_some_and(|a| a.len() >= 3) {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
        v = samples(0);
    }
    let all = v["samples"].as_array().cloned().unwrap_or_default();
    let Some(last) = all.last() else { return "No readings yet; try again in a few seconds.".into() };
    let t_end = last["t"].as_f64().unwrap_or(0.0);
    let win: Vec<&Value> = all.iter().filter(|s| t_end - s["t"].as_f64().unwrap_or(0.0) <= seconds as f64).collect();
    let span = (t_end - win[0]["t"].as_f64().unwrap_or(t_end)).round() as u64;
    let mb = |x: f64| if x >= 1024.0 { format!("{:.1} GB", x / 1024.0) } else { format!("{x:.0} MB") };
    let pct = |x: f64| format!("{x:.1}%");
    let rate = |x: f64| format!("{x:.1} MB/s");
    let mut out = format!("This PC over the last {span} s ({} readings, one a second). Programs are grouped by name.\n", win.len());
    let measures: [(&str, &str, &str, &dyn Fn(f64) -> String); 5] = [
        ("cpu", "Processor", "total", &pct),
        ("ram", "Memory", "used", &mb),
        ("gpu", "Graphics card", "total", &pct),
        ("vram", "Video memory", "used", &mb),
        ("disk", "Disk read/write (includes some network and device traffic)", "rate", &rate),
    ];
    for (key, title, total_key, fmt) in measures {
        if last[key].is_null() {
            out.push_str(&format!("\n{title}: not available on this PC.\n"));
            continue;
        }
        let totals: Vec<f64> = win.iter().filter_map(|s| s[key][total_key].as_f64()).collect();
        let avg = totals.iter().sum::<f64>() / totals.len().max(1) as f64;
        let peak = totals.iter().cloned().fold(0.0, f64::max);
        let of = match last[key]["total"].as_f64() {
            Some(t) if key == "ram" || key == "vram" => format!(" of {}", fmt(t)),
            _ => String::new(),
        };
        out.push_str(&format!("\n{title}: now {}{of}, average {}, peak {}", fmt(last[key][total_key].as_f64().unwrap_or(0.0)), fmt(avg), fmt(peak)));
        if key == "disk" {
            if let Some(b) = last["disk"]["busy"].as_f64() {
                out.push_str(&format!(", disk busy now {b:.0}%"));
            }
        }
        out.push('\n');
        let mut sum: std::collections::HashMap<String, (f64, f64)> = Default::default();
        for s in &win {
            for e in s[key]["by"].as_array().into_iter().flatten() {
                let (n, x) = (e[0].as_str().unwrap_or("").to_string(), e[1].as_f64().unwrap_or(0.0));
                sum.entry(n).or_default().0 += x;
            }
        }
        for e in last[key]["by"].as_array().into_iter().flatten() {
            sum.entry(e[0].as_str().unwrap_or("").to_string()).or_default().1 = e[1].as_f64().unwrap_or(0.0);
        }
        let mut list: Vec<(String, f64, f64)> = sum.into_iter().map(|(n, (s, now))| (n, s / win.len() as f64, now)).collect();
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (n, avg, now) in list.into_iter().filter(|x| x.1 > 0.0).take(8) {
            out.push_str(&format!("  {n}: average {}, now {}\n", fmt(avg), fmt(now)));
        }
    }
    let drives = v["drives"].as_array().cloned().unwrap_or_default();
    if !drives.is_empty() {
        out.push_str("\nStorage space:\n");
        for d in drives {
            let (t, u) = (d["total_gb"].as_f64().unwrap_or(0.0), d["used_gb"].as_f64().unwrap_or(0.0));
            out.push_str(&format!("  {} {u:.0} of {t:.0} GB used ({:.0} GB free)\n", d["drive"].as_str().unwrap_or(""), t - u));
        }
    }
    out.push_str(&format!("\n\"{UNSEEN}\" is time or memory no program accounts for (Windows itself, drivers, interrupts). \
Memory parts named Kernel paged pool, Kernel nonpaged pool, File cache and Shared & driver memory belong to Windows, not to one program.\n"));
    out
}

fn run() {
    #[cfg(windows)]
    {
        let mut sampler = win::Sampler::new();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let reading = sampler.sample();
            let mut s = shared().lock().unwrap();
            if let Some(mut v) = reading {
                s.seq += 1;
                v["seq"] = json!(s.seq);
                s.samples.push_back(v);
                while s.samples.len() > KEEP {
                    s.samples.pop_front();
                }
            }
            if s.asked.elapsed() > IDLE {
                s.running = false;
                return;
            }
        }
    }
}

/// The largest `TOP` as [name, value] pairs, the rest summed as "Other programs", then each of `extra` (memory or
/// time no program accounts for). Values are rounded to one decimal; zeros are left out.
pub fn top(mut by: Vec<(String, f64)>, extra: &[(&str, f64)]) -> Value {
    by.sort_by(|a, b| b.1.total_cmp(&a.1));
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    let mut out: Vec<Value> = by.iter().take(TOP).filter(|(_, v)| r1(*v) > 0.0).map(|(n, v)| json!([n, r1(*v)])).collect();
    let other: f64 = by.iter().skip(TOP).map(|(_, v)| v).sum();
    if r1(other) > 0.0 {
        out.push(json!([OTHER, r1(other)]));
    }
    for (n, v) in extra {
        if r1(*v) > 0.0 {
            out.push(json!([n, r1(*v)]));
        }
    }
    Value::Array(out)
}

/// Program name from an executable file name: "chrome.exe" -> "chrome".
pub fn program_name(exe: &str) -> String {
    let n = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    match n.len() > 4 && n[n.len() - 4..].eq_ignore_ascii_case(".exe") {
        true => n[..n.len() - 4].to_string(),
        false => n.to_string(),
    }
}

/// From a GPU counter instance ("pid_1234_luid_0x0_0x1A2B_phys_0_eng_3_engtype_3D"): the process id, the card
/// (luid) and the engine type ("3D", "VideoDecode", ...; empty for memory counters, which have none).
pub fn parse_gpu_instance(name: &str) -> Option<(u32, String, String)> {
    let rest = name.strip_prefix("pid_")?;
    let (pid, rest) = rest.split_once('_')?;
    let pid = pid.parse().ok()?;
    let luid = rest.strip_prefix("luid_").and_then(|r| r.split("_phys").next()).unwrap_or("").to_string();
    let eng = name.split("engtype_").nth(1).unwrap_or("").to_string();
    Some((pid, luid, eng))
}

/// Fixed drives: letter, total and used, in GB.
fn drives() -> Vec<Value> {
    let mut out = vec![];
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
        const DRIVE_FIXED: u32 = 3;
        let mask = GetLogicalDrives();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let root: Vec<u16> = format!("{}:\\", (b'A' + i as u8) as char).encode_utf16().chain(Some(0)).collect();
            if GetDriveTypeW(root.as_ptr()) != DRIVE_FIXED {
                continue;
            }
            let (mut free, mut total) = (0u64, 0u64);
            if GetDiskFreeSpaceExW(root.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) != 0 && total >= 1_000_000_000 {
                let gb = |b: u64| ((b as f64 / 1e9) * 10.0).round() / 10.0;
                out.push(json!({"drive": format!("{}:", (b'A' + i as u8) as char), "total_gb": gb(total), "used_gb": gb(total - free)}));
            }
        }
    }
    out
}

#[cfg(windows)]
mod win {
    use super::{program_name, top};
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Performance::*;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    const PDH_FMT_NOCAP100: u32 = 0x8000;
    const MB: f64 = 1024.0 * 1024.0;

    fn ft(f: &FILETIME) -> u64 {
        ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
    }

    struct Proc {
        name: String,
        created: u64,
        cpu: u64, // 100 ns units, kernel + user
        io: u64,  // bytes read + written
        mem: u64, // private working set, bytes
    }

    /// SYSTEM_PROCESS_INFORMATION as Windows lays it out (64-bit), up to the I/O counters. The documented header
    /// hides most of these fields as "Reserved"; this is the layout Task Manager and Process Explorer read, unchanged
    /// since Windows Vista.
    #[repr(C)]
    pub(super) struct SysProc {
        next: u32,
        _threads: u32,
        private_ws: i64,
        _hard_faults: u32,
        _threads_peak: u32,
        _cycles: u64,
        create_time: i64,
        user_time: i64,
        kernel_time: i64,
        name_len: u16, // bytes
        _name_max: u16,
        name: *const u16,
        _base_priority: i32,
        pid: usize,
        _parent: usize,
        _handles: u32,
        _session: u32,
        _key: usize,
        _peak_virtual: usize,
        _virtual: usize,
        _page_faults: u32,
        _peak_ws: usize,
        _ws: usize,
        _quota: [usize; 4],
        _pagefile: usize,
        _peak_pagefile: usize,
        _private_pages: usize,
        _read_ops: i64,
        _write_ops: i64,
        _other_ops: i64,
        read_bytes: i64,
        write_bytes: i64,
        _other_bytes: i64,
    }

    #[cfg(test)]
    pub(super) type SysProcForTest = SysProc;

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(class: u32, info: *mut core::ffi::c_void, len: u32, ret: *mut u32) -> i32;
    }

    /// One reading of every process, protected ones (Defender, Memory Compression, System) included, in one call.
    fn processes() -> HashMap<u32, Proc> {
        const SYSTEM_PROCESS_INFORMATION: u32 = 5;
        let mut out = HashMap::new();
        let mut buf: Vec<u64> = vec![0; 256 * 1024];
        unsafe {
            loop {
                let mut need = 0u32;
                let len = (buf.len() * 8) as u32;
                let st = NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buf.as_mut_ptr().cast(), len, &mut need);
                if st == 0 {
                    break;
                }
                // STATUS_INFO_LENGTH_MISMATCH: processes appeared since; grow and ask again
                if st as u32 == 0xC000_0004 && buf.len() < 64 * 1024 * 1024 / 8 {
                    buf = vec![0; (need as usize / 8 + 1).max(buf.len() * 2)];
                    continue;
                }
                return out;
            }
            let base = buf.as_ptr() as *const u8;
            let mut off = 0usize;
            loop {
                let p = &*(base.add(off) as *const SysProc);
                let pid = p.pid as u32;
                if pid != 0 {
                    let name = if p.name.is_null() {
                        if pid == 4 { "System".into() } else { format!("process {pid}") }
                    } else {
                        program_name(&String::from_utf16_lossy(std::slice::from_raw_parts(p.name, p.name_len as usize / 2)))
                    };
                    out.insert(pid, Proc {
                        name,
                        created: p.create_time as u64,
                        cpu: (p.user_time + p.kernel_time) as u64,
                        io: (p.read_bytes + p.write_bytes) as u64,
                        mem: p.private_ws as u64,
                    });
                }
                if p.next == 0 {
                    break;
                }
                off += p.next as usize;
            }
        }
        out
    }

    /// A performance-counter query that stays open, so rates (GPU busy, disk busy) have a previous reading.
    struct Pdh {
        query: PDH_HQUERY,
        counters: HashMap<&'static str, PDH_HCOUNTER>,
    }

    impl Pdh {
        fn new(paths: &[&'static str]) -> Option<Pdh> {
            unsafe {
                let mut query: PDH_HQUERY = std::ptr::null_mut();
                if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                    return None;
                }
                let mut counters = HashMap::new();
                for p in paths {
                    let w: Vec<u16> = p.encode_utf16().chain(Some(0)).collect();
                    let mut c: PDH_HCOUNTER = std::ptr::null_mut();
                    if PdhAddEnglishCounterW(query, w.as_ptr(), 0, &mut c) == 0 {
                        counters.insert(*p, c);
                    }
                }
                PdhCollectQueryData(query);
                Some(Pdh { query, counters })
            }
        }

        fn collect(&self) {
            unsafe {
                PdhCollectQueryData(self.query);
            }
        }

        fn has(&self, path: &str) -> bool {
            self.counters.contains_key(path)
        }

        /// Every instance of a counter as (instance name, value); empty when the counter isn't there or has no data yet.
        fn values(&self, path: &str) -> Vec<(String, f64)> {
            let Some(&c) = self.counters.get(path) else { return vec![] };
            unsafe {
                let (mut size, mut count) = (0u32, 0u32);
                let fmt = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
                let r = PdhGetFormattedCounterArrayW(c, fmt, &mut size, &mut count, std::ptr::null_mut());
                if r != PDH_MORE_DATA || size == 0 {
                    return vec![];
                }
                let mut buf = vec![0u64; (size as usize).div_ceil(8) + 1];
                let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                if PdhGetFormattedCounterArrayW(c, fmt, &mut size, &mut count, items) != 0 {
                    return vec![];
                }
                let mut out = Vec::with_capacity(count as usize);
                for i in 0..count as usize {
                    let it = &*items.add(i);
                    if it.FmtValue.CStatus > 1 {
                        continue; // not valid data (yet)
                    }
                    let mut n = 0;
                    while *it.szName.add(n) != 0 {
                        n += 1;
                    }
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, n));
                    out.push((name, it.FmtValue.Anonymous.doubleValue));
                }
                out
            }
        }
    }

    impl Drop for Pdh {
        fn drop(&mut self) {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }

    const GPU_ENGINE: &str = r"\GPU Engine(*)\Utilization Percentage";
    const GPU_PROC_MEM: &str = r"\GPU Process Memory(*)\Dedicated Usage";
    const GPU_ADAPTER_MEM: &str = r"\GPU Adapter Memory(*)\Dedicated Usage";
    const DISK_IDLE: &str = r"\PhysicalDisk(_Total)\% Idle Time";
    const DISK_BYTES: &str = r"\PhysicalDisk(_Total)\Disk Bytes/sec";
    const POOL_PAGED: &str = r"\Memory\Pool Paged Resident Bytes";
    const POOL_NONPAGED: &str = r"\Memory\Pool Nonpaged Bytes";
    const CACHE: &str = r"\Memory\System Cache Resident Bytes";

    pub struct Sampler {
        prev: HashMap<u32, Proc>,
        prev_sys: (u64, u64), // (busy, all) processor time, 100 ns units
        at: Instant,
        pdh: Option<Pdh>,
        vram_total_mb: f64,
        threads: f64,
    }

    fn sys_times() -> (u64, u64) {
        unsafe {
            let (mut i, mut k, mut u): (FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
            if GetSystemTimes(&mut i, &mut k, &mut u) == 0 {
                return (0, 0);
            }
            let (i, k, u) = (ft(&i), ft(&k), ft(&u));
            (k + u - i, k + u) // kernel time includes idle time
        }
    }

    impl Sampler {
        pub fn new() -> Sampler {
            let pdh = Pdh::new(&[GPU_ENGINE, GPU_PROC_MEM, GPU_ADAPTER_MEM, DISK_IDLE, DISK_BYTES, POOL_PAGED, POOL_NONPAGED, CACHE]);
            let vram_total_mb = crate::sys::gpus().iter().map(|g| g.total_mb as f64).sum();
            Sampler {
                prev: processes(),
                prev_sys: sys_times(),
                at: Instant::now(),
                pdh,
                vram_total_mb,
                threads: crate::sys::cpu_threads() as f64,
            }
        }

        pub fn sample(&mut self) -> Option<Value> {
            let now = processes();
            let sys = sys_times();
            let secs = self.at.elapsed().as_secs_f64().max(0.05);
            self.at = Instant::now();
            if let Some(p) = &self.pdh {
                p.collect();
            }

            // processor, memory and disk by program
            let (mut cpu, mut mem, mut io): (HashMap<&str, f64>, HashMap<&str, f64>, HashMap<&str, f64>) = Default::default();
            for (pid, p) in &now {
                *mem.entry(&p.name).or_default() += p.mem as f64 / MB;
                if let Some(o) = self.prev.get(pid).filter(|o| o.created == p.created) {
                    let c = p.cpu.saturating_sub(o.cpu) as f64 / (secs * 1e7 * self.threads) * 100.0;
                    *cpu.entry(&p.name).or_default() += c;
                    *io.entry(&p.name).or_default() += p.io.saturating_sub(o.io) as f64 / MB / secs;
                }
            }
            let (busy, all) = (sys.0.saturating_sub(self.prev_sys.0), sys.1.saturating_sub(self.prev_sys.1));
            let cpu_total = if all > 0 { (busy as f64 / all as f64 * 100.0).clamp(0.0, 100.0) } else { 0.0 };
            let cpu_seen: f64 = cpu.values().sum();
            let list = |m: HashMap<&str, f64>| m.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<Vec<_>>();

            let (ram_total, ram_used) = unsafe {
                let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
                ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
                GlobalMemoryStatusEx(&mut ms);
                (ms.ullTotalPhys as f64 / MB, (ms.ullTotalPhys - ms.ullAvailPhys) as f64 / MB)
            };
            let mem_seen: f64 = mem.values().sum();
            // what no program holds: the kernel's pools, the file cache, and the rest (memory programs share, page
            // tables, memory drivers lock for the graphics card and devices)
            let one = |path: &str| self.pdh.as_ref().and_then(|p| p.values(path).first().map(|v| v.1 / MB)).unwrap_or(0.0);
            let (paged, nonpaged, cache) = (one(POOL_PAGED), one(POOL_NONPAGED), one(CACHE));
            let shared = (ram_used - mem_seen - paged - nonpaged - cache).max(0.0);

            let pdh = self.pdh.as_ref();
            let disk_busy = pdh.filter(|p| p.has(DISK_IDLE)).and_then(|p| p.values(DISK_IDLE).first().map(|v| (100.0 - v.1).clamp(0.0, 100.0)));
            let disk_rate = pdh.and_then(|p| p.values(DISK_BYTES).first().map(|v| v.1 / MB));

            let name_of = |pid: u32| now.get(&pid).map(|p| p.name.clone()).unwrap_or_else(|| format!("process {pid}"));

            // graphics card: per program, its busiest engine; in all, the busiest engine type on any card (as Task
            // Manager counts it). When programs use different engines at once their sum is more than the total, so
            // they are scaled to share it.
            let gpu = pdh.filter(|p| p.has(GPU_ENGINE)).map(|p| {
                let mut per_pid_eng: HashMap<(u32, String), f64> = HashMap::new();
                let mut per_eng: HashMap<String, f64> = HashMap::new();
                for (inst, v) in p.values(GPU_ENGINE) {
                    if let Some((pid, luid, eng)) = super::parse_gpu_instance(&inst) {
                        *per_pid_eng.entry((pid, eng.clone())).or_default() += v;
                        *per_eng.entry(format!("{luid}/{eng}")).or_default() += v;
                    }
                }
                let total = per_eng.values().cloned().fold(0.0, f64::max).min(100.0);
                let mut per_pid: HashMap<u32, f64> = HashMap::new();
                for ((pid, _), v) in per_pid_eng {
                    let e = per_pid.entry(pid).or_default();
                    *e = e.max(v);
                }
                let mut by: HashMap<String, f64> = HashMap::new();
                for (pid, v) in per_pid {
                    *by.entry(name_of(pid)).or_default() += v;
                }
                let sum: f64 = by.values().sum();
                if sum > total && sum > 0.0 {
                    by.values_mut().for_each(|v| *v *= total / sum);
                }
                json!({"total": r1(total), "by": top(by.into_iter().collect(), &[])})
            });

            let vram = pdh.filter(|p| p.has(GPU_PROC_MEM)).map(|p| {
                let mut by: HashMap<String, f64> = HashMap::new();
                for (inst, v) in p.values(GPU_PROC_MEM) {
                    if let Some((pid, _, _)) = super::parse_gpu_instance(&inst) {
                        *by.entry(name_of(pid)).or_default() += v / MB;
                    }
                }
                let seen: f64 = by.values().sum();
                let used: f64 = p.values(GPU_ADAPTER_MEM).iter().map(|v| v.1 / MB).sum::<f64>().max(seen);
                let total = if self.vram_total_mb > 0.0 { Some(self.vram_total_mb) } else { None };
                json!({"total": total, "used": r1(used), "by": top(by.into_iter().collect(), &[(super::UNSEEN, used - seen)])})
            });

            let io_seen: f64 = io.values().sum();
            let out = json!({
                "t": crate::sys::now(),
                "cpu": {"total": r1(cpu_total), "by": top(list(cpu), &[(super::UNSEEN, (cpu_total - cpu_seen).max(0.0))])},
                "ram": {"total": r1(ram_total), "used": r1(ram_used), "by": top(list(mem), &[(super::PAGED_POOL, paged), (super::NONPAGED_POOL, nonpaged), (super::FILE_CACHE, cache), (super::SHARED, shared)])},
                "gpu": gpu,
                "vram": vram,
                "disk": {"busy": disk_busy.map(r1), "rate": r1(disk_rate.unwrap_or(io_seen)), "by": top(list(io), &[])},
            });
            self.prev = now;
            self.prev_sys = sys;
            Some(out)
        }
    }

    fn r1(x: f64) -> f64 {
        (x * 10.0).round() / 10.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_instances() {
        let (pid, luid, eng) = parse_gpu_instance("pid_1234_luid_0x00000000_0x0000D1F2_phys_0_eng_3_engtype_3D").unwrap();
        assert_eq!((pid, luid.as_str(), eng.as_str()), (1234, "0x00000000_0x0000D1F2", "3D"));
        let (pid, _, eng) = parse_gpu_instance("pid_77_luid_0x00000000_0x0000D1F2_phys_0").unwrap();
        assert_eq!((pid, eng.as_str()), (77, ""));
        assert!(parse_gpu_instance("_Total").is_none());
    }

    #[test]
    fn process_record_layout() {
        // SYSTEM_PROCESS_INFORMATION is 0x100 bytes on 64-bit Windows; a field out of place would shift all after it
        #[cfg(all(windows, target_pointer_width = "64"))]
        assert_eq!(std::mem::size_of::<win::SysProcForTest>(), 0x100);
    }

    #[test]
    fn names_and_top() {
        assert_eq!(program_name("Chrome.EXE"), "Chrome");
        assert_eq!(program_name("System"), "System");
        let by: Vec<(String, f64)> = (0..15).map(|i| (format!("p{i}"), i as f64)).collect();
        let t = top(by, &[(UNSEEN, 5.0), (SHARED, 0.0)]);
        let a = t.as_array().unwrap();
        assert_eq!(a.len(), TOP + 2);
        assert_eq!(a[0][0], "p14");
        assert_eq!(a[TOP], json!([OTHER, 3.0])); // p0 + p1 + p2
        assert_eq!(a[TOP + 1], json!([UNSEEN, 5.0]));
    }
}

#[cfg(test)]
mod live {
    /// What the system_stats tool returns on this PC (cargo test sysmon_report -- --ignored --nocapture).
    #[test]
    #[ignore]
    fn sysmon_report() {
        std::thread::sleep(std::time::Duration::from_millis(10));
        println!("{}", super::report(60));
    }
}
