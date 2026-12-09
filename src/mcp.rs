//! MCP (Model Context Protocol) client: connects the companion to tools that live in other programs.
//!
//! Servers are listed in settings under `mcp.servers` (Settings -> Connections). Each one's tools are offered to the
//! model as `mcp__<server id>__<tool name>` and every call goes through the approval system like any built-in tool.
//! A tool the server marks read-only (`annotations.readOnlyHint`), or that its entry lists under `read_only`, runs
//! without asking by default; everything else asks.
//!
//! Only the Streamable HTTP transport is built (what Unreal Engine's editor server speaks). The `Transport` trait is
//! where a stdio transport would go: `connect()` picks one from the entry's `transport` field.
//!
//! Unreal Engine 5.9's editor server (`ModelContextProtocol` + `AllToolsets` plugins, http://127.0.0.1:8000/mcp)
//! offers four tools: `list_toolsets`, `describe_toolsets`, `describe_tools` (all marked read-only) and `call_tool`,
//! which runs any of its hundreds of editor tools by name. `presets()` holds that entry.

use crate::net::{self, Profile};
use crate::{events, guard, sys};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::BufRead;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const PREFIX: &str = "mcp__";
const PROTOCOL: &str = "2025-06-18";
/// How long a server's tool list is trusted before it is asked again.
const TOOLS_TTL: Duration = Duration::from_secs(120);
/// After a server didn't answer, how long to wait before trying it again (so a closed editor doesn't slow every turn).
const RETRY_AFTER: Duration = Duration::from_secs(20);
const MAX_RESULT: usize = 24_000;

/// Unreal toolsets offered as ordinary tools (mcp__unreal__QuickTools_read_graph...) instead of only through call_tool.
pub const DEFAULT_PROMOTE: [&str; 2] = ["quick_tools.QuickTools", "BlueprintToolsets.BlueprintDslToolset"];

const UNREAL_HINT: &str = "Unreal Engine editor tools. For Blueprints and assets use the direct tools first: \
mcp__unreal__QuickTools_* take plain names like BP_Player (blueprint_overview and read_graph explain a Blueprint in readable \
text; create_blueprint, create_asset, add_component and add_variable make things), and mcp__unreal__BlueprintDslToolset_* \
(Read, then Edit with its revision) change graph logic. Call them like any other tool, with their own arguments. For anything \
else: list_toolsets, then describe_tools for a tool's arguments, then call_tool (toolset_name, tool_name, arguments). Read \
each result: a failed edit doesn't always raise an error. Changes in the editor can't always be undone, so ask your user to \
save first before big changes.";

/// Ready-made entries the settings page can add with one click.
pub fn presets() -> Value {
    json!([{
        "id": "unreal",
        "name": "Unreal Engine",
        "transport": "http",
        "url": "http://127.0.0.1:8000/mcp",
        "enabled": true,
        "read_only": ["list_toolsets", "describe_toolsets", "describe_tools", "BlueprintDslToolset_Read",
                      "BlueprintDslToolset_Docs", "BlueprintDslToolset_Schema"],
        "promote": DEFAULT_PROMOTE,
        "hint": UNREAL_HINT,
        "help": "In the editor: enable the ModelContextProtocol and AllToolsets plugins, then run ModelContextProtocol.StartServer in the console (or set bAutoStartServer=True)."
    }])
}

// ---------------------------------------------------------------- config

#[derive(Clone, Debug)]
pub struct ServerCfg {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub url: String,
    pub read_only: Vec<String>,
    pub hint: String,
    /// Extra request headers (a server's own passcode); never from the settings page.
    pub headers: Vec<(String, String)>,
    /// Offer only these of its tools (empty: all of them).
    pub only: Vec<String>,
    /// Toolsets behind a call_tool dispatcher (Unreal's) whose tools are offered directly, each with its own schema.
    pub promote: Vec<String>,
}

/// A server id as it can appear in a tool name: letters, digits, '-' and '_' only.
pub fn clean_id(s: &str) -> String {
    let id: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '_' }).collect();
    id.trim_matches('_').chars().take(20).collect()
}

/// The enabled servers in settings.
pub fn configured(st: &Value) -> Vec<ServerCfg> {
    let mut out: Vec<ServerCfg> = vec![];
    for e in st["mcp"]["servers"].as_array().into_iter().flatten() {
        if !e["enabled"].as_bool().unwrap_or(false) {
            continue;
        }
        let id = clean_id(e["id"].as_str().unwrap_or(""));
        if id.is_empty() || out.iter().any(|s| s.id == id) {
            continue;
        }
        let promote = match e["promote"].as_array() {
            Some(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            // an Unreal connection added before promotion existed
            None if id == "unreal" => DEFAULT_PROMOTE.iter().map(|s| s.to_string()).collect(),
            None => vec![],
        };
        out.push(ServerCfg {
            name: e["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(&id).to_string(),
            id,
            transport: e["transport"].as_str().unwrap_or("http").to_string(),
            url: e["url"].as_str().unwrap_or("").trim().to_string(),
            read_only: e["read_only"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
            hint: e["hint"].as_str().unwrap_or("").to_string(),
            headers: vec![],
            only: vec![],
            promote,
        });
    }
    if let Some(cfg) = crate::lumi_link::mcp_server(st) {
        out.retain(|s| s.id != cfg.id);
        out.push(cfg);
    }
    out
}

/// Checked when settings are saved.
pub fn validate(st: &Value) -> Result<(), String> {
    let Some(list) = st["mcp"]["servers"].as_array() else { return Ok(()) };
    let mut seen = vec![];
    for e in list {
        let id = clean_id(e["id"].as_str().unwrap_or(""));
        if id.is_empty() {
            return Err("each MCP server needs an id (letters, digits, - or _)".into());
        }
        if seen.contains(&id) {
            return Err(format!("two MCP servers share the id '{id}'"));
        }
        seen.push(id.clone());
        match e["transport"].as_str().unwrap_or("http") {
            "http" => {
                let url = e["url"].as_str().unwrap_or("").trim();
                let u = url::Url::parse(url).map_err(|_| format!("MCP server '{id}': the address isn't a URL"))?;
                if !matches!(u.scheme(), "http" | "https") {
                    return Err(format!("MCP server '{id}': the address must start with http:// or https://"));
                }
                if u.scheme() == "http" && !is_loopback(url) {
                    return Err(format!("MCP server '{id}': plain http is only allowed on this PC (127.0.0.1 or localhost); use https"));
                }
            }
            other => return Err(format!("MCP server '{id}': the '{other}' transport isn't supported yet (only http)")),
        }
    }
    Ok(())
}

pub fn is_loopback(url: &str) -> bool {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_matches(['[', ']']).to_lowercase())).is_some_and(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "::1"))
}

// ---------------------------------------------------------------- transport

#[derive(Debug)]
pub enum McpError {
    /// Nothing answered (the program isn't running, or its server isn't started).
    Unreachable(String),
    /// The session is gone (the server restarted): start a new one and try again.
    Expired,
    Protocol(String),
}

impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            McpError::Unreachable(s) => write!(f, "not reachable ({s})"),
            McpError::Expired => write!(f, "the session ended"),
            McpError::Protocol(s) => write!(f, "{s}"),
        }
    }
}

/// One way of exchanging JSON-RPC messages with a server.
pub trait Transport: Send {
    /// Send a request and wait for the response with the same id (the whole JSON-RPC response object).
    fn request(&mut self, msg: &Value, long: bool) -> Result<Value, McpError>;
    /// Send a notification (no answer expected).
    fn notify(&mut self, msg: &Value) -> Result<(), McpError>;
}

/// Streamable HTTP: every message is a POST; the answer is JSON or a short event stream.
pub struct Http {
    url: String,
    session: Option<String>,
    protocol: Option<String>,
    headers: Vec<(String, String)>,
}

impl Http {
    pub fn new(url: &str, headers: &[(String, String)]) -> Self {
        Http { url: url.to_string(), session: None, protocol: None, headers: headers.to_vec() }
    }

    fn post(&mut self, msg: &Value, long: bool) -> Result<net::Response, McpError> {
        let mut h: Vec<(&str, &str)> = vec![("Accept", "application/json, text/event-stream")];
        let session = self.session.clone().unwrap_or_default();
        let protocol = self.protocol.clone().unwrap_or_default();
        if !session.is_empty() {
            h.push(("Mcp-Session-Id", &session));
        }
        if !protocol.is_empty() {
            h.push(("MCP-Protocol-Version", &protocol));
        }
        for (k, v) in &self.headers {
            h.push((k, v));
        }
        let p = if long { Profile::Model } else { Profile::Normal };
        let r = net::post_json(p, &self.url, &h, msg).map_err(|e| match e {
            net::NetError::Connect(s) => McpError::Unreachable(s),
            net::NetError::Timeout => McpError::Unreachable("it didn't answer in time".into()),
            net::NetError::Other(s) => McpError::Protocol(s),
        })?;
        if let Some(id) = r.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            self.session = Some(id.to_string());
        }
        let status = net::status(&r);
        if status == 404 && !session.is_empty() {
            self.session = None;
            return Err(McpError::Expired);
        }
        Ok(r)
    }
}

impl Transport for Http {
    fn request(&mut self, msg: &Value, long: bool) -> Result<Value, McpError> {
        let mut r = self.post(msg, long)?;
        let status = net::status(&r);
        let ctype = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
        if !(200..300).contains(&status) {
            let body: String = net::text(&mut r).chars().take(300).collect();
            return Err(McpError::Protocol(format!("HTTP {status} {}", body.trim())));
        }
        if msg["method"] == "initialize" {
            self.protocol = Some(PROTOCOL.to_string());
        }
        if ctype.starts_with("text/event-stream") {
            return read_sse(r, &msg["id"]);
        }
        let text = net::text(&mut r);
        let v: Value = serde_json::from_str(&text).map_err(|_| McpError::Protocol("the answer wasn't JSON".into()))?;
        // a batch answer: find ours
        if let Some(arr) = v.as_array() {
            return arr.iter().find(|m| m["id"] == msg["id"]).cloned().ok_or_else(|| McpError::Protocol("no answer to the request".into()));
        }
        Ok(v)
    }

    fn notify(&mut self, msg: &Value) -> Result<(), McpError> {
        let mut r = self.post(msg, false)?;
        let _ = net::text(&mut r);
        Ok(())
    }
}

/// Read an event stream until the response to `id` arrives. Other messages on it (progress, logs, server requests)
/// are skipped.
fn read_sse(r: net::Response, id: &Value) -> Result<Value, McpError> {
    let mut data = String::new();
    let reader = std::io::BufReader::new(r.into_body().into_reader());
    for line in reader.lines() {
        let line = line.map_err(|e| McpError::Protocol(format!("the stream broke off ({e})")))?;
        if line.is_empty() {
            if let Some(v) = sse_message(&data, id) {
                return Ok(v);
            }
            data.clear();
        } else if let Some(d) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(d.strip_prefix(' ').unwrap_or(d));
        }
    }
    sse_message(&data, id).ok_or_else(|| McpError::Protocol("the stream ended without an answer".into()))
}

fn sse_message(data: &str, id: &Value) -> Option<Value> {
    let v: Value = serde_json::from_str(data.trim()).ok()?;
    let is_ours = |m: &Value| &m["id"] == id && (m.get("result").is_some() || m.get("error").is_some());
    match v {
        Value::Array(a) => a.into_iter().find(is_ours),
        m if is_ours(&m) => Some(m),
        _ => None,
    }
}

// ---------------------------------------------------------------- sessions

struct Session {
    url: String,
    transport: Box<dyn Transport>,
    next_id: u64,
    instructions: String,
    tools: Vec<Value>,
    tools_at: Option<Instant>,
}

impl Session {
    fn rpc(&mut self, method: &str, params: Value, long: bool) -> Result<Value, McpError> {
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
        let v = self.transport.request(&msg, long)?;
        if let Some(e) = v.get("error") {
            return Err(McpError::Protocol(format!("{} (code {})", e["message"].as_str().unwrap_or("error"), e["code"])));
        }
        Ok(v["result"].clone())
    }

    fn initialize(&mut self) -> Result<(), McpError> {
        let r = self.rpc(
            "initialize",
            json!({"protocolVersion": PROTOCOL, "capabilities": {},
                   "clientInfo": {"name": "Lumilite", "version": env!("CARGO_PKG_VERSION")}}),
            false,
        )?;
        self.instructions = r["instructions"].as_str().unwrap_or("").chars().take(1500).collect();
        self.transport.notify(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(())
    }

    fn list_tools(&mut self) -> Result<Vec<Value>, McpError> {
        let mut all = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let r = self.rpc("tools/list", params, false)?;
            all.extend(r["tools"].as_array().cloned().unwrap_or_default());
            cursor = r["nextCursor"].as_str().filter(|c| !c.is_empty()).map(String::from);
            if cursor.is_none() {
                break;
            }
        }
        Ok(all)
    }

    /// The tools of `toolsets`, asked of the server's describe_toolsets and shaped as ordinary tools that call_tool runs.
    /// Empty when the server has no such dispatcher.
    fn promoted(&mut self, toolsets: &[String]) -> Result<Vec<Value>, McpError> {
        let has = |n: &str| self.tools.iter().any(|t| t["name"] == n);
        if toolsets.is_empty() || !has("call_tool") || !has("describe_toolsets") {
            return Ok(vec![]);
        }
        let r = self.rpc("tools/call", json!({"name": "describe_toolsets", "arguments": {"toolset_names": toolsets, "include_schemas": true}}), false)?;
        let text: String = r["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
        Ok(promoted_tools(&serde_json::from_str::<Value>(&text).unwrap_or(Value::Null)))
    }
}

/// describe_toolsets output (with schemas) as ordinary tools named `<Toolset>_<tool>`, each carrying
/// "_route": {toolset, tool} for call_tool.
fn promoted_tools(described: &Value) -> Vec<Value> {
    let mut out = vec![];
    for (toolset, v) in described["toolsets"].as_object().into_iter().flatten() {
        let short = toolset.rsplit('.').next().unwrap_or(toolset);
        for t in v["tools"].as_array().into_iter().flatten() {
            let Some(full) = t["name"].as_str() else { continue };
            let tool = full.strip_prefix(&format!("{toolset}.")).unwrap_or(full);
            out.push(json!({
                "name": format!("{short}_{tool}"),
                "description": t["description"],
                "inputSchema": t["inputSchema"],
                "annotations": {"readOnlyHint": t["annotations"]["accessMode"] == "read"},
                "_route": {"toolset": toolset, "tool": tool},
            }));
        }
    }
    out
}

fn connect(cfg: &ServerCfg) -> Result<Session, McpError> {
    let transport: Box<dyn Transport> = match cfg.transport.as_str() {
        "http" => Box::new(Http::new(&cfg.url, &cfg.headers)),
        other => return Err(McpError::Protocol(format!("the '{other}' transport isn't supported yet"))),
    };
    let mut s = Session { url: cfg.url.clone(), transport, next_id: 0, instructions: String::new(), tools: vec![], tools_at: None };
    s.initialize()?;
    Ok(s)
}

type Shared = Arc<Mutex<Session>>;

#[derive(Default)]
struct Registry {
    sessions: HashMap<String, Shared>,
    /// When a server last failed to answer, and why.
    down: HashMap<String, (Instant, String)>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

/// The server's session, started if needed. `force` ignores a recent failure (the Test button).
fn session(cfg: &ServerCfg, force: bool) -> Result<Shared, McpError> {
    {
        let mut reg = REGISTRY.lock().unwrap();
        if let Some(s) = reg.sessions.get(&cfg.id) {
            if s.lock().unwrap().url == cfg.url {
                return Ok(s.clone());
            }
            reg.sessions.remove(&cfg.id);
        }
        if !force {
            if let Some((at, why)) = reg.down.get(&cfg.id) {
                if at.elapsed() < RETRY_AFTER {
                    return Err(McpError::Unreachable(why.clone()));
                }
            }
        }
    }
    match connect(cfg) {
        Ok(s) => {
            let shared = Arc::new(Mutex::new(s));
            let mut reg = REGISTRY.lock().unwrap();
            reg.down.remove(&cfg.id);
            reg.sessions.insert(cfg.id.clone(), shared.clone());
            Ok(shared)
        }
        Err(e) => {
            REGISTRY.lock().unwrap().down.insert(cfg.id.clone(), (Instant::now(), e.to_string()));
            Err(e)
        }
    }
}

fn forget(id: &str) {
    REGISTRY.lock().unwrap().sessions.remove(id);
}

/// Run `f` on the server's session; if the session ended (the program restarted), start a new one and try once more.
fn with_session<T>(cfg: &ServerCfg, force: bool, f: impl Fn(&mut Session) -> Result<T, McpError>) -> Result<T, McpError> {
    for attempt in 0..2 {
        let s = session(cfg, force || attempt > 0)?;
        let r = f(&mut s.lock().unwrap());
        match r {
            Err(McpError::Expired) | Err(McpError::Unreachable(_)) if attempt == 0 => {
                forget(&cfg.id);
                continue;
            }
            Err(e) => {
                if matches!(e, McpError::Unreachable(_) | McpError::Expired) {
                    forget(&cfg.id);
                    REGISTRY.lock().unwrap().down.insert(cfg.id.clone(), (Instant::now(), e.to_string()));
                }
                return Err(e);
            }
            ok => return ok,
        }
    }
    Err(McpError::Expired)
}

fn tools_of(cfg: &ServerCfg, force: bool) -> Result<(Vec<Value>, String), McpError> {
    with_session(cfg, force, |s| {
        if force || s.tools_at.is_none_or(|t| t.elapsed() > TOOLS_TTL) {
            s.tools = s.list_tools()?;
            match s.promoted(&cfg.promote) {
                Ok(extra) => s.tools.extend(extra),
                Err(e) => sys::log(&format!("mcp: {}: couldn't describe {:?}: {e}", cfg.name, cfg.promote)),
            }
            s.tools_at = Some(Instant::now());
        }
        Ok((s.tools.clone(), s.instructions.clone()))
    })
}

// ---------------------------------------------------------------- what the agent uses

/// A tool name as the model sees it. Names are cut to 64 characters, what OpenAI-style APIs accept.
pub fn tool_name(server: &str, tool: &str) -> String {
    let t: String = tool.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    format!("{PREFIX}{server}__{t}").chars().take(64).collect()
}

/// (server id, tool name on that server) for a model-facing name.
pub fn split(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix(PREFIX)?.split_once("__")
}

pub fn is_mcp(name: &str) -> bool {
    name.starts_with(PREFIX)
}

/// Everything the agent offers the model this turn from MCP: tool schemas, and a few lines for the system prompt.
pub struct Offer {
    pub schemas: Vec<Value>,
    pub prompt: String,
}

pub fn offer(st: &Value) -> Offer {
    let mut schemas = vec![];
    let mut lines = vec![];
    for cfg in configured(st) {
        match tools_of(&cfg, false) {
            Ok((tools, instructions)) => {
                for t in &tools {
                    let Some(name) = t["name"].as_str() else { continue };
                    if !cfg.only.is_empty() && !cfg.only.iter().any(|o| o == name) {
                        continue;
                    }
                    let mut params = t["inputSchema"].clone();
                    if !params.is_object() {
                        params = json!({"type": "object", "properties": {}});
                    }
                    let desc: String = format!("[{}] {}", cfg.name, t["description"].as_str().unwrap_or("")).chars().take(1024).collect();
                    schemas.push(json!({"type": "function", "function": {"name": tool_name(&cfg.id, name), "description": desc, "parameters": params}}));
                }
                let mut line = format!("- {} (tools named {PREFIX}{}__...)", cfg.name, cfg.id);
                let extra = if !cfg.hint.is_empty() { cfg.hint.clone() } else { instructions };
                if !extra.trim().is_empty() {
                    line.push_str(": ");
                    line.push_str(extra.trim());
                }
                lines.push(line);
            }
            Err(e) => sys::log(&format!("mcp: {} skipped this turn: {e}", cfg.name)),
        }
    }
    let prompt = if lines.is_empty() {
        String::new()
    } else {
        format!("\n\nConnected programs (MCP). Their tools run inside other programs on your user's PC, not in the workspace:\n{}", lines.join("\n"))
    };
    Offer { schemas, prompt }
}

fn cfg_for(st: &Value, server: &str) -> Option<ServerCfg> {
    configured(st).into_iter().find(|c| c.id == server)
}

/// The tool's description as the server gave it, from the cached list (no network).
fn cached_tool(server: &str, tool: &str) -> Option<Value> {
    let s = REGISTRY.lock().unwrap().sessions.get(server)?.clone();
    let s = s.lock().unwrap();
    s.tools.iter().find(|t| t["name"].as_str().map(|n| tool_name(server, n) == tool_name(server, tool)).unwrap_or(false)).cloned()
}

/// The approval policy when the user hasn't set one: read-only tools run, the rest ask.
pub fn default_policy(name: &str) -> &'static str {
    let Some((server, tool)) = split(name) else { return "ask" };
    let st = crate::settings::load();
    if let Some(cfg) = cfg_for(&st, server) {
        if cfg.read_only.iter().any(|r| r == tool) {
            return "allow";
        }
    }
    let ro = cached_tool(server, tool).is_some_and(|t| t["annotations"]["readOnlyHint"].as_bool() == Some(true) && t["annotations"]["destructiveHint"].as_bool() != Some(true));
    if ro { "allow" } else { "ask" }
}

/// What the approval card shows: (summary, detail, scope key, refusal).
pub fn gate(name: &str, args: &Value, st: &Value) -> Result<(String, String, String, String), String> {
    let (server, tool) = split(name).ok_or_else(|| format!("There's no tool called {name}."))?;
    let cfg = cfg_for(st, server).ok_or_else(|| format!("The MCP server '{server}' isn't connected (Settings -> Connections)."))?;
    let pretty = serde_json::to_string_pretty(args).unwrap_or_default();
    // never send a key or a secret memory off this PC
    let mut refuse = String::new();
    if !is_loopback(&cfg.url) {
        let flat = args.to_string();
        if !matches!(guard::check(&flat), Ok(clean) if clean == flat) {
            refuse = "Refused: those arguments contain something secret (a key or a secret memory), so they weren't sent.".into();
        }
    }
    // a dispatcher (like Unreal's call_tool) names the real tool in its arguments: show it, and scope "always" to it
    let inner = ["tool_name", "name"].iter().find_map(|k| args[*k].as_str()).unwrap_or("");
    let set = ["toolset_name", "toolset"].iter().find_map(|k| args[*k].as_str()).unwrap_or("");
    let route = cached_tool(server, tool).map(|t| t["_route"].clone()).filter(|r| r.is_object());
    let target = match (set, inner) {
        _ if route.is_some() => {
            let r = route.as_ref().unwrap();
            format!("{}.{}", r["toolset"].as_str().unwrap_or(""), r["tool"].as_str().unwrap_or(""))
        }
        ("", "") => String::new(),
        ("", t) => t.to_string(),
        (s, t) => format!("{s}.{t}"),
    };
    let summary = if target.is_empty() { format!("{}: {tool}", cfg.name) } else { format!("{}: {tool} {target}", cfg.name) };
    let detail = format!("Runs {tool} in {} ({}) with:\n{pretty}", cfg.name, cfg.url);
    Ok((summary, detail, target, refuse))
}

/// Run one tool. Ok(text) or Err(text): both go back to the model. Pictures are saved and returned for the agent
/// to show (ids as the screenshot tool gives them).
pub fn call(name: &str, args: &Value, st: &Value) -> Result<(String, Vec<Value>), String> {
    let (server, tool) = split(name).ok_or_else(|| format!("There's no tool called {name}."))?;
    let cfg = cfg_for(st, server).ok_or_else(|| format!("The MCP server '{server}' isn't connected."))?;
    // the model sees sanitised names: call the server by the name it gave
    let cached = cached_tool(server, tool);
    let real = cached.as_ref().and_then(|t| t["name"].as_str().map(String::from)).unwrap_or_else(|| tool.to_string());
    // a promoted tool runs through the server's dispatcher
    let request = match cached.as_ref().map(|t| &t["_route"]).filter(|r| r.is_object()) {
        Some(r) => json!({"name": "call_tool", "arguments": {"toolset_name": r["toolset"], "tool_name": r["tool"], "arguments": args}}),
        None => json!({"name": real, "arguments": args}),
    };
    events::emit("step", json!({"proc": "mcp", "server": cfg.name}));
    let r = with_session(&cfg, false, |s| s.rpc("tools/call", request.clone(), true)).map_err(|e| match e {
        McpError::Unreachable(why) => format!("{} isn't reachable ({why}). Is the program running with its MCP server started?", cfg.name),
        other => format!("{}: {other}", cfg.name),
    })?;
    let (text, images) = render(&r, &cfg.name);
    if r["isError"].as_bool() == Some(true) { Err(text) } else { Ok((text, images)) }
}

/// Unreal answers {"returnValue": x}: a string comes back as plain text (real line breaks), a list of strings as lines,
/// anything else as indented JSON.
fn unwrap_return(text: &str) -> String {
    if !text.trim_start().starts_with("{\"returnValue\"") {
        return text.to_string();
    }
    match serde_json::from_str::<Value>(text.trim()) {
        Ok(Value::Object(m)) if m.len() == 1 => match &m["returnValue"] {
            Value::String(s) => s.clone(),
            Value::Null => "(done)".into(),
            Value::Array(a) if a.is_empty() => "(an empty list)".into(),
            Value::Array(a) if a.iter().all(|x| x.is_string()) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n"),
            v => serde_json::to_string_pretty(v).unwrap_or_default(),
        },
        _ => text.to_string(),
    }
}

/// A tools/call result as text for the model; images are saved as screenshots.
fn render(r: &Value, server: &str) -> (String, Vec<Value>) {
    let mut parts: Vec<String> = vec![];
    let mut images = vec![];
    for c in r["content"].as_array().into_iter().flatten() {
        match c["type"].as_str().unwrap_or("") {
            "text" => parts.push(unwrap_return(c["text"].as_str().unwrap_or(""))),
            "image" => {
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD.decode(c["data"].as_str().unwrap_or("")).unwrap_or_default();
                match crate::shots::save_image(&data) {
                    Some(id) => {
                        images.push(json!({"id": id, "label": format!("picture from {server}")}));
                        parts.push("(a picture, shown after the results)".into());
                    }
                    None => parts.push("(a picture that couldn't be read)".into()),
                }
            }
            "resource" => {
                let res = &c["resource"];
                let body = res["text"].as_str().map(String::from).unwrap_or_else(|| "(binary content)".into());
                parts.push(format!("[{}]\n{body}", res["uri"].as_str().unwrap_or("resource")));
            }
            "resource_link" => parts.push(format!("(link: {} {})", c["name"].as_str().unwrap_or(""), c["uri"].as_str().unwrap_or(""))),
            "audio" => parts.push("(audio, which can't be played here)".into()),
            _ => {}
        }
    }
    if parts.is_empty() {
        if let Some(sc) = r.get("structuredContent") {
            parts.push(serde_json::to_string_pretty(sc).unwrap_or_default());
        }
    }
    let text = parts.join("\n");
    let text = if text.trim().is_empty() { "(no output)".to_string() } else { text };
    let n = text.chars().count();
    let text = if n > MAX_RESULT { format!("{}\n... ({} more characters cut)", text.chars().take(MAX_RESULT).collect::<String>(), n - MAX_RESULT) } else { text };
    (text, images)
}

// ---------------------------------------------------------------- settings page

/// Connect to every enabled server now and report what each offers (Settings -> Connections, Test).
pub fn status(st: &Value) -> Value {
    let list: Vec<Value> = configured(st)
        .iter()
        .map(|cfg| match tools_of(cfg, true) {
            Ok((tools, instructions)) => json!({
                "id": cfg.id, "ok": true, "instructions": instructions,
                "tools": tools.iter().map(|t| {
                    let name = t["name"].as_str().unwrap_or("");
                    let full = tool_name(&cfg.id, name);
                    json!({"name": name, "full": full, "description": t["description"].as_str().unwrap_or("").chars().take(200).collect::<String>(),
                           "default": default_policy(&full)})
                }).collect::<Vec<_>>()
            }),
            Err(e) => json!({"id": cfg.id, "ok": false, "error": e.to_string()}),
        })
        .collect();
    json!({"servers": list, "presets": presets()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        let n = tool_name("unreal", "call_tool");
        assert_eq!(n, "mcp__unreal__call_tool");
        assert_eq!(split(&n), Some(("unreal", "call_tool")));
        assert!(tool_name("x", &"a".repeat(100)).len() <= 64);
        assert_eq!(tool_name("s", "get.file"), "mcp__s__get_file");
        assert_eq!(clean_id("Unreal Engine!"), "unreal_engine");
    }

    #[test]
    fn only_loopback_may_use_plain_http() {
        let ok = json!({"mcp": {"servers": [{"id": "unreal", "url": "http://127.0.0.1:8000/mcp"}, {"id": "far", "url": "https://example.com/mcp"}]}});
        assert!(validate(&ok).is_ok());
        let bad = json!({"mcp": {"servers": [{"id": "far", "url": "http://example.com/mcp"}]}});
        assert!(validate(&bad).is_err());
        let dup = json!({"mcp": {"servers": [{"id": "a", "url": "http://localhost:1/"}, {"id": "a", "url": "http://localhost:2/"}]}});
        assert!(validate(&dup).is_err());
        let stdio = json!({"mcp": {"servers": [{"id": "a", "transport": "stdio"}]}});
        assert!(validate(&stdio).is_err());
    }

    #[test]
    fn event_streams_find_the_answer() {
        let id = json!(3);
        assert!(sse_message(r#"{"jsonrpc":"2.0","method":"notifications/progress"}"#, &id).is_none());
        assert_eq!(sse_message(r#"{"jsonrpc":"2.0","id":3,"result":{"x":1}}"#, &id).unwrap()["result"]["x"], 1);
        assert!(sse_message(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#, &id).is_none());
    }

    #[test]
    fn results_become_text() {
        let (t, imgs) = render(&json!({"content": [{"type": "text", "text": "hello"}, {"type": "text", "text": "world"}]}), "X");
        assert_eq!(t, "hello\nworld");
        assert!(imgs.is_empty());
        let (t, _) = render(&json!({"content": [], "structuredContent": {"a": 1}}), "X");
        assert!(t.contains("\"a\": 1"));
        let (t, _) = render(&json!({}), "X");
        assert_eq!(t, "(no output)");
    }

    /// A small fake of Unreal's editor server: answers initialize, tools/list and tools/call, the call as an event
    /// stream with a progress message first, and checks the session header comes back.
    fn fake_server() -> (String, std::thread::JoinHandle<Vec<String>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let h = std::thread::spawn(move || {
            let mut seen = vec![];
            for _ in 0..4 {
                let Ok(mut req) = server.recv() else { break };
                let mut body = String::new();
                req.as_reader().read_to_string(&mut body).unwrap();
                let m: Value = serde_json::from_str(&body).unwrap();
                let method = m["method"].as_str().unwrap_or("").to_string();
                let session = req.headers().iter().find(|h| h.field.equiv("Mcp-Session-Id")).map(|h| h.value.to_string()).unwrap_or_default();
                seen.push(format!("{method}|{session}"));
                let json_h = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
                let resp = match method.as_str() {
                    "initialize" => tiny_http::Response::from_string(json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": PROTOCOL, "capabilities": {"tools": {}}, "serverInfo": {"name": "fake-unreal"}, "instructions": "Use list_toolsets first."}}).to_string())
                        .with_header(json_h)
                        .with_header(tiny_http::Header::from_bytes("Mcp-Session-Id", "s-1").unwrap()),
                    "notifications/initialized" => tiny_http::Response::from_string("").with_status_code(202),
                    "tools/list" => tiny_http::Response::from_string(json!({"jsonrpc": "2.0", "id": m["id"], "result": {"tools": [
                        {"name": "list_toolsets", "description": "List toolsets", "inputSchema": {"type": "object", "properties": {}}},
                        {"name": "call_tool", "description": "Call a tool", "inputSchema": {"type": "object", "properties": {"toolset_name": {"type": "string"}, "tool_name": {"type": "string"}, "arguments": {"type": "object"}}}}
                    ]}}).to_string()).with_header(json_h),
                    "tools/call" => {
                        let stream = format!(
                            "event: message\ndata: {}\n\nevent: message\ndata: {}\n\n",
                            json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progress": 1}}),
                            json!({"jsonrpc": "2.0", "id": m["id"], "result": {"content": [{"type": "text", "text": format!("ran {}", m["params"]["arguments"]["tool_name"].as_str().unwrap_or(""))}]}})
                        );
                        tiny_http::Response::from_string(stream).with_header(tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap())
                    }
                    _ => tiny_http::Response::from_string("").with_status_code(400),
                };
                req.respond(resp).unwrap();
            }
            seen
        });
        (format!("http://127.0.0.1:{port}/mcp"), h)
    }

    #[test]
    fn talks_to_a_fake_unreal() {
        let (url, h) = fake_server();
        let st = json!({"mcp": {"servers": [{"id": "fakeunreal", "name": "Fake Unreal", "url": url, "enabled": true, "read_only": ["list_toolsets"]}]}});
        let offer = offer(&st);
        let names: Vec<&str> = offer.schemas.iter().map(|s| s["function"]["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["mcp__fakeunreal__list_toolsets", "mcp__fakeunreal__call_tool"]);
        assert!(offer.prompt.contains("Fake Unreal"));
        assert!(offer.prompt.contains("Use list_toolsets first."));
        let args = json!({"toolset_name": "LevelTools", "tool_name": "spawn_actor", "arguments": {}});
        let (summary, _, key, refuse) = gate("mcp__fakeunreal__call_tool", &args, &st).unwrap();
        assert_eq!(summary, "Fake Unreal: call_tool LevelTools.spawn_actor");
        assert_eq!(key, "LevelTools.spawn_actor");
        assert!(refuse.is_empty());
        let (text, _) = call("mcp__fakeunreal__call_tool", &args, &st).unwrap();
        assert_eq!(text, "ran spawn_actor");
        let seen = h.join().unwrap();
        assert_eq!(seen, vec!["initialize|", "notifications/initialized|s-1", "tools/list|s-1", "tools/call|s-1"]);
        forget("fakeunreal");
    }

    #[test]
    fn return_values_are_unwrapped() {
        assert_eq!(unwrap_return(r#"{"returnValue":"line 1\nline 2"}"#), "line 1\nline 2");
        assert_eq!(unwrap_return(r#"{"returnValue":["a","b"]}"#), "a\nb");
        assert_eq!(unwrap_return(r#"{"returnValue":null}"#), "(done)");
        assert_eq!(unwrap_return(r#"{"returnValue":[]}"#), "(an empty list)");
        assert!(unwrap_return(r#"{"returnValue":{"dsl":"x","revision":"r1"}}"#).contains("\"revision\": \"r1\""));
        // anything else is left alone
        assert_eq!(unwrap_return(r#"{"returnValue":1,"other":2}"#), r#"{"returnValue":1,"other":2}"#);
        assert_eq!(unwrap_return("plain text"), "plain text");
    }

    #[test]
    fn toolsets_become_direct_tools() {
        let d = json!({"toolsets": {"quick_tools.QuickTools": {"tools": [
            {"name": "quick_tools.QuickTools.read_graph", "description": "Shows logic.", "annotations": {"accessMode": "read"},
             "inputSchema": {"type": "object", "properties": {"blueprint": {"type": "string"}}, "required": ["blueprint"]}},
            {"name": "quick_tools.QuickTools.add_variable", "description": "Adds.", "annotations": {"accessMode": "write"},
             "inputSchema": {"type": "object", "properties": {}}}]}}});
        let t = promoted_tools(&d);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0]["name"], "QuickTools_read_graph");
        assert_eq!(t[0]["inputSchema"]["required"][0], "blueprint");
        assert_eq!(t[0]["annotations"]["readOnlyHint"], true);
        assert_eq!(t[1]["annotations"]["readOnlyHint"], false);
        assert_eq!(t[0]["_route"], json!({"toolset": "quick_tools.QuickTools", "tool": "read_graph"}));
        assert!(promoted_tools(&Value::Null).is_empty());
    }

    #[test]
    fn unreal_connections_promote_by_default() {
        let st = json!({"mcp": {"servers": [{"id": "unreal", "url": "http://127.0.0.1:8000/mcp", "enabled": true},
                                            {"id": "other", "url": "http://127.0.0.1:8001/mcp", "enabled": true},
                                            {"id": "u2", "url": "http://127.0.0.1:8002/mcp", "enabled": true, "promote": []}]}});
        let c = configured(&st);
        assert_eq!(c[0].promote, DEFAULT_PROMOTE.to_vec());
        assert!(c[1].promote.is_empty());
        assert!(c[2].promote.is_empty());
    }

    /// A fake editor with describe_toolsets: a promoted tool is offered with its own schema, and calling it sends
    /// call_tool with the toolset, the tool and the arguments.
    #[test]
    fn promoted_tools_go_through_call_tool() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let h = std::thread::spawn(move || {
            let mut calls = vec![];
            for _ in 0..5 {
                let Ok(mut req) = server.recv() else { break };
                let mut body = String::new();
                req.as_reader().read_to_string(&mut body).unwrap();
                let m: Value = serde_json::from_str(&body).unwrap();
                let jh = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
                let result = match m["method"].as_str().unwrap_or("") {
                    "initialize" => json!({"protocolVersion": PROTOCOL, "capabilities": {"tools": {}}}),
                    "notifications/initialized" => {
                        req.respond(tiny_http::Response::from_string("").with_status_code(202)).unwrap();
                        continue;
                    }
                    "tools/list" => json!({"tools": [
                        {"name": "call_tool", "inputSchema": {"type": "object"}},
                        {"name": "describe_toolsets", "inputSchema": {"type": "object"}}]}),
                    _ => {
                        let p = &m["params"];
                        calls.push(p.clone());
                        let text = if p["name"] == "describe_toolsets" {
                            json!({"toolsets": {"quick_tools.QuickTools": {"tools": [{"name": "quick_tools.QuickTools.read_graph",
                                "description": "Shows logic.", "annotations": {"accessMode": "read"},
                                "inputSchema": {"type": "object", "properties": {"blueprint": {"type": "string"}, "name": {"type": "string"}}}}]}}})
                            .to_string()
                        } else {
                            json!({"returnValue": "event Tick():\n    Jump()"}).to_string()
                        };
                        json!({"content": [{"type": "text", "text": text}]})
                    }
                };
                req.respond(tiny_http::Response::from_string(json!({"jsonrpc": "2.0", "id": m["id"], "result": result}).to_string()).with_header(jh)).unwrap();
            }
            calls
        });
        let url = format!("http://127.0.0.1:{port}/mcp");
        let st = json!({"mcp": {"servers": [{"id": "fakeue", "url": url, "enabled": true, "promote": ["quick_tools.QuickTools"]}]}});
        let o = offer(&st);
        let direct = o.schemas.iter().find(|s| s["function"]["name"] == "mcp__fakeue__QuickTools_read_graph").expect("offered directly");
        assert_eq!(direct["function"]["parameters"]["properties"]["blueprint"]["type"], "string");
        assert_eq!(default_policy("mcp__fakeue__QuickTools_read_graph"), "allow");
        let args = json!({"blueprint": "BP_Player", "name": "Tick"});
        let (summary, _, key, _) = gate("mcp__fakeue__QuickTools_read_graph", &args, &st).unwrap();
        assert_eq!(key, "quick_tools.QuickTools.read_graph");
        assert!(summary.contains("quick_tools.QuickTools.read_graph"), "{summary}");
        let (text, _) = call("mcp__fakeue__QuickTools_read_graph", &args, &st).unwrap();
        assert_eq!(text, "event Tick():\n    Jump()");
        let calls = h.join().unwrap();
        assert_eq!(calls[1], json!({"name": "call_tool", "arguments": {"toolset_name": "quick_tools.QuickTools", "tool_name": "read_graph", "arguments": args}}));
        forget("fakeue");
    }

    /// Against a real Unreal editor with its MCP server on port 8000: `cargo test real_unreal -- --ignored`.
    /// Read-only (lists toolsets).
    #[test]
    #[ignore]
    fn real_unreal() {
        let st = json!({"mcp": {"servers": [{"id": "unreal", "name": "Unreal Engine", "url": "http://127.0.0.1:8000/mcp", "enabled": true}]}});
        let o = offer(&st);
        assert!(o.schemas.iter().any(|s| s["function"]["name"] == "mcp__unreal__call_tool"), "{:?}", o.schemas);
        let (text, _) = call("mcp__unreal__list_toolsets", &json!({}), &st).unwrap();
        println!("{}", text.chars().take(1500).collect::<String>());
        assert!(!text.trim().is_empty());
        // the QuickTools toolset, when the project has it, is offered directly
        if o.schemas.iter().any(|s| s["function"]["name"] == "mcp__unreal__QuickTools_read_graph") {
            let (text, _) = call("mcp__unreal__QuickTools_find_assets", &json!({"name": "BP_Player"}), &st).unwrap();
            println!("{text}");
            assert!(text.contains("BP_Player"));
        }
    }

    #[test]
    fn a_closed_program_is_skipped() {
        // nothing listens on port 9 of loopback
        let st = json!({"mcp": {"servers": [{"id": "gone", "url": "http://127.0.0.1:9/mcp", "enabled": true}]}});
        let o = offer(&st);
        assert!(o.schemas.is_empty());
        assert!(o.prompt.is_empty());
        let e = call("mcp__gone__x", &json!({}), &st).unwrap_err();
        assert!(e.contains("isn't reachable"), "{e}");
    }
}
