//! The Pi tool: look after the user's Raspberry Pi (status, containers, logs, start/stop/restart) over SSH.
//!
//! Part of the personal Lumi link, so it is dormant unless LUMINITE_LUMI_LINK=1 (the schema isn't offered and the
//! gate refuses). The Pi's address comes from `lumi_link_url`, so nothing about it is built in.
//!
//! Some containers and stacks are off limits (DREDGE and anything else on the block list): they're left out of every
//! listing, and every action on a container first looks at its name, image and all its labels (which carry the
//! compose project and the Portainer stack) and refuses a match. The tool has no free-form shell, no Portainer
//! access and no use of the Pi Dashboard's login or terminals, so the block can't be walked around through it.

use crate::tool_trait::{Tool, ToolError};
use crate::tools::Ctx;
use serde_json::{Value, json};
use std::time::Duration;

pub const NAME: &str = "pi";

/// Always blocked, whatever the settings say. `pi_blocked` in settings adds more.
const ALWAYS_BLOCKED: &[&str] = &["dredge"];
const MAX_OUT: usize = 12_000;

pub fn blocked_terms(st: &Value) -> Vec<String> {
    let mut v: Vec<String> = ALWAYS_BLOCKED.iter().map(|s| s.to_string()).collect();
    if let Some(a) = st["pi_blocked"].as_array() {
        v.extend(a.iter().filter_map(Value::as_str).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()));
    }
    v
}

/// Does anything in this text (names, image, labels, stack or project names, paths) hit the block list?
pub fn is_blocked(terms: &[String], text: &str) -> bool {
    let t = text.to_lowercase();
    terms.iter().any(|b| t.contains(b.as_str()))
}

fn safe_word(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// (user@host, host) from the link's address and the optional `pi_user` setting.
fn target(st: &Value) -> Result<(String, String), String> {
    if !crate::lumi_link::enabled() {
        return Err("the Pi link isn't switched on".into());
    }
    let url = st["lumi_link_url"].as_str().unwrap_or("").trim();
    let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")).ok_or("the Pi's address isn't set (Lumi link)")?;
    let host = rest.split(['/', ':']).next().unwrap_or("");
    if !safe_word(host, 253) {
        return Err("the Pi's address doesn't look like a host name".into());
    }
    let user = st["pi_user"].as_str().filter(|u| !u.trim().is_empty()).unwrap_or("chewy").trim();
    if !safe_word(user, 32) {
        return Err("pi_user isn't a plain user name".into());
    }
    Ok((format!("{user}@{host}"), host.to_string()))
}

pub fn available(st: &Value) -> bool {
    target(st).is_ok()
}

fn ssh(st: &Value, remote: &str, secs: u64) -> Result<String, String> {
    let (dest, _) = target(st)?;
    let mut c = crate::sys::command("ssh");
    c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=8", "-o", "ServerAliveInterval=5", &dest, remote]);
    let out = crate::sys::run_capture(c, Duration::from_secs(secs)).map_err(|e| format!("couldn't run ssh: {e}"))?;
    if out.timed_out {
        return Err("the Pi didn't answer in time".into());
    }
    let mut text = out.stdout;
    if out.code != Some(0) {
        let err = out.stderr.trim();
        if text.trim().is_empty() || err.starts_with("ssh:") || err.contains("Permission denied") {
            return Err(if err.is_empty() { format!("ssh exited with {:?}", out.code) } else { err.to_string() });
        }
        text.push_str(&format!("\n(exit code {:?}) {err}", out.code));
    }
    Ok(text)
}

fn clip(s: &str) -> String {
    if s.len() <= MAX_OUT {
        return s.to_string();
    }
    let mut end = MAX_OUT;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[... cut]", &s[..end])
}

/// Look the container up and refuse it if it's blocked. Returns (full id, name). The action then uses the id.
fn resolve(st: &Value, name: &str) -> Result<(String, String), ToolError> {
    if !safe_word(name, 128) {
        return Err(ToolError::Refused("that isn't a container name".into()));
    }
    let text = ssh(st, &format!("docker inspect -f '{{{{.Id}}}}|{{{{.Name}}}}|{{{{.Config.Image}}}}|{{{{json .Config.Labels}}}}' {name}"), 20)
        .map_err(|_| ToolError::Failed(format!("no container called {name}, or the Pi couldn't be reached")))?;
    let line = text.lines().next().unwrap_or("");
    let mut p = line.splitn(2, '|');
    let id = p.next().unwrap_or("").trim().to_string();
    let rest = p.next().unwrap_or("");
    if id.len() < 12 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ToolError::Failed(format!("no container called {name}")));
    }
    // what the user typed counts too, in case it's an id prefix of something that then resolves to a blocked name
    if is_blocked(&blocked_terms(st), &format!("{name} {rest}")) {
        return Err(ToolError::Refused(format!("{name} is on the Pi block list, so this tool won't touch it.")));
    }
    let cname = rest.split('|').next().unwrap_or("").trim_start_matches('/').to_string();
    Ok((id, cname))
}

fn run(a: &Value, ctx: &Ctx) -> Result<String, ToolError> {
    let st = &ctx.settings;
    target(st).map_err(ToolError::Refused)?;
    let action = a["action"].as_str().unwrap_or("");
    let container = a["container"].as_str().unwrap_or("").trim();
    match action {
        "status" => {
            let t = ssh(st, "uptime; free -m | head -2; df -h / 2>/dev/null | tail -1; echo '-- failed units:'; systemctl --failed --no-legend --no-pager; echo '-- pi-dashboard, docker:'; systemctl is-active pi-dashboard docker", 25)
                .map_err(ToolError::Failed)?;
            Ok(clip(&t))
        }
        "containers" => {
            let t = ssh(st, "docker ps -a --no-trunc --format '{{.Names}}|{{.Image}}|{{.Status}}|{{.Labels}}'", 25).map_err(ToolError::Failed)?;
            let terms = blocked_terms(st);
            let mut out = String::from("name | image | status\n");
            let mut hidden = false;
            for line in t.lines().filter(|l| !l.trim().is_empty()) {
                if is_blocked(&terms, line) {
                    hidden = true;
                    continue;
                }
                let mut p = line.splitn(4, '|');
                out.push_str(&format!("{} | {} | {}\n", p.next().unwrap_or(""), p.next().unwrap_or(""), p.next().unwrap_or("")));
            }
            if hidden {
                out.push_str("(Some containers are on the block list and left out.)\n");
            }
            Ok(clip(&out))
        }
        "logs" => {
            let (id, _) = resolve(st, container)?;
            let tail = a["tail"].as_i64().unwrap_or(100).clamp(1, 500);
            let t = ssh(st, &format!("docker logs --tail {tail} {id} 2>&1"), 30).map_err(ToolError::Failed)?;
            Ok(clip(&t))
        }
        "start" | "stop" | "restart" => {
            let (id, name) = resolve(st, container)?;
            let t = ssh(st, &format!("docker {action} {id}"), 90).map_err(ToolError::Failed)?;
            Ok(format!("{action}: {name} -> {}", t.trim()))
        }
        "dashboard" => {
            let (_, host) = target(st).map_err(ToolError::Refused)?;
            let port = st["pi_dashboard_port"].as_u64().filter(|p| *p > 0 && *p < 65536).unwrap_or(7070);
            let url = format!("http://{host}:{port}/");
            let state = match crate::net::get(crate::net::Profile::Normal, &url, &[]) {
                Ok(r) => format!("answering (HTTP {})", crate::net::status(&r)),
                Err(e) => format!("not answering ({e})"),
            };
            Ok(format!(
                "Pi Dashboard: {url} is {state}. It needs its own login and has terminals, so open it yourself in the browser; this tool doesn't sign in to it."
            ))
        }
        _ => Err(ToolError::Failed("action must be status, containers, logs, start, stop, restart or dashboard".into())),
    }
}

pub struct PiTool;

impl Tool for PiTool {
    fn name(&self) -> &str {
        NAME
    }

    fn schema(&self) -> Value {
        json!({"type": "function", "function": {"name": NAME, "description":
            "Look after the user's Raspberry Pi over SSH. action: status (load, memory, disk, failed units), containers (list), logs (container, \
tail), start / stop / restart (container), dashboard (is the Pi Dashboard up, and its address). Some containers and stacks are off limits: they're \
left out of lists and refused here.",
            "parameters": {"type": "object", "properties": {
                "action": {"type": "string", "enum": ["status", "containers", "logs", "start", "stop", "restart", "dashboard"]},
                "container": {"type": "string"}, "tail": {"type": "integer"}}, "required": ["action"]}}})
    }

    fn gate(&self, a: &Value, ctx: &Ctx) -> Result<(String, String, String, bool, String), ToolError> {
        if let Err(e) = target(&ctx.settings) {
            return Ok((format!("pi {}", a["action"].as_str().unwrap_or("")), String::new(), String::new(), false, format!("Refused: {e}.")));
        }
        let action = a["action"].as_str().unwrap_or("");
        let c = a["container"].as_str().unwrap_or("");
        let refuse = if c.is_empty() { String::new() } else if is_blocked(&blocked_terms(&ctx.settings), c) { format!("Refused: {c} is on the Pi block list.") } else { String::new() };
        let changes = matches!(action, "start" | "stop" | "restart");
        let summary = if c.is_empty() { format!("pi {action}") } else { format!("pi {action} {c}") };
        Ok((summary, String::new(), if changes { String::new() } else { format!("pi:{action}") }, changes, refuse))
    }

    fn call(&self, a: &Value, ctx: &mut Ctx) -> Result<String, ToolError> {
        run(a, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dredge_is_always_blocked() {
        let t = blocked_terms(&json!({}));
        assert!(is_blocked(&t, "dredgebot"));
        assert!(is_blocked(&t, "dredge-mariadb"));
        assert!(is_blocked(&t, "x|y|com.docker.compose.project=Dredge-Database,a=b"));
        assert!(!is_blocked(&t, "lumi-lumi-server-1|ghcr.io/x/lumi-server|Up"));
    }

    #[test]
    fn settings_add_but_never_remove() {
        let t = blocked_terms(&json!({"pi_blocked": [" Rentalbot ", ""]}));
        assert!(is_blocked(&t, "rentalbot") && is_blocked(&t, "dredgebot"));
    }

    #[test]
    fn names_are_plain_words() {
        assert!(safe_word("lumi-lumi-server-1", 64));
        assert!(!safe_word("-rm", 64) && !safe_word("a;b", 64) && !safe_word("a b", 64) && !safe_word("", 64));
    }

    #[test]
    fn dormant_without_the_switch() {
        // SAFETY: tests in this module don't run alongside others that read this variable
        unsafe { std::env::remove_var("LUMINITE_LUMI_LINK") };
        assert!(target(&json!({"lumi_link_url": "http://100.83.144.90:8080"})).is_err());
    }
}
