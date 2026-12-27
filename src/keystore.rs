//! API keys and tokens, through Windows Credential Manager.
//!
//! Never in settings.json, never logged, never sent to the UI: the UI only ever learns whether a key is set. Fail
//! loud: if the credential store can't be used we refuse to store rather than fall back to a file.
//!
//! Known names (anything else is refused, so a typo can't create a stray credential):
//!     nim             NVIDIA NIM API key
//!     openai_compat   key for a custom OpenAI-compatible endpoint
//!     fish            Fish Audio API key
//!     discord         Discord bot token
//!     hermes          Hermes dashboard password (login-gated dashboards only)
//!     memory.<id>     the text of a memory the user marked secret
//!
//! Credentials are saved as generic credentials named "<name>@LumiNite" (the same names the earlier Python version's
//! keyring library used, so keys saved by it are still found).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

pub const SERVICE: &str = "LumiNite";
pub const NAMES: &[&str] = &["nim", "openai_compat", "fish", "discord", "hermes"];
pub const MEMORY_PREFIX: &str = "memory.";

static FAKE: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn fake() -> bool {
    std::env::var("LUMINITE_FAKE_KEYRING").as_deref() == Ok("1")
}

fn check(name: &str) -> Result<(), String> {
    // the link's own: its passcode, and the PC's model shared with the Pi (model_share.rs)
    #[cfg(feature = "lumi")]
    let link = [crate::lumi_link::SECRET, crate::model_share::SECRET, crate::model_share::PI_SECRET];
    #[cfg(not(feature = "lumi"))]
    let link: [&str; 0] = [];
    if NAMES.contains(&name) || (name.starts_with(MEMORY_PREFIX) && name.len() < 64) || (link.contains(&name) && crate::lumi_link::enabled()) {
        Ok(())
    } else {
        Err(format!("unknown secret name: {name}"))
    }
}

pub fn set_secret(name: &str, value: &str) -> Result<(), String> {
    check(name)?;
    let value = value.trim();
    if fake() {
        let mut m = FAKE.lock().unwrap();
        if value.is_empty() {
            m.remove(name);
        } else {
            m.insert(name.to_string(), value.to_string());
        }
        return Ok(());
    }
    let target = format!("{name}@{SERVICE}");
    if value.is_empty() {
        win::delete(&target);
        if win::read(SERVICE).is_some_and(|(user, _)| user == name) {
            win::delete(SERVICE);
        }
        Ok(())
    } else {
        win::write(&target, name, value)
    }
}

pub fn get_secret(name: &str) -> String {
    if check(name).is_err() {
        return String::new();
    }
    if fake() {
        return FAKE.lock().unwrap().get(name).cloned().unwrap_or_default();
    }
    if let Some((_, v)) = win::read(&format!("{name}@{SERVICE}")) {
        return v;
    }
    match win::read(SERVICE) {
        Some((user, v)) if user == name => v,
        _ => String::new(),
    }
}

/// {name: bool} -- what the UI is allowed to know.
pub fn status() -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for n in NAMES {
        m.insert(n.to_string(), serde_json::Value::Bool(!get_secret(n).is_empty()));
    }
    serde_json::Value::Object(m)
}

/// Every stored secret value, for the outbound scrubber (guard.rs). Never returned over the API.
pub fn all_values(extra: &[String]) -> Vec<String> {
    NAMES.iter().map(|n| n.to_string()).chain(extra.iter().cloned()).map(|n| get_secret(&n)).filter(|v| !v.is_empty()).collect()
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe fn from_wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut n = 0;
        while unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
    }

    /// (user name, secret) of a generic credential.
    pub fn read(target: &str) -> Option<(String, String)> {
        let t = wide(target);
        let mut out: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            if CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut out) == 0 || out.is_null() {
                return None;
            }
            let c = &*out;
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            // saved as UTF-16 (what Windows tools and the old keyring library use); fall back to UTF-8
            let secret = if blob.len() % 2 == 0 {
                let units: Vec<u16> = blob.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                String::from_utf16(&units).unwrap_or_else(|_| String::from_utf8_lossy(blob).into_owned())
            } else {
                String::from_utf8_lossy(blob).into_owned()
            };
            let user = from_wide(c.UserName);
            CredFree(out as *const _);
            Some((user, secret))
        }
    }

    pub fn write(target: &str, user: &str, secret: &str) -> Result<(), String> {
        let t = wide(target);
        let u = wide(user);
        let mut blob: Vec<u8> = secret.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: t.as_ptr() as *mut u16,
            Comment: std::ptr::null_mut(),
            LastWritten: FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: u.as_ptr() as *mut u16,
        };
        if unsafe { CredWriteW(&cred, 0) } == 0 {
            return Err("Windows Credential Manager refused to save the key, so it wasn't saved.".into());
        }
        Ok(())
    }

    pub fn delete(target: &str) {
        let t = wide(target);
        unsafe {
            CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
}

/// Linux (the Pi's headless build): read-only secrets, one file per name in `$LUMINITE_SECRETS_DIR`, put there by root
/// (e.g. /etc/lumilite/secrets/lumi_link, root:lumilite 0640). The app never writes them: it runs builds and shell
/// commands for its tasks, so it may read its keys but can't replace them. A file anyone can read is ignored.
#[cfg(not(windows))]
mod win {
    use std::path::PathBuf;

    fn file(target: &str) -> Option<PathBuf> {
        let name = target.strip_suffix(&format!("@{}", super::SERVICE))?;
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
            return None;
        }
        Some(PathBuf::from(std::env::var_os("LUMINITE_SECRETS_DIR")?).join(name))
    }

    pub fn read(target: &str) -> Option<(String, String)> {
        let p = file(target)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if std::fs::metadata(&p).ok()?.permissions().mode() & 0o007 != 0 {
                crate::sys::log(&format!("keystore: ignoring {} -- anyone can read it (chmod o-rwx)", p.display()));
                return None;
            }
        }
        let v = std::fs::read_to_string(&p).ok()?.trim().to_string();
        let user = target.split('@').next().unwrap_or_default().to_string();
        (!v.is_empty()).then_some((user, v))
    }

    pub fn write(target: &str, _: &str, _: &str) -> Result<(), String> {
        let name = target.split('@').next().unwrap_or_default();
        if name.starts_with(super::MEMORY_PREFIX) {
            return Err("this machine's key store is read-only, so nothing can be kept secret on it. Save it without 'secret', or keep it on the PC.".into());
        }
        Err(match std::env::var_os("LUMINITE_SECRETS_DIR") {
            Some(d) => format!("Keys here are set by the machine's owner, not the app: put it in {}/{name} (root-owned, chmod 640).", PathBuf::from(d).display()),
            None => "No secure credential store is available on this system, so keys can't be saved.".into(),
        })
    }

    pub fn delete(_: &str) {}
}

#[cfg(all(test, feature = "lumi"))]
mod tests {
    use super::*;

    #[test]
    fn the_shared_model_keys_are_judged_like_the_link_passcode() {
        // an unknown name reads as empty forever (the share once failed that way): these go with the link passcode
        let link = check(crate::lumi_link::SECRET).is_ok();
        assert_eq!(check(crate::model_share::SECRET).is_ok(), link);
        assert_eq!(check(crate::model_share::PI_SECRET).is_ok(), link);
        assert!(check("not_a_key").is_err());
    }
}
