use std::sync::{Arc, OnceLock};

use crate::domain::McpToolEntry;

/// Tools on the owner's connected MCP servers (Gmail, Blender, …).
pub trait McpTools: Send + Sync + 'static {
    /// Tools of enabled, reachable servers, for the prompt.
    fn catalog(&self) -> Vec<McpToolEntry>;
    /// Call `server`'s `tool` with a JSON-object argument text. Blocking.
    fn call(&self, server: &str, tool: &str, args: &str) -> Result<String, String>;
}

static MCP: OnceLock<Arc<dyn McpTools>> = OnceLock::new();

/// Install the process-wide MCP adapter (first call wins).
pub fn install_mcp(tools: Arc<dyn McpTools>) {
    let _ = MCP.set(tools);
}

/// The installed MCP adapter, if any.
pub fn mcp_tools() -> Option<Arc<dyn McpTools>> {
    MCP.get().cloned()
}
