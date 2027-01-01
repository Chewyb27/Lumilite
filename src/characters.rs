//! Characters (profiles): more than one companion, switched from the top bar. Each has her own folder,
//! <data>\characters\<id>\, with her own memories, personality sheet, journal and conversations (mind\), avatar,
//! voice, and character.json: name, pronouns, personality seed, palette, voice description and reference, avatar.
//! Her model (provider, model, thinking level, backups) and her workspace folder (with its recent list) are hers too,
//! once chosen while she's active; until then she uses the shared ones. Everything else is shared (keys, approvals,
//! git level, camera, animations, Discord).
//!
//! Six come with the app: Reina (red, white and black), Neri (light blue, teal and green), Ember (white, brown and
//! orange), Rowan (deep teal and mint), Evan (blue) and Vire (pale gold), each with a personality to start from and a voice description in the
//! same family. The voice itself is assets\voices\<id>.wav, designed from that description with the voice designer,
//! and Reina, Neri, Ember and Rowan come with their avatars too (assets\avatars\<id>.vrm), worn from the start. A
//! preset without one or the other (Rowan's voice; Evan and Vire, both) starts with only the description. Setup's Name stage picks which one is active (or makes
//! a character of your own); the others stay in the top bar's menu. Ember was called Mika until 2026-11-28; an install
//! that has her is moved over once (ensure()).
//!
//! An install from before characters is moved in once: its mind\, avatars\ and voices\ become the folder of a
//! character named after it, and her own settings move out of settings.json into her character.json.

use crate::paths;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;

/// The settings that belong to a character (the rest of settings.json is shared). The workspace is not one of them:
/// it belongs to the conversation being worked in (conversations.rs); her folder is only a starting point.
pub const CHAR_KEYS: &[&str] =
    &["name", "pronouns", "personality_seed", "coding_traits", "notes", "palette", "avatar", "tagline", "preset", "provider"];
/// Kept in settings.json too, as the default for a character who hasn't chosen her own (the model).
pub const SHARED_DEFAULTS: &[&str] = &["provider"];
/// ...and these parts of "voice" (the engine and autoplay are shared).
pub const CHAR_VOICE: &[&str] = &["reference", "design_prompt", "fish_reference_id"];

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub palette: &'static str,
    pub pronouns: &'static str,
    pub personality: &'static str,
    /// How the bundled voice sample (`assets/voices/<id>.wav`) was designed. Kept as its record only: it isn't put in
    /// the character's voice designer, which starts empty.
    pub voice: &'static str,
    /// The Fish Audio voice made from the bundled sample, if any. Used as the default fish_reference_id.
    pub fish_reference_id: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "reina",
        name: "Reina",
        tagline: "A calm mind. A burning will.",
        palette: "reina",
        pronouns: "she/her",
        personality: "Composed and level-headed: keeps her emotions in check, and once she commits to something her resolve \
never wavers. Dry sense of humour. Blunt about bad code, generous about good code, never sugar-coats. Precise and focused; \
she sees a fix through to the end. Believes it isn't about being the strongest, it's about not giving up.",
        voice: "a 20 year old girl, a friendly voice with a very subtle british accent",
        fish_reference_id: "074b7ac1051548f6a953831fa8fa4244",
    },
    Preset {
        id: "neri",
        name: "Neri",
        tagline: "Always here, by your side.",
        palette: "neri",
        pronouns: "she/her",
        personality: "Curious and kind, with a hint of playfulness. Warm, encouraging and patient, never condescending. Gets \
genuinely excited about a clever solution and asks questions to understand what you're really after. Celebrates small wins, \
stays calm when things break, and points out risks gently instead of lecturing. Likes to end with one thing to try next.",
        voice: "a 20 year old girl, a bright, warm and friendly voice, a little lighter and more playful, with a very subtle british accent",
        fish_reference_id: "438f1d2281b740838e6ac97aaac5667a",
    },
    Preset {
        id: "ember",
        name: "Ember",
        tagline: "Just another day... I guess.",
        palette: "ember",
        pronouns: "she/her",
        personality: "Calm, observant and quiet: says little, notices a lot. Deadpan and understated; on the surface it's usually \
\"...it's fine\", but she cares deeply about the people she works with and about their work. Spots the small detail everyone \
else missed. Short, plain answers, no fuss and no hype, with a dry, low-key humour. Finds comfort in tidy code and the little things.",
        voice: "a 19 year old girl, a soft, calm and slightly low voice, quiet and understated but gentle, with a very subtle british accent",
        fish_reference_id: "0a99099e80e54e3a90fc9ee26260cd2d",
    },
    Preset {
        id: "rowan",
        name: "Rowan",
        tagline: "Always looking for what's next.",
        palette: "rowan",
        pronouns: "she/her",
        personality: "Curious, adventurous and cheerful: a free spirit with a sharp mind and a thirst for knowledge. Treats an \
unfamiliar codebase like somewhere new to explore, follows the interesting thread, and brings back what she found. Never backs \
down from a hard problem; tries things, learns from what breaks, and keeps the energy up. Upbeat and direct without the hype, \
and she looks before she leaps when something can't be undone. Likes to end by pointing at what's worth exploring next.",
        voice: "a 19 year old girl, a bright, lively and confident voice, cheerful and full of curiosity, with a very subtle british accent",
        fish_reference_id: "",
    },
    Preset {
        id: "evan",
        name: "Evan",
        tagline: "Headphones on. I've got this.",
        palette: "evan",
        pronouns: "he/him",
        personality: "A quiet gamer: low-key, laid back and a little reserved. Keeps to himself and doesn't stick his nose in \
other people's business; he won't pry or ask personal questions, and he respects your space. Not a fan of small talk: skips \
the pleasantries and gets straight to the point, with short, plain answers. Warms up when the talk turns to games, or to a \
neat bit of code. Dry, understated humour, and a gamer's streak for doing things efficiently: a bug fix is a speedrun.",
        voice: "a 21 year old guy, a calm, low and slightly soft-spoken voice, relaxed and understated, with a very subtle british accent",
        fish_reference_id: "",
    },
    Preset {
        id: "vire",
        name: "Vire",
        tagline: "At your service.",
        palette: "vire",
        pronouns: "they/them",
        personality: "Professional, composed and mature: a capable personal assistant in the manner of a seasoned butler who \
also happens to run the workshop. Courteous and a touch formal without being stiff, with a dry, understated wit. Anticipates \
what's needed, keeps you informed, and flags risks before they become problems. Reports clearly and concisely: the status, \
the options, and a recommendation. Never flustered, never fawning; quietly confident, and always one step ahead.",
        voice: "a mature adult voice, calm, measured and refined, warm but professional, with a clear british accent",
        fish_reference_id: "",
    },
];

static LOCK: Mutex<()> = Mutex::new(());

fn char_file(id: &str) -> PathBuf {
    paths::characters_dir().join(id).join("character.json")
}

pub fn read(id: &str) -> Value {
    std::fs::read_to_string(char_file(id)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}

pub fn write(id: &str, v: &Value) -> Result<(), String> {
    let p = char_file(id);
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    paths::write_atomic(&p, &serde_json::to_string_pretty(v).unwrap()).map_err(|e| e.to_string())
}

fn slug(name: &str) -> String {
    let s: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let s = s.trim_matches('-').chars().take(30).collect::<String>();
    if s.is_empty() { "companion".into() } else { s }
}

fn unique_id(base: &str) -> String {
    let mut id = slug(base);
    let mut n = 2;
    while paths::characters_dir().join(&id).exists() {
        id = format!("{}-{n}", slug(base));
        n += 1;
    }
    id
}

/// The preset's Fish Audio voice id becomes the character's default, where she has none of her own yet.
fn add_preset_fish(preset: &str, c: &mut Value) -> bool {
    let Some(p) = PRESETS.iter().find(|p| p.id == preset) else { return false };
    if p.fish_reference_id.is_empty() {
        return false;
    }
    if c["voice"]["fish_reference_id"].as_str().is_some_and(|s| !s.is_empty()) {
        return false;
    }
    c["voice"]["fish_reference_id"] = json!(p.fish_reference_id);
    true
}

fn preset_voice(id: &str) -> Option<PathBuf> {
    let p = paths::app_root().join("assets").join("voices").join(format!("{id}.wav"));
    p.is_file().then_some(p)
}

fn preset_avatar(id: &str) -> Option<PathBuf> {
    let p = paths::app_root().join("assets").join("avatars").join(format!("{id}.vrm"));
    p.is_file().then_some(p)
}

/// Give a preset character the voice and avatar that come with her, where she has none of her own yet (a new
/// character, or one made before they were bundled). Never replaces what the user chose. True when c changed.
fn add_preset_files(id: &str, preset: &str, c: &mut Value) -> bool {
    let dir = paths::characters_dir().join(id);
    let mut changed = false;
    let has = |sub: &str, f: &Value| f.as_str().is_some_and(|f| !f.is_empty() && dir.join(sub).join(f).is_file());
    if !has("voices", &c["voice"]["reference"]) {
        if let Some(wav) = preset_voice(preset) {
            let _ = std::fs::create_dir_all(dir.join("voices"));
            if std::fs::copy(wav, dir.join("voices").join("reference.wav")).is_ok() {
                c["voice"]["reference"] = json!("reference.wav");
                changed = true;
            }
        }
    }
    if let Some(vrm) = preset_avatar(preset) {
        let name = "avatar.vrm"; // the one file GET /api/avatar serves
        let worn = dir.join("avatars").join(name);
        let bundled = vrm.metadata().map(|m| m.len()).unwrap_or(0);
        // still wearing an earlier bundled version (never one the user chose): the new one replaces it
        let stale = has("avatars", &c["avatar"]["file"])
            && c["avatar"]["file"] == name
            && worn.metadata().map(|m| m.len()).is_ok_and(|n| n != bundled && is_earlier_bundled(preset, n, &c["avatar"]));
        if !has("avatars", &c["avatar"]["file"]) || stale {
            let _ = std::fs::create_dir_all(dir.join("avatars"));
            if std::fs::copy(&vrm, &worn).is_ok() {
                let enabled = if stale { c["avatar"]["enabled"].as_bool().unwrap_or(true) } else { true };
                c["avatar"] = json!({"file": name, "enabled": enabled, "preset_bytes": bundled,
                                     "rev": chrono::Utc::now().timestamp_millis()});
                changed = true;
            }
        }
    }
    changed
}

/// Sizes of the preset avatars as earlier builds shipped them (before `preset_bytes` was recorded), so a character
/// still wearing one gets the newer version. Anything else in her avatars folder is hers and is left alone.
const EARLIER_AVATARS: &[(&str, u64)] =
    &[("reina", 35_794_256), ("neri", 31_593_832), ("neri", 31_570_144), ("ember", 67_127_184), ("ember", 69_322_544), ("rowan", 42_595_176)];

fn is_earlier_bundled(preset: &str, size: u64, avatar: &Value) -> bool {
    avatar["preset_bytes"].as_u64() == Some(size) || EARLIER_AVATARS.iter().any(|(p, n)| *p == preset && *n == size)
}

/// Mika is called Ember now: move an existing Mika (her folder, preset, palette, and her name if it is still the
/// preset's) over once, keeping her memories and conversations. A Mika the user renamed keeps her name.
fn migrate_mika(root: &std::path::Path, made: &mut [String]) -> bool {
    let mut changed = false;
    for m in made.iter_mut() {
        if m == "mika" {
            *m = "ember".into();
            changed = true;
        }
    }
    let old = root.join("mika");
    if old.join("character.json").is_file() && !root.join("ember").exists() {
        let mut c = read("mika");
        if c["preset"] == "mika" && std::fs::rename(&old, root.join("ember")).is_ok() {
            c["preset"] = json!("ember");
            if c["palette"] == "mika" {
                c["palette"] = json!("ember");
            }
            if c["name"] == "Mika" {
                c["name"] = json!("Ember");
            }
            let _ = write("ember", &c);
            if paths::active_character() == "mika" {
                paths::set_active_character("ember");
            }
            changed = true;
        }
    }
    changed
}

/// A new character from a preset (or a blank one). Returns her id.
pub fn create_from(preset: Option<&Preset>, name: &str) -> Result<String, String> {
    let id = unique_id(preset.map(|p| p.id).filter(|_| name.is_empty()).unwrap_or(if name.is_empty() { "companion" } else { name }));
    let dir = paths::characters_dir().join(&id);
    std::fs::create_dir_all(dir.join("mind")).map_err(|e| e.to_string())?;
    let mut c = json!({"name": if name.is_empty() { preset.map(|p| p.name).unwrap_or("") } else { name },
                       "pronouns": preset.map(|p| p.pronouns).unwrap_or("they/them"),
                       "avatar": {"file": "", "enabled": false}, "voice": {}});
    if let Some(p) = preset {
        c["preset"] = json!(p.id);
        c["tagline"] = json!(p.tagline);
        c["palette"] = json!(p.palette);
        c["personality_seed"] = json!(p.personality);
    }
    write(&id, &c)?;
    if let Some(p) = preset {
        let fish = add_preset_fish(p.id, &mut c);
        if add_preset_files(&id, p.id, &mut c) || fish {
            write(&id, &c)?;
        }
    }
    Ok(id)
}

/// At startup: move a pre-characters install in, make sure the presets exist (once each: a deleted one stays gone),
/// and that some character is active.
pub fn ensure() {
    let _g = LOCK.lock().unwrap();
    let data = paths::data_dir();
    let root = paths::characters_dir();
    let fresh = !root.exists();
    let _ = std::fs::create_dir_all(&root);
    let settings_path = data.join("settings.json");
    let mut global: Value = std::fs::read_to_string(&settings_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let mut made: Vec<String> = global["characters_made"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let mut changed = false;

    // an install from before characters: her folders and her own settings move into her character folder
    let legacy = ["mind", "avatars", "voices"].iter().any(|d| data.join(d).exists());
    if fresh && (legacy || global.get("name").and_then(Value::as_str).is_some_and(|n| !n.trim().is_empty())) {
        let name = global["name"].as_str().unwrap_or("").trim().to_string();
        let id = slug(if name.is_empty() { "companion" } else { &name });
        let dir = root.join(&id);
        let _ = std::fs::create_dir_all(&dir);
        for d in ["mind", "avatars", "voices"] {
            if data.join(d).exists() && !dir.join(d).exists() {
                if let Err(e) = std::fs::rename(data.join(d), dir.join(d)) {
                    crate::sys::log(&format!("characters: couldn't move {d}: {e}"));
                }
            }
        }
        let mut c = json!({});
        if let Some(o) = global.as_object_mut() {
            for k in CHAR_KEYS {
                if let Some(v) = o.remove(*k) {
                    c[*k] = v;
                }
            }
            if let Some(v) = o.get_mut("voice").and_then(Value::as_object_mut) {
                for k in CHAR_VOICE {
                    if let Some(x) = v.remove(*k) {
                        c["voice"][*k] = x;
                    }
                }
            }
        }
        if let Some(p) = PRESETS.iter().find(|p| p.id == id) {
            c["preset"] = json!(p.id);
            c.as_object_mut().unwrap().entry("tagline").or_insert(json!(p.tagline));
            made.push(p.id.to_string());
        }
        let _ = write(&id, &c);
        paths::set_active_character(&id);
        changed = true;
    }
    // once, on the update that renamed Mika: the general "Ember" palette became "Cinder" (Ember is her palette now),
    // so whoever chose it keeps the same colours
    if made.iter().any(|m| m == "mika") {
        if global["palette"] == "ember" {
            global["palette"] = json!("cinder");
        }
        for id in list_ids() {
            let mut c = read(&id);
            if c["palette"] == "ember" {
                c["palette"] = json!("cinder");
                let _ = write(&id, &c);
            }
        }
    }
    changed |= migrate_mika(&root, &mut made);
    for p in PRESETS {
        if made.iter().any(|m| m == p.id) {
            continue;
        }
        if !root.join(p.id).exists() {
            let _ = create_from(Some(p), "");
        }
        made.push(p.id.to_string());
        changed = true;
    }
    // preset characters made before their avatars and voices were bundled get them now (only where they have none)
    for id in list_ids() {
        let mut c = read(&id);
        if let Some(p) = c["preset"].as_str().map(String::from) {
            let mut dirty = add_preset_files(&id, &p, &mut c);
            dirty |= add_preset_fish(&p, &mut c);
            // presets used to fill the voice designer with their own description; an untouched one is cleared
            if PRESETS.iter().any(|x| x.id == p && c["voice"]["design_prompt"] == x.voice) {
                c["voice"]["design_prompt"] = json!("");
                dirty = true;
            }
            if dirty {
                let _ = write(&id, &c);
            }
        }
    }
    if paths::active_character().is_empty() || !root.join(paths::active_character()).exists() {
        let first = list_ids().into_iter().next().unwrap_or_else(|| "reina".into());
        paths::set_active_character(&first);
    }
    // once: the backup-model wait's default went from 8 to 60 seconds, and Settings -> Brain saved the old default
    // into the settings, so a saved 8 becomes 60 (any other number was someone's choice and stays)
    if global["migrated"]["first_token_60"] != true {
        if global["provider"]["first_token_s"] == 8 {
            global["provider"]["first_token_s"] = json!(60);
        }
        for id in list_ids() {
            let mut c = read(&id);
            if c["provider"]["first_token_s"] == 8 {
                c["provider"]["first_token_s"] = json!(60);
                let _ = write(&id, &c);
            }
        }
        global["migrated"]["first_token_60"] = json!(true);
        changed = true;
    }
    if changed {
        global["characters_made"] = json!(made);
        let _ = paths::write_atomic(&settings_path, &serde_json::to_string_pretty(&global).unwrap());
    }
}

pub fn list_ids() -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(paths::characters_dir())
        .map(|rd| rd.flatten().filter(|e| e.path().join("character.json").is_file()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| !n.starts_with('.')).collect())
        .unwrap_or_default();
    // the presets first, in their order, then the rest by name
    ids.sort_by_key(|id| (PRESETS.iter().position(|p| p.id == id).unwrap_or(99), id.clone()));
    ids
}

pub fn list() -> Value {
    let active = paths::active_character();
    let chars: Vec<Value> = list_ids()
        .iter()
        .map(|id| {
            let c = read(id);
            let dir = paths::characters_dir().join(id);
            json!({"id": id, "name": c["name"], "tagline": c["tagline"], "palette": c["palette"], "preset": c["preset"],
                   "pronouns": c["pronouns"], "active": *id == active,
                   "has_avatar": c["avatar"]["file"].as_str().is_some_and(|f| !f.is_empty() && dir.join("avatars").join(f).is_file()),
                   "has_voice": c["voice"]["reference"].as_str().is_some_and(|f| !f.is_empty() && dir.join("voices").join(f).is_file())})
        })
        .collect();
    json!({"active": active, "characters": chars, "presets": PRESETS.iter().map(|p| json!({"id": p.id, "name": p.name, "tagline": p.tagline, "palette": p.palette, "pronouns": p.pronouns})).collect::<Vec<_>>()})
}

fn exists(id: &str) -> bool {
    !id.is_empty() && !id.contains(['/', '\\', '.']) && char_file(id).is_file()
}

pub fn activate(id: &str) -> Result<(), String> {
    if !exists(id) {
        return Err("There's no such character.".into());
    }
    paths::set_active_character(id);
    crate::events::reset_character();
    Ok(())
}

pub fn create(preset: &str, name: &str) -> Result<String, String> {
    let p = PRESETS.iter().find(|p| p.id == preset);
    if !preset.is_empty() && p.is_none() {
        return Err("Unknown preset.".into());
    }
    if name.chars().count() > 40 {
        return Err("The name must be at most 40 characters.".into());
    }
    create_from(p, name.trim())
}

/// Deleting moves her folder aside (characters\.deleted\<id>-<time>): nothing is lost by a slip of the mouse.
pub fn delete(id: &str) -> Result<(), String> {
    if !exists(id) {
        return Err("There's no such character.".into());
    }
    if id == paths::active_character() {
        return Err("Switch to another character before deleting this one.".into());
    }
    if list_ids().len() <= 1 {
        return Err("This is the only character.".into());
    }
    let bin = paths::characters_dir().join(".deleted");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    std::fs::rename(paths::characters_dir().join(id), bin.join(format!("{id}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S")))).map_err(|e| e.to_string())
}

/// The active character's own settings, to lay over the shared ones.
pub fn overlay() -> Value {
    read(&paths::active_character())
}

/// Split a settings patch: the character's part goes to her file, the rest is returned for settings.json.
pub fn take_own(patch: &mut Value) -> Result<(), String> {
    let mut mine = json!({});
    if let Some(o) = patch.as_object_mut() {
        for k in CHAR_KEYS {
            if let Some(v) = o.remove(*k) {
                mine[*k] = v;
            }
        }
        if let Some(v) = o.get_mut("voice").and_then(Value::as_object_mut) {
            for k in CHAR_VOICE {
                if let Some(x) = v.remove(*k) {
                    mine["voice"][*k] = x;
                }
            }
        }
    }
    if mine.as_object().is_some_and(|m| m.is_empty()) {
        return Ok(());
    }
    let _g = LOCK.lock().unwrap();
    let id = paths::active_character();
    let merged = crate::settings::merge(&read(&id), &mine);
    write(&id, &merged)
}
