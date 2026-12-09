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

/// The largest `TOP` as [name, value] pairs, the rest summed as "Other programs", then `rest` (if any) as UNSEEN.
/// Values are rounded to one decimal; zeros are left out.
pub fn top(mut by: Vec<(String, f64)>, rest: f64) -> Value {
    by.sort_by(|a, b| b.1.total_cmp(&a.1));
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    let mut out: Vec<Value> = by.iter().take(TOP).filter(|(_, v)| r1(*v) > 0.0).map(|(n, v)| json!([n, r1(*v)])).collect();
    let other: f64 = by.iter().skip(TOP).map(|(_, v)| v).sum();
    if r1(other) > 0.0 {
        out.push(json!([OTHER, r1(other)]));
    }
    if r1(rest) > 0.0 {
        out.push(json!([UNSEEN, r1(rest)]));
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
            if GetDiskFreeSpaceExW(root.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) != 0 && total > 0 {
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
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::Performance::*;
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::{GetProcessIoCounters, GetProcessTimes, GetSystemTimes, IO_COUNTERS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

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
        open: bool,
    }

    /// One reading of every process we can see.
    fn processes() -> HashMap<u32, Proc> {
        let mut out = HashMap::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut e) != 0;
            while more {
                let pid = e.th32ProcessID;
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                let name = program_name(&String::from_utf16_lossy(&e.szExeFile[..len]));
                let mut p = Proc { name, created: 0, cpu: 0, io: 0, mem: 0, open: false };
                if pid != 0 {
                    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                    if !h.is_null() {
                        p.open = true;
                        let (mut c, mut x, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
                        if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u) != 0 {
                            p.created = ft(&c);
                            p.cpu = ft(&k) + ft(&u);
                        }
                        let mut io: IO_COUNTERS = std::mem::zeroed();
                        if GetProcessIoCounters(h, &mut io) != 0 {
                            p.io = io.ReadTransferCount + io.WriteTransferCount;
                        }
                        let mut m: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
                        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
                        m.cb = cb;
                        if K32GetProcessMemoryInfo(h, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, cb) != 0 {
                            p.mem = m.PrivateWorkingSetSize as u64;
                        } else {
                            // older Windows: no private working set; the whole working set is the nearest figure
                            let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                            let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                            m.cb = cb;
                            if K32GetProcessMemoryInfo(h, &mut m, cb) != 0 {
                                p.mem = m.WorkingSetSize as u64;
                            }
                        }
                        CloseHandle(h);
                    }
                }
                out.insert(pid, p);
                more = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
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
            let pdh = Pdh::new(&[GPU_ENGINE, GPU_PROC_MEM, GPU_ADAPTER_MEM, DISK_IDLE, DISK_BYTES]);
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
                if !p.open {
                    continue;
                }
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
                json!({"total": r1(total), "by": top(by.into_iter().collect(), 0.0)})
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
                json!({"total": total, "used": r1(used), "by": top(by.into_iter().collect(), used - seen)})
            });

            let io_seen: f64 = io.values().sum();
            let out = json!({
                "t": crate::sys::now(),
                "cpu": {"total": r1(cpu_total), "by": top(list(cpu), (cpu_total - cpu_seen).max(0.0))},
                "ram": {"total": r1(ram_total), "used": r1(ram_used), "by": top(list(mem), (ram_used - mem_seen).max(0.0))},
                "gpu": gpu,
                "vram": vram,
                "disk": {"busy": disk_busy.map(r1), "rate": r1(disk_rate.unwrap_or(io_seen)), "by": top(list(io), 0.0)},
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
    fn names_and_top() {
        assert_eq!(program_name("Chrome.EXE"), "Chrome");
        assert_eq!(program_name("System"), "System");
        let by: Vec<(String, f64)> = (0..15).map(|i| (format!("p{i}"), i as f64)).collect();
        let t = top(by, 5.0);
        let a = t.as_array().unwrap();
        assert_eq!(a.len(), TOP + 2);
        assert_eq!(a[0][0], "p14");
        assert_eq!(a[TOP], json!([OTHER, 3.0])); // p0 + p1 + p2
        assert_eq!(a[TOP + 1], json!([UNSEEN, 5.0]));
    }
}
