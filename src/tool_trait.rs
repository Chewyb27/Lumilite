//! A trait for tools so they can be registered dynamically (built-in, MCP, or plugins).

use crate::tools::Ctx;
use serde_json::Value;
use std::sync::Arc;

/// Why a gate or a call refused or failed. Kept separate so the caller can say "Not done:" vs "Failed:".
#[derive(Debug)]
pub enum ToolError {
    /// The tool (or the gate) refuses: git level too low, secret in args, protected file, path escapes the workspace.
    Refused(String),
    /// Something went wrong while evaluating the gate or running the tool.
    Failed(String),
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ToolError::Refused(m) | ToolError::Failed(m) => write!(f, "{m}"),
        }
    }
}

/// What a tool can do. The agent calls `call` after the approval gate passes.
pub trait Tool: Send + Sync {
    /// The name the model sees (e.g. "read_file", "mcp__unreal__call_tool").
    fn name(&self) -> &str;

    /// JSON schema for the model (OpenAI function format).
    fn schema(&self) -> Value;

    /// The approval gate: returns (summary, detail, scope_key, dangerous, refusal).
    /// A non-empty `refusal` means the gate itself refuses (e.g. git level too low, secret in args).
    fn gate(&self, args: &Value, ctx: &Ctx) -> Result<(String, String, String, bool, String), ToolError>;

    /// Run the tool. Returns Ok(text_for_model) or Err(why). Never panics.
    fn call(&self, args: &Value, ctx: &mut Ctx) -> Result<String, ToolError>;
}

/// A boxed tool that can live in the registry.
pub type BoxedTool = Arc<dyn Tool>;

/// Global registry of all tools available this turn. Keeps insertion order so the
/// model sees the same tool order as before.
pub struct Registry {
    tools: std::collections::HashMap<String, BoxedTool>,
    order: Vec<String>,
}

impl Registry {
    pub fn new() -> Self {
        Self { tools: std::collections::HashMap::new(), order: Vec::new() }
    }

    /// Register a tool. Panics if a tool with the same name already exists.
    pub fn register(&mut self, tool: BoxedTool) {
        let name = tool.name().to_string();
        if self.tools.insert(name.clone(), tool).is_some() {
            panic!("tool '{}' registered twice", name);
        }
        self.order.push(name);
    }

    /// Get a tool by name.
    pub fn get(&self, name: &str) -> Option<&BoxedTool> {
        self.tools.get(name)
    }

    /// All tool names, in registration order.
    pub fn names(&self) -> Vec<String> {
        self.order.clone()
    }

    /// All tool schemas for the model, in registration order.
    pub fn schemas(&self) -> Vec<Value> {
        self.order.iter().filter_map(|n| self.tools.get(n)).map(|t| t.schema()).collect()
    }

    /// Iterate over tools (for the Settings page, etc.).
    #[allow(dead_code)]
    pub fn iter(&self) -> impl Iterator<Item = (&str, &BoxedTool)> {
        self.tools.iter().map(|(k, v)| (k.as_str(), v))
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

/// The global registry instance. Built-in tools register themselves at startup;
/// MCP tools are still handled separately in `tools::call` / `agent.rs`.
static REGISTRY: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();

/// Get the global registry (initialises on first call).
pub fn registry() -> &'static Registry {
    REGISTRY.get_or_init(|| {
        let mut reg = Registry::new();
        crate::tools::register_builtin_tools(&mut reg);
        reg.register(Arc::new(crate::unity::UnityTool)); // offered only in a Unity project (agent.rs)
        reg.register(Arc::new(crate::jobs::JobTool));
        #[cfg(feature = "lumi")]
        if crate::lumi_link::enabled() {
            reg.register(Arc::new(crate::pi::PiTool)); // hers alone: absent without LUMINITE_LUMI_LINK=1
        }
        reg
    })
}
