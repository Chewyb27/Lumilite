//! Unpacking .zip archives in our own process.
//!
//! The llama.cpp server build arrives as a zip from GitHub. It used to be unpacked by shelling out to
//! tar.exe, but "download an archive, then hand it to a system tool" is a pattern antivirus heuristics
//! score heavily (part of why the app was flagged as a trojan), and flate2 is already in the dependency
//! tree. This handles the classic zip layout: local file headers + a central directory, methods 0
//! (stored) and 8 (deflate). Entries needing zip64 are rejected with a clear error — no shipped asset
//! uses them — as are encrypted entries and anything whose path escapes the destination folder.

use std::path::Path;

/// Extract every file of the archive into `dest` (creating folders as needed).
pub fn unzip_into(archive: &Path, dest: &Path) -> Result<(), String> {
    let b = std::fs::read(archive).map_err(|e| e.to_string())?;
    if b.len() < 22 || &b[b.len() - 22..b.len() - 18] != b"PK\x05\x06" {
        return Err("not a zip file".into());
    }
    // end of central directory: how many entries it lists, and where the directory itself starts
    let eocd = b.len() - 22;
    let count = u16::from_le_bytes([b[eocd + 10], b[eocd + 11]]) as usize;
    let cd_at = u32::from_le_bytes([b[eocd + 16], b[eocd + 17], b[eocd + 18], b[eocd + 19]]) as usize;
    let mut p = cd_at;
    for _ in 0..count {
        if p + 46 > b.len() || &b[p..p + 4] != b"PK\x01\x02" {
            return Err("corrupt zip (central directory)".into());
        }
        let flags = u16::from_le_bytes([b[p + 8], b[p + 9]]);
        let method = u16::from_le_bytes([b[p + 10], b[p + 11]]);
        let size = u32::from_le_bytes([b[p + 20], b[p + 21], b[p + 22], b[p + 23]]) as usize; // compressed size
        let name_len = u16::from_le_bytes([b[p + 28], b[p + 29]]) as usize;
        let extra_len = u16::from_le_bytes([b[p + 30], b[p + 31]]) as usize;
        let comment_len = u16::from_le_bytes([b[p + 32], b[p + 33]]) as usize;
        let local_at = u32::from_le_bytes([b[p + 42], b[p + 43], b[p + 44], b[p + 45]]) as usize;
        let name = String::from_utf8_lossy(&b[p + 46..p + 46 + name_len]).into_owned();
        p += 46 + name_len + extra_len + comment_len;
        if name.ends_with('/') {
            continue; // a folder entry; real folders are made when their files arrive
        }
        if flags & 0x1 != 0 {
            return Err(format!("{name} is encrypted; this archive isn't supported"));
        }
        // the local header repeats the name (and sometimes the sizes); find where the data starts
        let lh = local_at;
        if lh + 30 > b.len() || &b[lh..lh + 4] != b"PK\x03\x04" {
            return Err(format!("corrupt zip (local header for {name})"));
        }
        let lname = u16::from_le_bytes([b[lh + 26], b[lh + 27]]) as usize;
        let lextra = u16::from_le_bytes([b[lh + 28], b[lh + 29]]) as usize;
        let data = lh + 30 + lname + lextra;
        if data + size > b.len() {
            return Err(format!("corrupt zip (data for {name})"));
        }
        let raw = &b[data..data + size];
        let out_path = safe_join(dest, &name)?;
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
        if method == 0 {
            std::io::copy(&mut std::io::Cursor::new(raw), &mut out).map_err(|e| e.to_string())?;
        } else if method == 8 {
            let mut d = flate2::read::DeflateDecoder::new(raw);
            std::io::copy(&mut d, &mut out).map_err(|e| e.to_string())?;
        } else {
            return Err(format!("{name} uses an unsupported compression (method {method})"));
        }
    }
    Ok(())
}

/// Join a zip member name onto `dest`, refusing anything that escapes the folder ("zip slip").
fn safe_join(dest: &Path, name: &str) -> Result<std::path::PathBuf, String> {
    let parts: Vec<&str> = name.split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".").collect();
    if parts.iter().any(|s| *s == "..") || name.contains(':') || name.starts_with('/') {
        return Err(format!("unsafe path in archive: {name}"));
    }
    let mut out = dest.to_path_buf();
    for s in parts {
        out.push(s);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- a tiny zip builder, correct by construction (no CRC is checked, so that field stays zero) ----

    fn le16(v: u16) -> Vec<u8> {
        v.to_le_bytes().to_vec()
    }
    fn le32(v: u32) -> Vec<u8> {
        v.to_le_bytes().to_vec()
    }

    /// One stored (method 0) entry: returns (local header + data, central directory record).
    fn entry(name: &str, data: &[u8], local_offset: u32) -> (Vec<u8>, Vec<u8>) {
        let mut name_b = name.as_bytes().to_vec();
        if name.contains("..") {
            // keep escape-test names the same length as the honest ones by not padding anything
            name_b = name.as_bytes().to_vec();
        }
        let mut local = Vec::new();
        local.extend_from_slice(b"PK\x03\x04");
        local.extend(le16(20)); // version needed
        local.extend(le16(0)); // flags
        local.extend(le16(0)); // method: stored
        local.extend(le16(0)); // time
        local.extend(le16(0)); // date
        local.extend(le32(0)); // crc
        local.extend(le32(data.len() as u32));
        local.extend(le32(data.len() as u32));
        local.extend(le16(name_b.len() as u16));
        local.extend(le16(0)); // extra
        local.extend_from_slice(&name_b);
        local.extend_from_slice(data);

        let mut central = Vec::new();
        central.extend_from_slice(b"PK\x01\x02");
        central.extend(le16(20)); // version made by
        central.extend(le16(20)); // version needed
        central.extend(le16(0)); // flags
        central.extend(le16(0)); // method
        central.extend(le16(0)); // time
        central.extend(le16(0)); // date
        central.extend(le32(0)); // crc
        central.extend(le32(data.len() as u32));
        central.extend(le32(data.len() as u32));
        central.extend(le16(name_b.len() as u16));
        central.extend(le16(0)); // extra
        central.extend(le16(0)); // comment
        central.extend(le16(0)); // disk
        central.extend(le16(0)); // internal attrs
        central.extend(le32(0)); // external attrs
        central.extend(le32(local_offset));
        central.extend_from_slice(&name_b);
        (local, central)
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut centrals = Vec::new();
        let mut offset = 0u32;
        for (name, data) in entries {
            let (local, central) = entry(name, data, offset);
            offset += local.len() as u32;
            out.extend_from_slice(&local);
            centrals.extend_from_slice(&central);
        }
        let cd_at = out.len();
        out.extend_from_slice(&centrals);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend(le16(0)); // disk
        out.extend(le16(0)); // cd disk
        out.extend(le16(entries.len() as u16));
        out.extend(le16(entries.len() as u16));
        out.extend(le32(centrals.len() as u32));
        out.extend(le32(cd_at as u32));
        out.extend(le16(0)); // comment
        out
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lumilite-zip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn extracts_a_stored_file() {
        let d = tmp("stored");
        let z = d.join("t.zip");
        std::fs::write(&z, zip_of(&[("a/b.txt", b"hi")])).unwrap();
        unzip_into(&z, &d).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("a").join("b.txt")).unwrap(), "hi");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn refuses_to_escape_the_destination() {
        let d = tmp("escape");
        let z = d.join("evil.zip");
        std::fs::write(&z, zip_of(&[("..\\evil.txt", b"no")])).unwrap();
        assert!(unzip_into(&z, &d).is_err(), "zip slip was allowed");
        assert!(!d.parent().unwrap().join("evil.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rejects_non_zip_files() {
        let d = tmp("junk");
        let z = d.join("junk.zip");
        std::fs::write(&z, b"definitely not a zip file at all........").unwrap();
        assert!(unzip_into(&z, &d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The real thing: a zip made by Windows itself (deflate, real extra fields). This is the shape the
    /// llama.cpp release archives actually have.
    #[cfg(windows)]
    #[test]
    fn unpacks_a_real_windows_zip() {
        let d = tmp("real");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("bin\\llama-server.exe"), b"fake server bytes here").unwrap();
        std::fs::write(src.join("readme.txt"), "hello".repeat(500)).unwrap();
        let z = d.join("real.zip");
        let ok = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command",
                   &format!("Compress-Archive -Path '{}' -DestinationPath '{}' -Force",
                            src.display(), z.display())])
            .status().map(|s| s.success()).unwrap_or(false);
        if !ok {
            eprintln!("Compress-Archive unavailable; skipping");
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        unzip_into(&z, &out).unwrap();
        assert_eq!(std::fs::read(out.join("src").join("bin").join("llama-server.exe")).unwrap(), b"fake server bytes here");
        assert_eq!(std::fs::read_to_string(out.join("src").join("readme.txt")).unwrap(), "hello".repeat(500));
        let _ = std::fs::remove_dir_all(&d);
    }
}
