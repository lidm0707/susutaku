//! One tool on a connected MCP server, as the prompt offers it.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolEntry {
    pub server: String,
    pub name: String,
    pub description: String,
    /// Compact argument hint, e.g. `{"query": string (required)}`.
    pub params: String,
}
