//! Updating from inside the app (Settings -> About, and a pill in the top bar when one is waiting).
//!
//! Every push to main is built into an installer by GitHub Actions (.github/workflows/release.yml) and published as a
//! release tagged `build-<n>`, whose notes carry the commit, the installer's SHA-256 and the commits since the last
//! build. This build knows its own number (LUMINITE_BUILD at compile time; 0 for a build made on this PC).
//!
//!   GET  /api/update            {current, latest?, available, notes, error?}   (asks GitHub; cached for 10 minutes)
//!   POST /api/update/install    download the installer, check its SHA-256, then run it silently and close; it
//!                               reopens Lumilite when it's done (installer /RELAUNCH)
//!   GET  /api/update/progress   {state, done, total, error}
//!
//! On the Pi (any non-Windows build) the same buttons follow the `pi-<n>` releases (.github/workflows/build_pi.yml),
//! and installing asks root's `lumilite-update.service` to run (scripts/update_pi.sh: it checks the SHA-256s, tries the
//! new binary, swaps it in and restarts this service). This service may only start that unit (a sudo rule); the page
//! reloads when the new build answers.
//!
//! Each edition follows its own releases (docs/editions.md): the public one the latest `build-<n>`, the personal one
//! `lumi-<n>`, the Pi's `pi-<n>`, so none is ever replaced by another.
//!
//! GitHub is asked without signing in first, which is all a public repository needs. Only when that answers 404 (what
//! GitHub says for a private repository to someone who can't see it) is it asked again with the sign-in git already
//! keeps on this PC (Git Credential Manager, `git credential fill`, never prompting), and the download that follows
//! uses it too. The token goes only to api.github.com, never anywhere else, and is never stored or logged by this app.

use crate::net::{self, Profile};
use crate::settings::{self, s};
use crate::sys;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const BUILD: &str = match option_env!("LUMINITE_BUILD") {
    Some(b) => b,
    None => "0",
};
pub const COMMIT: &str = match option_env!("LUMINITE_COMMIT") {
    Some(c) => c,
    None => "",
};
/// Which edition this is.
pub const EDITION: &str = if cfg!(unix) { "pi" } else if cfg!(feature = "lumi") { "lumi" } else { "public" };
/// The releases it follows are tagged with this and a number.
const TAG: &str = if cfg!(unix) { "pi-" } else if cfg!(feature = "lumi") { "lumi-" } else { "build-" };
const DEFAULT_REPO: &str = "Chewyb27/Lumilite";
const MAX_INSTALLER: u64 = 512 << 20; // the preset avatars made the installer ~150 MB

static CACHE: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
static PROGRESS: Mutex<Value> = Mutex::new(Value::Null);
/// The last check could only see the releases signed in (the repository is private).
static NEEDS_SIGN_IN: AtomicBool = AtomicBool::new(false);

fn repo() -> String {
    let r = s(&settings::load(), &["update", "repo"]).trim().to_string();
    if r.contains('/') && !r.contains(' ') { r } else { DEFAULT_REPO.into() }
}

fn build_number() -> u64 {
    BUILD.parse().unwrap_or(0)
}

/// The build number in a release's tag, if it is one of this edition's.
fn number_in(tag: &str, prefix: &str) -> Option<u64> {
    tag.strip_prefix(prefix)?.parse().ok()
}

/// The newest release with this kind of tag in GitHub's list of them.
fn newest<'a>(list: &'a Value, prefix: &str) -> Option<(u64, &'a Value)> {
    list.as_array()?.iter().filter_map(|r| Some((number_in(r["tag_name"].as_str()?, prefix)?, r))).max_by_key(|(n, _)| *n)
}

/// The GitHub sign-in git keeps for github.com, if there is one (never asks).
fn github_token() -> Option<String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut c = sys::command("git");
    c.args(["credential", "fill"]).env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never").env("GIT_ASKPASS", "");
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c.spawn().ok()?;
    child.stdin.take()?.write_all(b"protocol=https\nhost=github.com\n\n").ok()?;
    let start = Instant::now();
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.strip_prefix("password=").map(|p| p.trim().to_string())).filter(|p| !p.is_empty())
}

fn gh_get(path: &str, token: &Option<String>, accept: &str) -> Result<net::Response, String> {
    let url = format!("https://api.github.com{path}");
    let auth = token.as_ref().map(|t| format!("Bearer {t}"));
    let mut h: Vec<(&str, &str)> = vec![("Accept", accept), ("X-GitHub-Api-Version", "2022-11-28")];
    if let Some(a) = &auth {
        h.push(("Authorization", a));
    }
    net::get(Profile::Normal, &url, &h).map_err(|e| format!("Couldn't reach GitHub ({}).", e.kind()))
}

/// From the release notes: `sha256: <hex>`.
fn sha_from(notes: &str) -> Option<String> {
    notes.lines().find_map(|l| l.trim().strip_prefix("sha256:").map(|h| h.trim().to_lowercase())).filter(|h| h.len() == 64)
}

pub fn check(force: bool) -> Value {
    if cfg!(unix) {
        return pi_check(force);
    }
    if !force {
        if let Some((t, v)) = CACHE.lock().unwrap().as_ref() {
            if t.elapsed() < Duration::from_secs(600) {
                return v.clone();
            }
        }
    }
    let current = json!({"version": env!("CARGO_PKG_VERSION"), "build": build_number(), "commit": COMMIT.chars().take(7).collect::<String>()});
    // "latest" is always a public build; the personal ones are found in the list
    let listed = EDITION != "public";
    let path = if listed { format!("/repos/{}/releases?per_page=60", repo()) } else { format!("/repos/{}/releases/latest", repo()) };
    let accept = "application/vnd.github+json";
    let mut token = None;
    let mut first = gh_get(&path, &None, accept);
    if first.as_ref().is_ok_and(|r| net::status(r) == 404) {
        // a private repository looks missing until asked signed in
        token = github_token();
        if token.is_some() {
            first = gh_get(&path, &token, accept);
        }
    }
    NEEDS_SIGN_IN.store(token.is_some(), Ordering::Relaxed);
    let v = match first {
        Err(e) => json!({"current": current, "available": false, "error": e}),
        Ok(mut r) => {
            let st = net::status(&r);
            let body: Value = net::json(&mut r).unwrap_or(Value::Null);
            if st == 404 {
                let why = if token.is_none() {
                    "No release found. Either none has been published yet, or the repository is private and git on this PC isn't signed in to GitHub with access to it (sign in once with any git push or clone)."
                } else {
                    "No release found, even signed in to GitHub: none has been published yet, or this GitHub account can't see the repository."
                };
                json!({"current": current, "available": false, "error": why})
            } else if st >= 400 {
                json!({"current": current, "available": false, "error": format!("GitHub answered HTTP {st}.")})
            } else if listed && newest(&body, TAG).is_none() {
                json!({"current": current, "available": false, "error": "No build of this edition has been published yet."})
            } else {
                let body = if listed { newest(&body, TAG).map(|(_, r)| r.clone()).unwrap_or(Value::Null) } else { body };
                let tag = body["tag_name"].as_str().unwrap_or("");
                let n = number_in(tag, TAG).unwrap_or(0);
                let notes = body["body"].as_str().unwrap_or("").to_string();
                let asset = body["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str().is_some_and(|n| n.to_lowercase().ends_with(".exe")));
                let available = n > build_number() && asset.is_some();
                json!({"current": current, "available": available,
                       "latest": {"build": n, "tag": tag, "name": body["name"], "published": body["published_at"], "url": body["html_url"],
                                  "size": asset.map(|a| a["size"].clone()), "asset_id": asset.map(|a| a["id"].clone())},
                       "notes": notes.lines().filter(|l| !l.trim_start().starts_with("sha256:")).collect::<Vec<_>>().join("\n"),
                       "local_build": build_number() == 0})
            }
        }
    };
    *CACHE.lock().unwrap() = Some((Instant::now(), v.clone()));
    v
}

pub fn progress() -> Value {
    let p = PROGRESS.lock().unwrap().clone();
    if p.is_null() { json!({"state": "idle"}) } else { p }
}

fn set_progress(v: Value) {
    *PROGRESS.lock().unwrap() = v;
}

/// Download the latest installer in the background, check it, run it and close the app.
pub fn install() -> Result<Value, String> {
    if cfg!(unix) {
        return pi_install();
    }
    if progress()["state"] == "downloading" {
        return Ok(progress());
    }
    let info = check(true);
    if info["available"] != true {
        return Err(info["error"].as_str().unwrap_or("There's no newer version to install.").to_string());
    }
    set_progress(json!({"state": "downloading", "done": 0, "total": info["latest"]["size"]}));
    std::thread::spawn(move || {
        if let Err(e) = download_and_run(&info) {
            set_progress(json!({"state": "failed", "error": e}));
        }
    });
    Ok(progress())
}

fn download_and_run(info: &Value) -> Result<(), String> {
    use sha2::Digest;
    use std::io::Read;
    let token = if NEEDS_SIGN_IN.load(Ordering::Relaxed) { github_token() } else { None };
    let release = gh_get(&format!("/repos/{}/releases/tags/{}", repo(), info["latest"]["tag"].as_str().unwrap_or("")), &token, "application/vnd.github+json")
        .and_then(|mut r| net::json(&mut r).ok_or_else(|| "GitHub's answer was unreadable.".to_string()))?;
    let want = sha_from(release["body"].as_str().unwrap_or("")).ok_or("The release doesn't say the installer's SHA-256, so it won't be run.")?;
    let id = info["latest"]["asset_id"].as_u64().ok_or("The release has no installer.")?;
    let r = gh_get(&format!("/repos/{}/releases/assets/{id}", repo()), &token, "application/octet-stream")?;
    if net::status(&r) >= 400 {
        return Err(format!("GitHub answered HTTP {} for the installer.", net::status(&r)));
    }
    let total = info["latest"]["size"].as_u64().unwrap_or(0);
    let mut reader = r.into_body().into_reader();
    let mut data: Vec<u8> = Vec::with_capacity(total as usize);
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("The download stopped: {e}"))?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if data.len() as u64 > MAX_INSTALLER {
            return Err("The installer is much bigger than expected; not running it.".into());
        }
        set_progress(json!({"state": "downloading", "done": data.len(), "total": total}));
    }
    let got: String = sha2::Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        return Err("The downloaded installer doesn't match the SHA-256 in the release notes; not running it.".into());
    }
    let name = format!("Lumilite-Setup-build-{}.exe", info["latest"]["build"]);
    // under the data folder, not %TEMP%: a freshly written exe in temp is exactly what behavioral
    // antivirus flags as a dropped payload (Behavior:Win32/DefenseEvasion.A!ml fired on this before)
    let dir = crate::paths::data_dir().join("updates");
    let _ = std::fs::create_dir_all(&dir);
    for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let f = old.file_name().to_string_lossy().into_owned();
        if f.starts_with("Lumilite-Setup-") && f != name {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let path = dir.join(&name);
    std::fs::write(&path, &data).map_err(|e| format!("Couldn't save the installer: {e}"))?;
    set_progress(json!({"state": "installing", "done": data.len(), "total": total}));
    sys::log(&format!("update: running {}", path.display()));
    // same folder as now (the installer remembers it), no questions, and Lumilite opens again afterwards
    sys::command(&path)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NOCANCEL", "/CLOSEAPPLICATIONS", "/RELAUNCH"])
        .spawn()
        .map_err(|e| format!("Couldn't start the installer: {e}"))?;
    std::thread::sleep(Duration::from_millis(600));
    crate::voice::shutdown();
    std::process::exit(0);
}

// ---------------------------------------------------------------- the Pi

/// The newest pi-<n> release. A build made before builds knew their number (0) is judged by its own SHA-256.
fn pi_check(force: bool) -> Value {
    if !force {
        if let Some((t, v)) = CACHE.lock().unwrap().as_ref() {
            if t.elapsed() < Duration::from_secs(600) {
                return v.clone();
            }
        }
    }
    let current = json!({"version": env!("CARGO_PKG_VERSION"), "build": build_number(), "commit": COMMIT.chars().take(7).collect::<String>()});
    let v = match gh_get(&format!("/repos/{}/releases?per_page=60", repo()), &None, "application/vnd.github+json") {
        Err(e) => json!({"current": current, "available": false, "error": e}),
        Ok(r) if net::status(&r) >= 400 => json!({"current": current, "available": false, "error": format!("GitHub answered HTTP {}.", net::status(&r))}),
        Ok(mut r) => {
            let list: Value = net::json(&mut r).unwrap_or(Value::Null);
            match newest(&list, TAG) {
                None => json!({"current": current, "available": false, "error": "No Pi build has been published yet."}),
                Some((n, body)) => {
                    let notes = body["body"].as_str().unwrap_or("").to_string();
                    let asset = body["assets"].as_array().into_iter().flatten().find(|a| a["name"] == "lumilite");
                    let newer = if build_number() > 0 {
                        n > build_number()
                    } else {
                        let mine = std::env::current_exe().ok().and_then(|p| std::fs::read(p).ok()).map(|b| {
                            use sha2::Digest;
                            sha2::Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect::<String>()
                        });
                        sha_from(&notes).is_some_and(|want| Some(want) != mine)
                    };
                    json!({"current": current, "available": newer && asset.is_some(),
                           "latest": {"build": n, "tag": body["tag_name"], "name": body["name"], "published": body["published_at"], "url": body["html_url"],
                                      "size": asset.map(|a| a["size"].clone())},
                           "notes": notes.lines().filter(|l| !l.trim_start().starts_with("sha256")).collect::<Vec<_>>().join("\n"),
                           "local_build": false})
                }
            }
        }
    };
    *CACHE.lock().unwrap() = Some((Instant::now(), v.clone()));
    v
}

/// Ask root's updater to run (outside this service, which it restarts). Nothing to download here: it does that.
fn pi_install() -> Result<Value, String> {
    let info = pi_check(true);
    if info["available"] != true {
        return Err(info["error"].as_str().unwrap_or("There's no newer version to install.").to_string());
    }
    let out = std::process::Command::new("sudo")
        .args(["-n", "/usr/bin/systemctl", "start", "--no-block", "lumilite-update.service"])
        .output()
        .map_err(|e| format!("Couldn't ask for the update: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().chars().take(200).collect::<String>();
        return Err(format!("This machine's updater isn't set up for the app (lumilite-update.service and its sudo rule): {why}"));
    }
    sys::log("update: asked lumilite-update.service to install the newest Pi build");
    set_progress(json!({"state": "installing"}));
    Ok(progress())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_edition_finds_its_own_releases() {
        let list = json!([{"tag_name": "pi-1090"}, {"tag_name": "lumi-88"}, {"tag_name": "build-89"}, {"tag_name": "lumi-87"}, {"tag_name": "strata-lumi-1"}, {"tag_name": "v2"}]);
        let found = |p: &str| newest(&list, p).map(|(n, r)| (n, r["tag_name"].as_str().unwrap().to_string()));
        assert_eq!(found("lumi-"), Some((88, "lumi-88".into())));
        assert_eq!(found("build-"), Some((89, "build-89".into())));
        assert_eq!(found("pi-"), Some((1090, "pi-1090".into())));
        assert_eq!(newest(&json!({"message": "Not Found"}), "lumi-").map(|x| x.0), None);
        assert_eq!(number_in("lumi-88", "build-"), None, "a personal build is never offered to the public edition");
        assert!(TAG.starts_with(if EDITION == "public" { "build" } else { EDITION }));
    }
}
