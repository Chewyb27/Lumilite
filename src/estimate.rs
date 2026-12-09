//! How long a step will take, from what it is rather than only from how long that kind of step took before.
//!
//!   - a command: the time it is told to wait (Start-Sleep 30, sleep 5m, timeout /t 10, ping -n 6, time.sleep(2))
//!     is a floor, and past runs are grouped by what it runs ("cargo test", "git status"), not lumped together as
//!     "a command";
//!   - the model reading: the tokens it hasn't read yet at this PC's (or service's) measured reading speed, plus the
//!     usual wait before it starts. The speed is learned from llama.cpp's own timings, or from time to first token.
//!
//! The chat's progress bubbles (task_bubbles.js) turn these into a bar and "about 20s left".

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

// ---------------------------------------------------------------- commands

/// Milliseconds the command is told to wait, added up (capped at its timeout). A background command returns at once.
pub fn command_floor_ms(cmd: &str, timeout_s: u64, background: bool) -> u64 {
    if background {
        return 0;
    }
    let total: f64 = waits(cmd).iter().sum();
    ((total * 1000.0) as u64).min(timeout_s * 1000)
}

/// Each wait in the command, in seconds.
fn waits(cmd: &str) -> Vec<f64> {
    let words: Vec<String> = cmd
        .split(|c: char| c.is_whitespace() || c == ';' || c == '|' || c == '&' || c == '{' || c == '}')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect();
    let mut out = vec![];
    let num = |s: &str| s.trim_matches(|c| c == '\'' || c == '"' || c == '(' || c == ')').parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        let next = |k: usize| words.get(i + k).map(String::as_str).unwrap_or("");
        match w {
            // PowerShell: Start-Sleep 5, -Seconds 5, -s 5, -Milliseconds 500, -m 500 (and the alias sleep)
            "start-sleep" | "sleep" => {
                let (mut secs, mut j) = (None, 1);
                while j <= 3 {
                    let a = next(j);
                    if a.starts_with("-mil") || a == "-m" || a == "-ms" {
                        secs = num(next(j + 1)).map(|v| v / 1000.0);
                        break;
                    }
                    if a.starts_with("-s") || a.starts_with("-dur") {
                        secs = num(next(j + 1));
                        break;
                    }
                    if let Some(v) = duration(a) {
                        secs = Some(v);
                        break;
                    }
                    j += 1;
                }
                if let Some(s) = secs {
                    out.push(s);
                }
            }
            // cmd: timeout /t 10 (or timeout 10 alone). Not GNU "timeout 10 make": that is a limit, not a wait.
            "timeout" | "timeout.exe" => {
                let n = if next(1) == "/t" { Some(next(2)) } else if ["", "/nobreak", ">", ">nul"].contains(&next(2)) { Some(next(1)) } else { None };
                if let Some(v) = n.and_then(num) {
                    out.push(v);
                }
            }
            // the old trick: ping -n 6 127.0.0.1 waits about 5 s (one second between replies)
            "ping" | "ping.exe" => {
                for j in 1..4 {
                    if next(j) == "-n" || next(j) == "-c" {
                        if let Some(v) = num(next(j + 1)) {
                            out.push((v - 1.0).max(0.0));
                        }
                    }
                }
            }
            _ => {
                // time.sleep(2) / asyncio.sleep(0.5) in inline Python, Thread.sleep(1500) in Java/C#
                for (pat, scale) in [("time.sleep(", 1.0), ("asyncio.sleep(", 1.0), ("thread.sleep(", 0.001)] {
                    if let Some(at) = w.find(pat) {
                        let rest = &w[at + pat.len()..];
                        let end = rest.find(')').unwrap_or(rest.len());
                        if let Some(v) = num(&rest[..end]) {
                            out.push(v * scale);
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out
}

/// "5", "5s", "2m", "1h", "0.5" -> seconds (sleep's own suffixes).
fn duration(s: &str) -> Option<f64> {
    let s = s.trim_matches(|c| c == '\'' || c == '"');
    let (n, mul) = match s.chars().last()? {
        's' => (&s[..s.len() - 1], 1.0),
        'm' => (&s[..s.len() - 1], 60.0),
        'h' => (&s[..s.len() - 1], 3600.0),
        _ => (s, 1.0),
    };
    n.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).map(|v| v * mul)
}

/// What a command runs, for grouping past runs: the program and its first word that isn't an option or a path
/// ("cargo test", "npm run build", "git status", "python train.py"), lowercase, of the first command in a chain.
pub fn command_key(cmd: &str) -> String {
    let first = cmd.split(['\n', ';', '|']).map(str::trim).find(|s| !s.is_empty()).unwrap_or("");
    let first = first.split("&&").next().unwrap_or("").trim();
    let mut words = first.split_whitespace().map(|w| w.trim_matches(|c| c == '\'' || c == '"' || c == '&' || c == '.')).filter(|w| !w.is_empty());
    let prog = words.next().unwrap_or("").rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
    let prog = prog.strip_suffix(".exe").unwrap_or(&prog).to_string();
    let mut key = prog.clone();
    let takes_sub = ["cargo", "npm", "pnpm", "yarn", "git", "dotnet", "go", "python", "python3", "py", "node", "uv", "pip", "docker", "make", "npx", "gradle", "mvn"];
    if takes_sub.contains(&prog.as_str()) {
        for w in words.by_ref() {
            if w.is_empty() || w.starts_with('-') {
                continue;
            }
            let w = w.to_lowercase();
            key = format!("{prog} {}", w.rsplit(['\\', '/']).next().unwrap_or(&w));
            // "npm run build": the script name too
            if (prog == "npm" || prog == "pnpm" || prog == "yarn") && w == "run" {
                if let Some(s) = words.find(|x| !x.starts_with('-')) {
                    key = format!("{key} {}", s.to_lowercase());
                }
            }
            break;
        }
    }
    key.chars().take(60).collect()
}

// ---------------------------------------------------------------- the model reading

#[derive(Clone, Copy, Debug, Default)]
struct Reading {
    /// tokens a second it reads (prompt processing)
    tps: f64,
    /// milliseconds before it starts, whatever the size (queueing, the network, loading the cache)
    overhead_ms: f64,
    /// The last request: its size as Lumilite counts it (the messages), and as the server counted it (with the tool
    /// descriptions and the template: Lumilite's count leaves those out, so it can be a third of the real size).
    last_approx: usize,
    last_real: usize,
    /// real / Lumilite's count, for a request with nothing to compare against
    scale: f64,
}

static READING: LazyLock<Mutex<HashMap<String, Reading>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Real tokens of this request the model hasn't read before. A model keeps what it read (llama.cpp and most
/// services do), so after a first request it's what the conversation grew by since the last one; the first time
/// (or when the conversation shrank: another chat, or compacted) it's all of it, at the real size it was last seen at.
pub fn new_tokens(model: &str, approx_now: usize) -> usize {
    let r = READING.lock().unwrap().get(model).copied().unwrap_or_default();
    let scale = if r.scale > 0.0 { r.scale } else { 1.0 };
    if r.last_approx > 0 && approx_now >= r.last_approx {
        approx_now - r.last_approx
    } else {
        (approx_now as f64 * scale) as usize
    }
}

/// Expected milliseconds before the first word, once a speed is known.
pub fn reading_ms(model: &str, new_tokens: usize) -> Option<u64> {
    let r = *READING.lock().unwrap().get(model)?;
    (r.tps > 0.0).then(|| (new_tokens as f64 / r.tps * 1000.0 + r.overhead_ms) as u64)
}

/// What one request told us. `approx_now`: Lumilite's count of it (plus the answer, which the next one will carry);
/// `guessed_new`: what new_tokens said; then what the server said, when it did (real size, tokens read anew, its own
/// reading speed) and how long before the first token.
pub struct Read {
    pub approx_now: usize,
    pub guessed_new: usize,
    pub real_total: Option<usize>,
    pub real_new: Option<usize>,
    pub server_tps: Option<f64>,
    pub first_token_ms: Option<u64>,
}

pub fn learn_reading(model: &str, x: Read) {
    let mut all = READING.lock().unwrap();
    let r = all.entry(model.to_string()).or_default();
    if let Some(real) = x.real_total.filter(|t| *t > 0) {
        r.scale = real as f64 / x.approx_now.max(1) as f64;
        r.last_real = real;
    }
    r.last_approx = x.approx_now;
    let Some(ttft) = x.first_token_ms.map(|v| v as f64) else { return };
    let new = x.real_new.unwrap_or(x.guessed_new);
    // the server's own rate is exact; otherwise only a large read says much about the rate
    let rate = x.server_tps.filter(|v| *v > 0.0).or_else(|| (new >= 1500).then(|| new as f64 / (ttft / 1000.0).max(0.05)));
    if let Some(rate) = rate {
        r.tps = if r.tps > 0.0 { r.tps * 0.6 + rate * 0.4 } else { rate };
    }
    if r.tps > 0.0 {
        let over = (ttft - new as f64 / r.tps * 1000.0).max(0.0);
        r.overhead_ms = if r.overhead_ms > 0.0 { r.overhead_ms * 0.7 + over * 0.3 } else { over };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_in_commands() {
        assert_eq!(command_floor_ms("Start-Sleep -Seconds 30; Write-Output done", 120, false), 30_000);
        assert_eq!(command_floor_ms("Start-Sleep 5", 120, false), 5_000);
        assert_eq!(command_floor_ms("start-sleep -s 2; start-sleep -Milliseconds 500", 120, false), 2_500);
        assert_eq!(command_floor_ms("sleep 1.5 && echo hi", 120, false), 1_500);
        assert_eq!(command_floor_ms("sleep 2m", 600, false), 120_000);
        assert_eq!(command_floor_ms("timeout /t 10 /nobreak", 120, false), 10_000);
        assert_eq!(command_floor_ms("ping -n 6 127.0.0.1 > nul", 120, false), 5_000);
        assert_eq!(command_floor_ms("python -c \"import time; time.sleep(3); print(1)\"", 120, false), 3_000);
        // capped at the timeout, nothing when it runs in the background, nothing to find in ordinary commands
        assert_eq!(command_floor_ms("Start-Sleep 900", 120, false), 120_000);
        assert_eq!(command_floor_ms("Start-Sleep 30", 120, true), 0);
        assert_eq!(command_floor_ms("cargo test --quiet", 120, false), 0);
        assert_eq!(command_floor_ms("Get-Content timeout.log", 120, false), 0);
        assert_eq!(command_floor_ms("timeout 10 make check", 120, false), 0);
    }

    #[test]
    fn keys() {
        assert_eq!(command_key("cargo test --quiet local_"), "cargo test");
        assert_eq!(command_key("npm run build -- --watch"), "npm run build");
        assert_eq!(command_key("git -C repo status"), "git repo"); // close enough: still apart from "git log"
        assert_eq!(command_key("C:\\Python314\\python.exe scripts\\train.py --fast"), "python train.py");
        assert_eq!(command_key("Get-ChildItem src; cargo build"), "get-childitem");
        assert_eq!(command_key("& \"C:\\tools\\rg.exe\" foo"), "rg");
    }

    #[test]
    fn reading_speed() {
        let m = "test-model-reading";
        let read = |approx_now, guessed_new, real_total, real_new, tps, ms| Read { approx_now, guessed_new, real_total, real_new, server_tps: tps, first_token_ms: ms };
        assert_eq!(new_tokens(m, 1300), 1300);
        assert!(reading_ms(m, 1300).is_none());
        // Lumilite counted 1300; the server read 3500 (tool descriptions too) at 80 tokens/s, first token after 45 s
        learn_reading(m, read(1300, 1300, Some(3500), Some(3500), Some(80.0), Some(45_000)));
        let ms = reading_ms(m, 3500).unwrap();
        assert!((43_000..46_000).contains(&ms), "{ms}");
        // the next request grew by a tool result of ~600 tokens: only that is read
        assert_eq!(new_tokens(m, 1900), 600);
        // another, shorter conversation: all of it, at the real size (x2.7)
        let n = new_tokens(m, 1000);
        assert!((2600..2800).contains(&n), "{n}");
    }
}
