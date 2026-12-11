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

/// Unreal tools offered as ordinary tools (mcp__unreal__QuickTools_read_graph...) instead of only through call_tool: whole
/// toolsets, or single tools ("Toolset.Tool") where the toolset is large. About 8k tokens of schemas in all.
pub const DEFAULT_PROMOTE: &[&str] = &[
    "quick_tools.QuickTools",
    "quick_engine.QuickEngine",
    "BlueprintToolsets.BlueprintDslToolset.Read",
    "BlueprintToolsets.BlueprintDslToolset.Edit",
    "BlueprintToolsets.BlueprintDslToolset.Write",
    "BlueprintToolsets.BlueprintDslToolset.Docs",
    "editor_toolset.toolsets.python_scripting.PythonScriptingTools.execute_python",
    "editor_toolset.toolsets.python_scripting.PythonScriptingTools.search_symbols",
    "editor_toolset.toolsets.python_scripting.PythonScriptingTools.get_symbol",
    "EditorToolset.ObjectToolset.GetProperties",
    "EditorToolset.ObjectToolset.SetProperties",
    "EditorToolset.ObjectToolset.ListProperties",
    "EditorToolset.AssetToolset.Duplicate",
    "EditorToolset.AssetToolset.Move",
    "EditorToolset.AssetToolset.CreateFolder",
    "EditorToolset.AssetToolset.SaveAsset",
    "ConsoleToolset.LogsToolset.GetLogEntries",
    "ConsoleToolset.ConsoleToolset.RunConsoleCommand",
];

/// Tools an Unreal connection runs without asking, on top of what the editor marks read-only.
const UNREAL_READ_ONLY: &[&str] = &[
    "list_toolsets", "describe_toolsets", "describe_tools", "BlueprintDslToolset_Read", "BlueprintDslToolset_Docs",
    "BlueprintDslToolset_Schema", "BlueprintDslToolset_Diff", "PythonScriptingTools_read_me",
];

const UNREAL_HINT: &str = "Unreal Engine editor tools. Use the direct tools; each takes its own arguments:
  - QuickTools_*: Blueprints and assets by plain name (BP_Player). blueprint_overview and read_graph explain a Blueprint as \
readable text; search_blueprints finds where something is used; find_assets, create_blueprint, create_asset (also input \
actions and mapping contexts), add_component, add_variable, compile_blueprint; map_input binds keys; get_properties and \
set_properties read and change a Blueprint's defaults, one of its components (\"BP_Player.CameraBoom\") or any asset.
  - QuickEngine_*: C++, playing, levels and pictures. cpp_class outlines any C++ class, engine or project (header, \
UPROPERTYs, UFUNCTIONs, real signatures); find_cpp searches code; compile_cpp compiles with Live Coding and lists errors; \
after new classes or header changes use rebuild_editor (the editor closes, builds and reopens: wait, then last_build); \
create_cpp_class starts a class. play runs the game with input (\"IA_Jump\", \"W for 2\") and reports position, log \
errors and a picture; stop_play ends it. level_actors, inspect_actor, edit_actor, place_actor, remove_actor and \
open_level work on the level. look shows an actor, asset, the viewport or the game; run_tests and check_blueprints \
verify. Check your work with play or look instead of assuming it worked.
  - BlueprintDslToolset_Read / Edit / Write change graph logic: Read first, Edit with the revision Read gave (Docs explains the format).
  - PythonScriptingTools_execute_python runs editor Python: pass the code as a plain string, the last expression is the result. \
search_symbols and get_symbol look up the unreal Python API before you guess at it.
  - ObjectToolset_GetProperties / SetProperties / ListProperties: the same by full object path, also for actors in a level.
  - AssetToolset_Duplicate / Move / CreateFolder / SaveAsset; LogsToolset_GetLogEntries (the editor's log: look here when \
something fails); ConsoleToolset_RunConsoleCommand.
For anything else: list_toolsets, describe_tools, then call_tool(toolset_name, tool_name, arguments); a wrong name is answered \
with the right ones. Read each result: a failed edit doesn't always raise an error. To close the editor use \
EditorAppToolset.ExitEditor, never keystrokes. Editor changes can't always be undone, so ask your user to save before big changes.";

/// Ready-made entries the settings page can add with one click.
pub fn presets() -> Value {
    json!([{
        "id": "unreal",
        "name": "Unreal Engine",
        "transport": "http",
        "url": "http://127.0.0.1:8000/mcp",
        "enabled": true,
        // read_only, promote and hint for an Unreal connection are built in (configured()), so they improve with updates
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
        let unreal = id == "unreal";
        let promote = match e["promote"].as_array() {
            Some(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            None if unreal => DEFAULT_PROMOTE.iter().map(|s| s.to_string()).collect(),
            None => vec![],
        };
        let mut read_only: Vec<String> = e["read_only"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if unreal {
            read_only.extend(UNREAL_READ_ONLY.iter().map(|s| s.to_string()).filter(|s| !read_only.contains(s)).collect::<Vec<_>>());
        }
        let hint = match e["hint"].as_str().unwrap_or("").trim() {
            "" if unreal => UNREAL_HINT.to_string(),
            h => h.to_string(),
        };
        out.push(ServerCfg {
            name: e["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(&id).to_string(),
            id,
            transport: e["transport"].as_str().unwrap_or("http").to_string(),
            url: e["url"].as_str().unwrap_or("").trim().to_string(),
            read_only,
            hint,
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
    /// A dispatcher server's toolset names (list_toolsets), asked once per tools refresh.
    toolsets: Vec<String>,
    /// Toolset -> its tools with schemas (describe_toolsets), asked when first needed.
    described: HashMap<String, Vec<Value>>,
}

/// The text parts of a tools/call result, joined.
fn text_of(r: &Value) -> String {
    r["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect()
}

/// Toolset names from list_toolsets ("- Name: what it does" lines).
fn parse_toolsets(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("- ")?.split_once(':').map(|(n, _)| n.trim()))
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.'))
        .map(String::from)
        .collect()
}

impl Session {
    fn has_dispatcher(&self) -> bool {
        let has = |n: &str| self.tools.iter().any(|t| t["name"] == n);
        has("call_tool") && has("describe_toolsets")
    }

    fn toolset_names(&mut self) -> Result<Vec<String>, McpError> {
        if self.toolsets.is_empty() && self.tools.iter().any(|t| t["name"] == "list_toolsets") {
            let r = self.rpc("tools/call", json!({"name": "list_toolsets", "arguments": {}}), false)?;
            self.toolsets = parse_toolsets(&text_of(&r));
        }
        Ok(self.toolsets.clone())
    }

    /// The tools of these toolsets, with schemas; asked of the server only for toolsets not described yet.
    fn describe(&mut self, toolsets: &[String]) -> Result<(), McpError> {
        let missing: Vec<&String> = toolsets.iter().filter(|t| !self.described.contains_key(*t)).collect();
        if missing.is_empty() {
            return Ok(());
        }
        let r = self.rpc("tools/call", json!({"name": "describe_toolsets", "arguments": {"toolset_names": missing, "include_schemas": true}}), false)?;
        let v: Value = serde_json::from_str(&text_of(&r)).unwrap_or(Value::Null);
        for (name, ts) in v["toolsets"].as_object().into_iter().flatten() {
            self.described.insert(name.clone(), ts["tools"].as_array().cloned().unwrap_or_default());
        }
        for t in missing {
            self.described.entry(t.clone()).or_default();
        }
        Ok(())
    }

    /// What a call really runs: for call_tool (named any way) or a promoted tool, the resolved toolset and tool, the
    /// arguments put right, and the tool's own description. None for an ordinary tool.
    fn prepare(&mut self, tool: &str, args: &Value) -> Result<Option<Prepared>, McpError> {
        if !self.has_dispatcher() {
            return Ok(None);
        }
        let route = self.tools.iter().find(|t| t["name"] == tool).map(|t| t["_route"].clone()).filter(|r| r.is_object());
        let (toolset, name, inner) = if let Some(r) = route {
            (r["toolset"].as_str().unwrap_or("").to_string(), r["tool"].as_str().unwrap_or("").to_string(), args.clone())
        } else if tool == "call_tool" {
            let (set, name, inner) = dispatch_parts(args);
            let known = self.toolset_names()?;
            let described: Vec<(String, Vec<Value>)> = self.described.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            match resolve(&set, &name, &known, &described) {
                Some((s, t)) => (s, t, inner),
                None if set.is_empty() && !name.contains('.') => return Ok(None), // a top-level tool
                None => {
                    return Ok(Some(Prepared::problem(format!(
                        "There's no toolset matching '{}'. Use list_toolsets to see the names (like BlueprintToolsets.BlueprintDslToolset), \
then pass toolset_name and tool_name separately.",
                        if set.is_empty() { name } else { format!("{set}.{name}") }
                    ))));
                }
            }
        } else {
            return Ok(None);
        };
        self.describe(std::slice::from_ref(&toolset))?;
        let tools = self.described.get(&toolset).cloned().unwrap_or_default();
        let short = |t: &Value| t["name"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("").to_string();
        let found = tools.iter().find(|t| short(t) == name).or_else(|| tools.iter().find(|t| short(t).eq_ignore_ascii_case(&name)));
        let Some(spec) = found.cloned() else {
            if tools.is_empty() {
                // the server didn't describe it: send it as it is and let the server answer
                return Ok(Some(Prepared { toolset, tool: name, args: inner, spec: Value::Null, problem: None }));
            }
            let list: Vec<String> = tools.iter().map(signature).collect();
            return Ok(Some(Prepared::problem(format!("{toolset} has no tool '{name}'. Its tools:\n{}", list.join("\n")))));
        };
        let tool = short(&spec);
        let args = fix_args(inner, &spec["inputSchema"]);
        Ok(Some(Prepared { toolset, tool, args, spec, problem: None }))
    }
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
        if toolsets.is_empty() || !self.has_dispatcher() {
            return Ok(vec![]);
        }
        // an entry is a whole toolset, or one tool of it ("Toolset.Tool")
        let known = self.toolset_names()?;
        let mut wanted: Vec<(String, Option<String>)> = vec![];
        for e in toolsets {
            match e.rsplit_once('.') {
                Some((set, tool)) if !known.contains(e) && known.iter().any(|k| k == set) => {
                    wanted.push((set.to_string(), Some(tool.to_string())))
                }
                _ => wanted.push((e.clone(), None)),
            }
        }
        let sets: Vec<String> = wanted.iter().map(|(s, _)| s.clone()).fold(vec![], |mut a, s| {
            if !a.contains(&s) {
                a.push(s)
            }
            a
        });
        self.describe(&sets)?;
        let mut d = serde_json::Map::new();
        for set in &sets {
            let all = self.described.get(set).cloned().unwrap_or_default();
            let whole = wanted.iter().any(|(s, t)| s == set && t.is_none());
            let tools: Vec<Value> = all
                .into_iter()
                .filter(|t| {
                    whole || {
                        let n = t["name"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("").to_string();
                        wanted.iter().any(|(s, w)| s == set && w.as_deref() == Some(n.as_str()))
                    }
                })
                .collect();
            d.insert(set.clone(), json!({"tools": tools}));
        }
        Ok(promoted_tools(&json!({"toolsets": d})))
    }
}

/// A dispatched call made ready: the toolset and tool it really names, its arguments put right, the tool's own
/// description (Null when the server didn't give one), or why it can't run.
#[derive(Debug)]
struct Prepared {
    toolset: String,
    tool: String,
    args: Value,
    spec: Value,
    problem: Option<String>,
}

impl Prepared {
    fn problem(p: String) -> Self {
        Prepared { toolset: String::new(), tool: String::new(), args: Value::Null, spec: Value::Null, problem: Some(p) }
    }
    fn key(&self) -> String {
        format!("{}.{}", self.toolset, self.tool)
    }
}

/// (toolset, tool, arguments) as the model gave them to call_tool, forgiving the usual slips: other key names,
/// the arguments as a JSON string, or the tool's arguments put next to tool_name instead of inside "arguments".
fn dispatch_parts(args: &Value) -> (String, String, Value) {
    let pick = |keys: &[&str]| keys.iter().find_map(|k| args[*k].as_str()).unwrap_or("").trim().to_string();
    let set = pick(&["toolset_name", "toolset"]);
    let name = pick(&["tool_name", "tool", "name"]);
    let mut inner = match &args["arguments"] {
        Value::String(s) => serde_json::from_str(s).unwrap_or(json!({})),
        Value::Object(_) => args["arguments"].clone(),
        _ => json!({}),
    };
    if let (Some(obj), Some(outer)) = (inner.as_object_mut(), args.as_object()) {
        for (k, v) in outer {
            if !matches!(k.as_str(), "toolset_name" | "toolset" | "tool_name" | "tool" | "name" | "arguments") && !obj.contains_key(k) {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
    (set, name, inner)
}

/// The (toolset, tool) a call_tool names, however it was written: toolset_name + tool_name, "Toolset.Tool" in
/// tool_name, a toolset's short name (BlueprintDslToolset), the toolset repeated in both, or a bare tool name that only
/// one described toolset has.
fn resolve(set: &str, name: &str, known: &[String], described: &[(String, Vec<Value>)]) -> Option<(String, String)> {
    let joined = format!("{set}.{name}");
    let segs: Vec<&str> = joined.split('.').map(str::trim).filter(|s| !s.is_empty()).collect();
    let (&tool, rest) = segs.split_last()?;
    if rest.is_empty() {
        // a bare tool name: fine if exactly one described toolset has it
        let has: Vec<&String> = described
            .iter()
            .filter(|(_, tools)| tools.iter().any(|t| t["name"].as_str().is_some_and(|n| n.rsplit('.').next() == Some(tool))))
            .map(|(k, _)| k)
            .collect();
        return (has.len() == 1).then(|| (has[0].clone(), tool.to_string()));
    }
    // the toolset is the longest known name whose segments end right before the tool
    let before = rest.join(".");
    let mut best: Option<&String> = None;
    for k in known {
        let fits = before == *k || before.ends_with(&format!(".{k}")) || k.ends_with(&format!(".{before}")) || k.rsplit('.').next() == rest.last().copied();
        if fits && best.is_none_or(|b| matches_more(k, &before) > matches_more(b, &before)) {
            best = Some(k);
        }
    }
    best.map(|k| (k.clone(), tool.to_string()))
}

/// How well a known toolset name matches what was written: exact, then written-ends-with-it, then the rest.
fn matches_more(k: &str, written: &str) -> u8 {
    if written == k {
        3
    } else if written.ends_with(&format!(".{k}")) {
        2
    } else if k.ends_with(&format!(".{written}")) {
        1
    } else {
        0
    }
}

/// Arguments put into the shapes the tool's schema asks for: a string where an object with "content" is expected
/// (Unreal's code blocks) is wrapped, and numbers or true/false written as strings become the real thing.
fn fix_args(mut args: Value, schema: &Value) -> Value {
    let Some(obj) = args.as_object_mut() else { return args };
    for (k, v) in obj.iter_mut() {
        let p = &schema["properties"][k];
        let ty = p["type"].as_str().unwrap_or("");
        let Some(s) = v.as_str().map(str::to_string) else { continue };
        match ty {
            // an object reference given as a plain path: Unreal wants {"refPath": path}
            "object" if p["properties"]["refPath"].is_object() && !s.trim_start().starts_with('{') => {
                *v = json!({"refPath": s.trim()});
            }
            "object" if p["properties"]["content"].is_object() => {
                let mut block = json!({"content": s});
                let lang = &p["properties"]["language"];
                if lang.is_object() {
                    let l = lang["default"].as_str().or_else(|| lang["enum"][0].as_str()).unwrap_or("Python");
                    block["language"] = json!(l);
                }
                *v = block;
            }
            "number" | "integer" => {
                if let Ok(n) = s.trim().parse::<f64>() {
                    *v = if ty == "integer" && n.fract() == 0.0 { json!(n as i64) } else { json!(n) };
                }
            }
            "boolean" => match s.trim().to_ascii_lowercase().as_str() {
                "true" => *v = json!(true),
                "false" => *v = json!(false),
                _ => {}
            },
            "array" | "object" => {
                if let Ok(parsed) = serde_json::from_str::<Value>(&s) {
                    if (ty == "array" && parsed.is_array()) || (ty == "object" && parsed.is_object()) {
                        *v = parsed;
                    }
                }
            }
            _ => {}
        }
    }
    args
}

/// One line for a tool: `Toolset.Tool(name: type, optional?: type)` and the first line of what it does.
fn signature(t: &Value) -> String {
    let s = &t["inputSchema"];
    let req: Vec<&str> = s["required"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).collect();
    let params: Vec<String> = s["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, p)| {
            let ty = p["type"].as_str().unwrap_or(if p["properties"].is_object() { "object" } else { "any" });
            let ty = if ty == "object" && p["properties"]["content"].is_object() { "string (code)" } else { ty };
            format!("{k}{}: {ty}", if req.contains(&k.as_str()) { "" } else { "?" })
        })
        .collect();
    let what = t["description"].as_str().unwrap_or("").lines().next().unwrap_or("").chars().take(120).collect::<String>();
    let name = t["name"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("");
    format!("- {name}({}) {what}", params.join(", "))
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
    let mut s = Session { url: cfg.url.clone(), transport, next_id: 0, instructions: String::new(), tools: vec![], tools_at: None, toolsets: vec![], described: HashMap::new() };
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

/// A program started from a console window freezes when someone clicks in that console: it enters "Select" mode
/// (its title starts with "Select ") and every write to it waits, so an Unreal editor launched that way stops
/// answering at its next log line. Press Esc in any such Unreal console; true when one was found.
#[cfg(windows)]
fn release_frozen_consoles() -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, IsWindowVisible, PostMessageW, WM_KEYDOWN, WM_KEYUP};
    unsafe extern "system" fn each(h: HWND, found: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(h) == 0 {
                return 1;
            }
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            if title.starts_with("Select ") && title.contains("UnrealEditor") {
                PostMessageW(h, WM_KEYDOWN, 0x1B as WPARAM, 0);
                PostMessageW(h, WM_KEYUP, 0x1B as WPARAM, 0);
                *(found as *mut bool) = true;
            }
        }
        1
    }
    let mut found = false;
    unsafe { EnumWindows(Some(each), &mut found as *mut bool as LPARAM) };
    found
}

#[cfg(not(windows))]
fn release_frozen_consoles() -> bool {
    false
}

/// Run `f` on the server's session; if the session ended (the program restarted), start a new one and try once more.
fn with_session<T>(cfg: &ServerCfg, force: bool, f: impl Fn(&mut Session) -> Result<T, McpError>) -> Result<T, McpError> {
    for attempt in 0..2 {
        let s = session(cfg, force || attempt > 0)?;
        let r = f(&mut s.lock().unwrap());
        match r {
            Err(McpError::Expired) | Err(McpError::Unreachable(_)) if attempt == 0 => {
                if release_frozen_consoles() {
                    sys::log(&format!("mcp: {} didn't answer; its console was stuck in Select mode, released it", cfg.name));
                }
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
            // toolsets can change while the program runs (a plugin reloads): ask again
            s.toolsets.clear();
            s.described.clear();
            match s.promoted(&cfg.promote) {
                Ok(extra) => {
                    if !extra.is_empty() {
                        sys::log(&format!("mcp: {}: {} tools, {} of them offered directly", cfg.name, s.tools.len() + extra.len(), extra.len()));
                    }
                    s.tools.extend(extra)
                }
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
    /// Servers that are set up but didn't answer this time (the agent checks them again during a turn).
    pub missing: Vec<String>,
}

pub fn offer(st: &Value) -> Offer {
    let mut schemas = vec![];
    let mut missing = vec![];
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
            Err(e) => {
                sys::log(&format!("mcp: {} skipped this turn: {e}", cfg.name));
                missing.push(cfg.name.clone());
                // say so, or the model goes looking for tools that aren't there
                let why = if e.to_string().contains("in time") { "it is running but not answering (busy, or a dialog is open)" } else { "it isn't running or its MCP server isn't started" };
                lines.push(format!(
                    "- {}: not connected this turn ({why}), so its {PREFIX}{}__ tools are missing. They come back on their own as soon as \
it answers (it is checked again during the turn); don't try to reach it another way. Tell your user if you need it.",
                    cfg.name, cfg.id
                ));
            }
        }
    }
    let prompt = if lines.is_empty() {
        String::new()
    } else {
        format!("\n\nConnected programs (MCP). Their tools run inside other programs on your user's PC, not in the workspace:\n{}", lines.join("\n"))
    };
    Offer { schemas, prompt, missing }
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

/// The policy for one call: a dispatched call (key "Toolset.Tool", as gate gives it) runs without asking when the
/// server marks that tool read-only or the settings list it ("Toolset.Tool" or "Toolset_Tool").
pub fn default_policy_for(name: &str, key: &str) -> &'static str {
    let base = default_policy(name);
    if base == "allow" || key.is_empty() {
        return base;
    }
    let Some((server, _)) = split(name) else { return base };
    let Some((set, tool)) = key.rsplit_once('.') else { return base };
    let short = format!("{}_{tool}", set.rsplit('.').next().unwrap_or(set));
    let st = crate::settings::load();
    if cfg_for(&st, server).is_some_and(|c| c.read_only.iter().any(|r| r == key || *r == short)) {
        return "allow";
    }
    let read = REGISTRY.lock().unwrap().sessions.get(server).cloned().is_some_and(|s| {
        let s = s.lock().unwrap();
        s.described.get(set).into_iter().flatten().any(|t| t["name"].as_str().is_some_and(|n| n.rsplit('.').next() == Some(tool)) && t["annotations"]["accessMode"] == "read")
    });
    if read { "allow" } else { base }
}

/// The dispatched call behind a tool call, ready to send (resolved names, arguments put right). None for an ordinary
/// tool, or when the server can't be asked.
fn prepared(cfg: &ServerCfg, tool: &str, args: &Value) -> Option<Prepared> {
    let real = cached_tool(&cfg.id, tool).and_then(|t| t["name"].as_str().map(String::from)).unwrap_or_else(|| tool.to_string());
    with_session(cfg, false, |s| s.prepare(&real, args)).ok().flatten()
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
    let prep = prepared(&cfg, tool, args).filter(|p| p.problem.is_none());
    let target = match (set, inner) {
        _ if prep.is_some() => prep.as_ref().unwrap().key(),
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
    // call_tool and promoted tools go through the server's dispatcher, with the names resolved and the arguments put
    // right; a call that can't work is answered here with what would
    let prep = prepared(&cfg, tool, args);
    if let Some(p) = prep.as_ref().and_then(|p| p.problem.clone()) {
        return Err(p);
    }
    let request = match &prep {
        Some(p) => json!({"name": "call_tool", "arguments": {"toolset_name": p.toolset, "tool_name": p.tool, "arguments": p.args}}),
        None => match cached.as_ref().map(|t| &t["_route"]).filter(|r| r.is_object()) {
            Some(r) => json!({"name": "call_tool", "arguments": {"toolset_name": r["toolset"], "tool_name": r["tool"], "arguments": args}}),
            None => json!({"name": real, "arguments": args}),
        },
    };
    events::emit("step", json!({"proc": "mcp", "server": cfg.name}));
    let r = with_session(&cfg, false, |s| s.rpc("tools/call", request.clone(), true)).map_err(|e| match e {
        McpError::Unreachable(why) if why.contains("in time") => format!(
            "{} didn't answer in time ({why}). It is running but busy or blocked: a long task, a dialog waiting in the editor, or \
code that never finishes. Don't retry in a loop or close windows with keystrokes: ask your user what the editor shows.",
            cfg.name
        ),
        McpError::Unreachable(why) => format!("{} isn't reachable ({why}). Is the program running with its MCP server started?", cfg.name),
        other => format!("{}: {other}", cfg.name),
    })?;
    let (text, images) = render(&r, &cfg.name);
    if r["isError"].as_bool() == Some(true) {
        // say how the tool is called, so the next try doesn't need describe_tools
        let usage = prep.filter(|p| !p.spec.is_null()).map(|p| format!("\n\nHow {} is called:\n{}", p.key(), signature(&p.spec))).unwrap_or_default();
        Err(format!("{text}{usage}"))
    } else {
        Ok((text, images))
    }
}

/// Drops the placeholders Unreal leaves where a picture was taken out of a result (the picture itself comes as its own
/// content item), and empty lists left behind.
fn without_picture_refs(v: &Value) -> Option<Value> {
    match v {
        Value::String(s) if s.starts_with("urn:toolresult:") => None,
        Value::Array(a) => {
            let kept: Vec<Value> = a.iter().filter_map(without_picture_refs).collect();
            if kept.is_empty() && !a.is_empty() { None } else { Some(Value::Array(kept)) }
        }
        Value::Object(m) => Some(Value::Object(m.iter().filter_map(|(k, x)| without_picture_refs(x).map(|x| (k.clone(), x))).collect())),
        other => Some(other.clone()),
    }
}

/// Unreal answers {"returnValue": x}: a string comes back as plain text (real line breaks), a list of strings as lines,
/// a {"report": ..., "images": [...]} answer as its report, anything else as indented JSON.
fn unwrap_return(text: &str) -> String {
    if !text.trim_start().starts_with("{\"returnValue\"") {
        return text.to_string();
    }
    match serde_json::from_str::<Value>(text.trim()) {
        Ok(Value::Object(m)) if m.len() == 1 => match without_picture_refs(&m["returnValue"]).unwrap_or_else(|| json!("(a picture)")) {
            Value::Object(o) if o.get("report").is_some_and(|r| r.is_string()) && o.iter().all(|(k, v)| k == "report" || v == &json!([])) => {
                o["report"].as_str().unwrap_or_default().to_string()
            }
            v => match &v {
            Value::String(s) => s.clone(),
            Value::Null => "(done)".into(),
            Value::Array(a) if a.is_empty() => "(an empty list)".into(),
            Value::Array(a) if a.iter().all(|x| x.is_string()) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n"),
            v => serde_json::to_string_pretty(v).unwrap_or_default(),
            },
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
        // a picture report reads as its text; the picture's placeholder is dropped (the picture is its own content item)
        assert_eq!(unwrap_return(r#"{"returnValue":{"images":["urn:toolresult:quick_engine.QuickEngine.look:1:/returnValue/images/0"],"report":"A cube."}}"#), "A cube.");
        assert_eq!(unwrap_return(r#"{"returnValue":{"images":[],"report":"Playing"}}"#), "Playing");
        assert_eq!(unwrap_return(r#"{"returnValue":"urn:toolresult:EditorToolset.EditorAppToolset.CaptureAssetImage:1:/returnValue"}"#), "(a picture)");
        let mixed = unwrap_return(r#"{"returnValue":{"image":"urn:toolresult:x:/returnValue/image","width":640}}"#);
        assert!(mixed.contains("\"width\": 640") && !mixed.contains("urn:"), "{mixed}");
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
            while let Ok(Some(mut req)) = server.recv_timeout(Duration::from_secs(3)) {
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
        assert_eq!(calls.last().unwrap(), &json!({"name": "call_tool", "arguments": {"toolset_name": "quick_tools.QuickTools", "tool_name": "read_graph", "arguments": args}}), "{calls:?}");
        forget("fakeue");
    }

    fn known() -> Vec<String> {
        ["BlueprintToolsets.BlueprintDslToolset", "BlueprintToolsets.BlueprintToolset", "ConsoleToolset.ConsoleToolset", "ConsoleToolset.LogsToolset",
         "editor_toolset.toolsets.python_scripting.PythonScriptingTools", "quick_tools.QuickTools"]
            .iter().map(|s| s.to_string()).collect()
    }

    /// Every way Lumi actually wrote a call_tool name in her transcripts resolves to the same tool.
    #[test]
    fn call_tool_names_resolve_however_written() {
        let k = known();
        let dsl = Some(("BlueprintToolsets.BlueprintDslToolset".to_string(), "Read".to_string()));
        for (set, tool) in [
            ("BlueprintToolsets.BlueprintDslToolset", "Read"),
            ("BlueprintToolsets.BlueprintDslToolset", "BlueprintToolsets.BlueprintDslToolset.Read"),
            ("BlueprintToolsets.BlueprintDslToolset", "BlueprintDslToolset.Read"),
            ("BlueprintToolsets", "BlueprintDslToolset.Read"),
            ("", "BlueprintToolsets.BlueprintDslToolset.Read"),
            ("", "BlueprintDslToolset.Read"),
            ("BlueprintDslToolset", "Read"),
            ("BlueprintToolsets.BlueprintToolsets.BlueprintDslToolset", "Read"),
        ] {
            assert_eq!(resolve(set, tool, &k, &[]), dsl, "{set} + {tool}");
        }
        assert_eq!(resolve("ConsoleToolset.ConsoleToolset", "SearchConsoleCommands", &k, &[]).unwrap().0, "ConsoleToolset.ConsoleToolset");
        assert_eq!(resolve("ConsoleToolset.LogsToolset", "ConsoleToolset.LogsToolset.GetLogEntries", &k, &[]).unwrap().0, "ConsoleToolset.LogsToolset");
        let py = "editor_toolset.toolsets.python_scripting.PythonScriptingTools";
        assert_eq!(resolve(py, &format!("{py}.execute_python"), &k, &[]), Some((py.to_string(), "execute_python".to_string())));
        assert_eq!(resolve("PythonScriptingTools", "execute_python", &k, &[]).unwrap().0, py);
        // a bare name: only when one described toolset has it
        let described = vec![("quick_tools.QuickTools".to_string(), vec![json!({"name": "quick_tools.QuickTools.read_graph"})])];
        assert_eq!(resolve("", "read_graph", &k, &described), Some(("quick_tools.QuickTools".to_string(), "read_graph".to_string())));
        assert_eq!(resolve("", "Read", &k, &described), None);
        assert_eq!(resolve("NoSuchToolset", "X", &k, &[]), None);
    }

    #[test]
    fn misplaced_arguments_are_gathered() {
        let (s, t, a) = dispatch_parts(&json!({"toolset_name": "T", "tool_name": "X", "assetPath": "/Game/BP"}));
        assert_eq!((s.as_str(), t.as_str()), ("T", "X"));
        assert_eq!(a, json!({"assetPath": "/Game/BP"}));
        let (_, _, a) = dispatch_parts(&json!({"tool_name": "X", "arguments": "{\"a\": 1}"}));
        assert_eq!(a, json!({"a": 1}));
        let (_, _, a) = dispatch_parts(&json!({"tool_name": "X", "arguments": {"a": 1}, "b": 2}));
        assert_eq!(a, json!({"a": 1, "b": 2}));
    }

    #[test]
    fn arguments_take_the_schema_shape() {
        let schema = json!({"properties": {
            "script": {"type": "object", "properties": {"content": {"type": "string"}, "language": {"type": "string", "default": "Python"}}},
            "count": {"type": "integer"}, "scale": {"type": "number"}, "save": {"type": "boolean"},
            "names": {"type": "array"}, "name": {"type": "string"}}});
        let fixed = fix_args(json!({"script": "import unreal\n1", "count": "3", "scale": "0.5", "save": "False", "names": "[\"a\"]", "name": "7"}), &schema);
        assert_eq!(fixed, json!({"script": {"content": "import unreal\n1", "language": "Python"}, "count": 3, "scale": 0.5, "save": false, "names": ["a"], "name": "7"}));
        // already right: unchanged
        let ok = json!({"script": {"content": "x", "language": "Python"}, "count": 3});
        assert_eq!(fix_args(ok.clone(), &schema), ok);
    }

    #[test]
    fn signatures_read_plainly() {
        let t = json!({"name": "A.B.Read", "description": "Reads it.\nMore.", "inputSchema": {"properties": {
            "assetPath": {"type": "string"}, "scope": {"type": "string"},
            "script": {"type": "object", "properties": {"content": {}}}}, "required": ["assetPath"]}});
        assert_eq!(signature(&t), "- Read(assetPath: string, scope?: string, script?: string (code)) Reads it.");
        assert_eq!(parse_toolsets("Toolsets:\n- A.B: does a\n  more text\n- C.D: x\n- not a name: y"), vec!["A.B", "C.D"]);
    }

    /// A fake editor with the dispatcher: a call_tool written the wrong way round is resolved and its string script
    /// wrapped; a tool that doesn't exist is answered without a round trip, with the real list; a failed call comes
    /// back with how the tool is called; read-only tools need no approval.
    #[test]
    fn call_tool_is_repaired_before_sending() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let h = std::thread::spawn(move || {
            let mut calls = vec![];
            while let Ok(Some(mut req)) = server.recv_timeout(Duration::from_secs(5)) {
                let mut body = String::new();
                req.as_reader().read_to_string(&mut body).unwrap();
                let m: Value = serde_json::from_str(&body).unwrap();
                let jh = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
                let ok = |text: String, err: bool| json!({"content": [{"type": "text", "text": text}], "isError": err});
                let result = match m["method"].as_str().unwrap_or("") {
                    "initialize" => json!({"protocolVersion": PROTOCOL, "capabilities": {"tools": {}}}),
                    "notifications/initialized" => {
                        req.respond(tiny_http::Response::from_string("").with_status_code(202)).unwrap();
                        continue;
                    }
                    "tools/list" => {
                        let tools: Vec<Value> = ["call_tool", "describe_toolsets", "list_toolsets"].iter().map(|n| json!({"name": n, "inputSchema": {"type": "object"}})).collect();
                        json!({"tools": tools})
                    }
                    _ => {
                        let p = m["params"].clone();
                        calls.push(p.clone());
                        match p["name"].as_str().unwrap_or("") {
                            "list_toolsets" => ok("Toolsets:\n- editor_toolset.toolsets.python_scripting.PythonScriptingTools: Python\n- ConsoleToolset.LogsToolset: logs".into(), false),
                            "describe_toolsets" => ok(json!({"toolsets": {
                                "editor_toolset.toolsets.python_scripting.PythonScriptingTools": {"tools": [{
                                    "name": "editor_toolset.toolsets.python_scripting.PythonScriptingTools.execute_python", "description": "Runs Python.",
                                    "annotations": {"accessMode": "execute"},
                                    "inputSchema": {"type": "object", "required": ["script"], "properties": {"script": {"type": "object",
                                        "properties": {"content": {"type": "string"}, "language": {"type": "string", "default": "Python"}}}}}}]},
                                "ConsoleToolset.LogsToolset": {"tools": [{"name": "ConsoleToolset.LogsToolset.GetLogEntries", "description": "Log lines.",
                                    "annotations": {"accessMode": "read"}, "inputSchema": {"type": "object", "properties": {"count": {"type": "integer"}}}}]}}})
                            .to_string(), false),
                            _ => {
                                let a = &p["arguments"];
                                if a["tool_name"] == "GetLogEntries" { ok("bad count".into(), true) } else { ok(json!({"returnValue": a["arguments"]["script"]["content"]}).to_string(), false) }
                            }
                        }
                    }
                };
                req.respond(tiny_http::Response::from_string(json!({"jsonrpc": "2.0", "id": m["id"], "result": result}).to_string()).with_header(jh)).unwrap();
            }
            calls
        });
        let url = format!("http://127.0.0.1:{port}/mcp");
        let st = json!({"mcp": {"servers": [{"id": "fakeue2", "url": url, "enabled": true, "promote": []}]}});
        offer(&st);
        let py = "editor_toolset.toolsets.python_scripting.PythonScriptingTools";
        // the doubled name and a plain string script, as Lumi wrote them
        let args = json!({"toolset_name": py, "tool_name": format!("{py}.execute_python"), "script": "print(1)"});
        let (_, _, key, _) = gate("mcp__fakeue2__call_tool", &args, &st).unwrap();
        assert_eq!(key, format!("{py}.execute_python"));
        assert_eq!(default_policy_for("mcp__fakeue2__call_tool", &key), "ask");
        let (text, _) = call("mcp__fakeue2__call_tool", &args, &st).unwrap();
        assert_eq!(text, "print(1)");
        // read-only by the server's own marking
        assert_eq!(default_policy_for("mcp__fakeue2__call_tool", "ConsoleToolset.LogsToolset.GetLogEntries"), "allow");
        // no such tool: answered here with the real ones
        let e = call("mcp__fakeue2__call_tool", &json!({"toolset_name": "PythonScriptingTools", "tool_name": "run_python"}), &st).unwrap_err();
        assert!(e.contains("has no tool 'run_python'") && e.contains("- execute_python(script: string (code)) Runs Python."), "{e}");
        // a failed call says how it's called
        let e = call("mcp__fakeue2__call_tool", &json!({"tool_name": "LogsToolset.GetLogEntries", "arguments": {"count": "x"}}), &st).unwrap_err();
        assert!(e.starts_with("bad count") && e.contains("- GetLogEntries(count?: integer)"), "{e}");
        forget("fakeue2");
        let calls = h.join().unwrap();
        let sent = calls.iter().find(|c| c["name"] == "call_tool").unwrap();
        assert_eq!(sent["arguments"], json!({"toolset_name": py, "tool_name": "execute_python", "arguments": {"script": {"content": "print(1)", "language": "Python"}}}));
        assert_eq!(calls.iter().filter(|c| c["name"] == "describe_toolsets").count(), 1, "described once, then cached");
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
        let direct: Vec<&str> = o.schemas.iter().filter_map(|s| s["function"]["name"].as_str()).filter(|n| !n.ends_with("_toolsets") && !n.ends_with("describe_tools") && !n.ends_with("call_tool")).collect();
        let tokens: usize = o.schemas.iter().map(|s| s.to_string().len()).sum::<usize>() / 4;
        println!("\n{} direct tools, ~{tokens} tokens of schemas: {direct:?}", direct.len());
        for want in ["mcp__unreal__PythonScriptingTools_execute_python", "mcp__unreal__BlueprintDslToolset_Read", "mcp__unreal__ObjectToolset_SetProperties",
                     "mcp__unreal__LogsToolset_GetLogEntries", "mcp__unreal__AssetToolset_Duplicate", "mcp__unreal__ConsoleToolset_RunConsoleCommand"] {
            assert!(direct.contains(&want), "{want} missing");
        }
        // code as a plain string, the way a model writes it
        let (text, _) = call("mcp__unreal__PythonScriptingTools_execute_python", &json!({"script": "import unreal\n1 + 1"}), &st).unwrap();
        println!("execute_python -> {text}");
        assert!(text.contains('2'));
        // call_tool, written the ways Lumi wrote it
        let dsl = "BlueprintToolsets.BlueprintDslToolset";
        for args in [json!({"toolset_name": dsl, "tool_name": format!("{dsl}.Docs")}), json!({"toolset_name": "BlueprintDslToolset", "tool_name": "Docs"}),
                     json!({"tool_name": "BlueprintDslToolset.Docs", "arguments": "{}"})] {
            let (_, _, key, _) = gate("mcp__unreal__call_tool", &args, &st).unwrap();
            assert_eq!(key, format!("{dsl}.Docs"));
            assert_eq!(default_policy_for("mcp__unreal__call_tool", &key), "allow");
            let (text, _) = call("mcp__unreal__call_tool", &args, &st).unwrap_or_else(|e| panic!("{args}: {e}"));
            assert!(text.len() > 200, "{text}");
        }
        let e = call("mcp__unreal__call_tool", &json!({"toolset_name": dsl, "tool_name": "ReadGraph"}), &st).unwrap_err();
        println!("wrong name -> {e}");
        assert!(e.contains("- Read("));
        let (text, _) = call("mcp__unreal__call_tool", &json!({"toolset_name": "LogsToolset", "tool_name": "GetLogEntries", "maxEntries": "5"}), &st).unwrap_or_else(|e| panic!("{e}"));
        println!("logs -> {}", text.chars().take(300).collect::<String>());
        // the QuickTools toolset, when the project has it, is offered directly
        if o.schemas.iter().any(|s| s["function"]["name"] == "mcp__unreal__QuickTools_read_graph") {
            let (text, _) = call("mcp__unreal__QuickTools_find_assets", &json!({"name": "BP_Player"}), &st).unwrap();
            println!("{text}");
            assert!(text.contains("BP_Player"));
        }
        if direct.contains(&"mcp__unreal__QuickEngine_look") {
            let (text, images) = call("mcp__unreal__QuickEngine_look", &json!({"target": "Sphere"}), &st).unwrap();
            println!("look -> {text} ({} picture)", images.len());
            assert!(text.starts_with("A render of /Engine/BasicShapes/Sphere") && !text.contains("urn:"), "{text}");
            assert_eq!(images.len(), 1);
            let (text, _) = call("mcp__unreal__QuickEngine_cpp_class", &json!({"name": "ACharacter", "filter": "Jump"}), &st).unwrap();
            assert!(text.contains("virtual void Jump()"), "{text}");
        }
        forget("unreal");
    }

    #[test]
    fn a_closed_program_is_skipped() {
        // nothing listens on port 9 of loopback
        let st = json!({"mcp": {"servers": [{"id": "gone", "url": "http://127.0.0.1:9/mcp", "enabled": true}]}});
        let o = offer(&st);
        assert!(o.schemas.is_empty());
        // said plainly, so the model doesn't go looking for the missing tools
        assert!(o.prompt.contains("not connected this turn (it isn't running"), "{}", o.prompt);
        let e = call("mcp__gone__x", &json!({}), &st).unwrap_err();
        assert!(e.contains("isn't reachable"), "{e}");
    }
}
