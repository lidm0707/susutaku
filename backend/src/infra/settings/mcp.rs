//! MCP server connections persisted in `setting.json` under `mcp.servers`.
//! Header and env values are secrets: replies show them masked, and a
//! masked echo on save keeps the stored value.

use std::collections::BTreeMap;

use mcp_client::Transport;
use serde::{Deserialize, Serialize};

pub const MCP_SECTION: &str = "mcp";
pub const FIELD_SERVERS: &str = "servers";
pub const SECRET_MASK: &str = "••••••";
pub const NAME_MAX: usize = 32;
pub const SERVERS_MAX: usize = 32;
const HTTP_SCHEMES: [&str; 2] = ["http://", "https://"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    /// Short id the model uses: `TOOL: MCP <name>.<tool> {…}`.
    pub name: String,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(flatten)]
    pub transport: Transport,
}

const fn enabled_default() -> bool {
    true
}

impl McpServer {
    pub fn validate(&self) -> Result<(), String> {
        let ok_name = !self.name.is_empty()
            && self.name.len() <= NAME_MAX
            && self
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !ok_name {
            return Err(format!(
                "server name must be 1-{NAME_MAX} letters, digits, '-' or '_'"
            ));
        }
        match &self.transport {
            Transport::Stdio { command, .. } if command.trim().is_empty() => {
                Err("stdio server needs a command".to_owned())
            }
            Transport::Http { url, .. } if !HTTP_SCHEMES.iter().any(|s| url.starts_with(s)) => {
                Err("http server needs an http(s):// URL".to_owned())
            }
            _ => Ok(()),
        }
    }

    /// Copy with every header / env value replaced by the mask.
    pub fn masked(&self) -> Self {
        let mask = |m: &BTreeMap<String, String>| {
            m.keys()
                .map(|k| (k.clone(), SECRET_MASK.to_owned()))
                .collect()
        };
        let transport = match &self.transport {
            Transport::Stdio { command, args, env } => Transport::Stdio {
                command: command.clone(),
                args: args.clone(),
                env: mask(env),
            },
            Transport::Http { url, headers } => Transport::Http {
                url: url.clone(),
                headers: mask(headers),
            },
        };
        Self {
            transport,
            ..self.clone()
        }
    }

    /// Masked values in `self` take the stored value from `old`.
    pub fn unmask_from(mut self, old: &Self) -> Self {
        let keep = |new: &mut BTreeMap<String, String>, old: &BTreeMap<String, String>| {
            for (k, v) in new.iter_mut() {
                if v == SECRET_MASK {
                    *v = old.get(k).cloned().unwrap_or_default();
                }
            }
        };
        match (&mut self.transport, &old.transport) {
            (Transport::Stdio { env, .. }, Transport::Stdio { env: old, .. }) => keep(env, old),
            (Transport::Http { headers, .. }, Transport::Http { headers: old, .. }) => {
                keep(headers, old)
            }
            _ => {}
        }
        self
    }
}

pub fn read(doc: &serde_json::Value) -> Vec<McpServer> {
    doc.get(MCP_SECTION)
        .and_then(|s| s.get(FIELD_SERVERS))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

pub fn write(doc: &mut serde_json::Value, servers: &[McpServer]) {
    doc[MCP_SECTION] = serde_json::json!({ FIELD_SERVERS: servers });
}
