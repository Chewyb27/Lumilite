//! Download one model's files from Hugging Face into a plain folder, resuming where it stopped.
//!
//! Every file is written to <name>.part and continued with an HTTP Range request, across restarts, for as long as it
//! takes; a stalled connection is dropped and picked up again; and each large file is checked against the SHA-256
//! Hugging Face publishes before it is accepted. The engines then load from the folder directly.

use crate::net::{self, NetError, Profile};
use crate::tools;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MAX_FAILS: u32 = 8;

pub struct FileInfo {
    pub name: String,
    pub size: u64,
    pub sha256: Option<String>,
}

/// (revision, files) of a repo, limited to names matching any of `allow` (all files when empty).
pub fn wanted(repo: &str, allow: &[&str]) -> Result<(String, Vec<FileInfo>), String> {
    let mut last = String::new();
    for attempt in 0..4u64 {
        match net::get(Profile::Normal, &format!("https://huggingface.co/api/models/{repo}?blobs=true"), &[]) {
            Ok(mut r) if net::status(&r) == 200 => {
                let v: Value = net::json(&mut r).ok_or("Hugging Face sent something unreadable.")?;
                let rev = v["sha"].as_str().unwrap_or("main").to_string();
                let files = v["siblings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| {
                        let name = s["rfilename"].as_str()?.to_string();
                        if !allow.is_empty() && !allow.iter().any(|p| tools::fnmatch(&name, p)) {
                            return None;
                        }
                        Some(FileInfo {
                            size: s["size"].as_u64().or(s["lfs"]["size"].as_u64()).unwrap_or(0),
                            sha256: s["lfs"]["sha256"].as_str().map(String::from),
                            name,
                        })
                    })
                    .collect();
                return Ok((rev, files));
            }
            Ok(r) => last = format!("HTTP {}", net::status(&r)),
            Err(e) => last = e.kind().to_string(),
        }
        std::thread::sleep(Duration::from_secs(5 * (attempt + 1)));
    }
    Err(format!("connection failed: could not reach Hugging Face ({last})"))
}

fn failed(e: &str, fails: u32, progressed: bool, name: &str, log: &dyn Fn(&str)) -> Result<u32, String> {
    let fails = if progressed { 1 } else { fails + 1 };
    if fails > MAX_FAILS {
        return Err(format!("download failed: connection keeps dropping on {name} ({e})"));
    }
    let wait = (3 * fails).min(30);
    log(&format!("connection interrupted on {name} ({e}); continuing in {wait}s"));
    std::thread::sleep(Duration::from_secs(wait as u64));
    Ok(fails)
}

/// Download `url` to `dest`, continuing dest.part if it is there. progress(n) hears bytes written so far.
pub fn fetch(url: &str, dest: &Path, f: &FileInfo, progress: &dyn Fn(u64), log: &dyn Fn(&str), cancel: &AtomicBool) -> Result<(), String> {
    if dest.is_file() && (f.size == 0 || dest.metadata().map(|m| m.len()).unwrap_or(0) == f.size) {
        progress(f.size);
        return Ok(());
    }
    if let Some(p) = dest.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let part = dest.with_file_name(format!("{}.part", dest.file_name().unwrap().to_string_lossy()));
    let mut fails = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("paused".into());
        }
        let mut have = part.metadata().map(|m| m.len()).unwrap_or(0);
        if f.size > 0 && have > f.size {
            let _ = std::fs::remove_file(&part);
            have = 0;
        }
        if f.size > 0 && have == f.size {
            break;
        }
        let before = have;
        let range = format!("bytes={have}-");
        let headers: Vec<(&str, &str)> = if have > 0 { vec![("Range", range.as_str())] } else { vec![] };
        let r = match net::get(Profile::Download, url, &headers) {
            Ok(r) => r,
            Err(e) => {
                fails = failed(&e.to_string(), fails, false, &f.name, log)?;
                continue;
            }
        };
        let code = net::status(&r);
        if code == 416 {
            let _ = std::fs::remove_file(&part);
            continue;
        }
        if code != 200 && code != 206 {
            fails = failed(&format!("HTTP {code}"), fails, false, &f.name, log)?;
            continue;
        }
        let resumed = have > 0 && code == 206;
        if !resumed {
            have = 0;
        }
        let mut file = std::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(&part).map_err(|e| e.to_string())?;
        let mut reader = r.into_body().into_reader();
        let mut buf = vec![0u8; 1 << 20];
        let outcome: Result<(), NetError> = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("paused".into());
            }
            match reader.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    if let Err(e) = file.write_all(&buf[..n]) {
                        // disk full: retrying will not help
                        return Err(if e.raw_os_error() == Some(112) || e.kind() == std::io::ErrorKind::StorageFull { "no space left on the disk".into() } else { e.to_string() });
                    }
                    have += n as u64;
                    progress(have);
                }
                Err(e) => break Err(NetError::Other(e.to_string())),
            }
        };
        drop(file);
        match outcome {
            Ok(()) if f.size == 0 || have >= f.size => break,
            Ok(()) => fails = failed("the connection closed early", fails, have > before, &f.name, log)?,
            Err(e) => fails = failed(&e.to_string(), fails, have > before, &f.name, log)?,
        }
    }
    if let Some(want) = &f.sha256 {
        let mut h = Sha256::new();
        let mut file = std::fs::File::open(&part).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 8 << 20];
        loop {
            let n = file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if &got != want {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{} arrived damaged (checksum mismatch); it will be downloaded again", f.name));
        }
    }
    std::fs::rename(&part, dest).map_err(|e| e.to_string())
}

/// The whole repo (filtered) into `dest`. total(n) once, then done(n) as bytes arrive.
pub fn fetch_repo(repo: &str, dest: &Path, allow: &[&str], total: &dyn Fn(u64), done: &dyn Fn(u64), log: &dyn Fn(&str), cancel: &AtomicBool) -> Result<(), String> {
    let (rev, mut files) = wanted(repo, allow)?;
    total(files.iter().map(|f| f.size).sum());
    files.sort_by_key(|f| f.size); // small files first: quick signs of life
    let mut base = 0u64;
    for f in &files {
        let url = format!("https://huggingface.co/{repo}/resolve/{rev}/{}", f.name);
        let b = base;
        fetch(&url, &dest.join(&f.name), f, &|n| done(b + n), log, cancel)?;
        base += f.size;
        done(base);
    }
    let _ = std::fs::write(dest.join(".complete"), &rev);
    Ok(())
}
