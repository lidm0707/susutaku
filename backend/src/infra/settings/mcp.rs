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

fn is_http_url(url: &str) -> bool {
    HTTP_SCHEMES.iter().any(|s| url.starts_with(s))
}

/// OAuth 2.0 sign-in for an HTTP server (authorization code + PKCE). The
/// owner registers the client at the provider; the backend keeps the
/// refresh token and sends a fresh `Authorization: Bearer` on every connect.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuth {
    pub client_id: String,
    /// Secret: masked in replies.
    #[serde(default)]
    pub client_secret: String,
    /// The provider's consent page.
    pub auth_url: String,
    /// The provider's token endpoint.
    pub token_url: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Where the provider sends the browser back; must be registered on the
    /// client and end in the backend's callback route (or be pasted back).
    pub redirect_uri: String,
    /// Secret, set by the sign-in only: the API never accepts a value, and
    /// replies show the mask when one is stored (= signed in).
    #[serde(default)]
    pub refresh_token: String,
}

impl McpOAuth {
    pub const fn signed_in(&self) -> bool {
        !self.refresh_token.is_empty()
    }

    fn validate(&self) -> Result<(), String> {
        if self.client_id.trim().is_empty() {
            return Err("oauth needs a client id".to_owned());
        }
        let urls = [
            ("authorization URL", &self.auth_url),
            ("token URL", &self.token_url),
            ("redirect URI", &self.redirect_uri),
        ];
        match urls.iter().find(|(_, url)| !is_http_url(url)) {
            Some((label, _)) => Err(format!("oauth {label} must be an http(s):// URL")),
            None => Ok(()),
        }
    }

    /// The same client at the same provider: a stored sign-in still fits.
    fn same_client(&self, old: &Self) -> bool {
        self.client_id == old.client_id && self.token_url == old.token_url
    }

    fn masked(&self) -> Self {
        let mask = |v: &str| match v.is_empty() {
            true => String::new(),
            false => SECRET_MASK.to_owned(),
        };
        Self {
            client_secret: mask(&self.client_secret),
            refresh_token: mask(&self.refresh_token),
            ..self.clone()
        }
    }

    /// A masked client secret keeps the stored one; the refresh token always
    /// comes from `old` (dropped when the client changed).
    fn unmask_from(mut self, old: Option<&Self>) -> Self {
        if self.client_secret == SECRET_MASK {
            self.client_secret = old.map(|o| o.client_secret.clone()).unwrap_or_default();
        }
        self.refresh_token = old
            .filter(|o| self.same_client(o))
            .map(|o| o.refresh_token.clone())
            .unwrap_or_default();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    /// Short id the model uses: `TOOL: MCP <name>.<tool> {…}`.
    pub name: String,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(flatten)]
    pub transport: Transport,
    /// OAuth sign-in (HTTP servers only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<McpOAuth>,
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
        match (&self.transport, &self.oauth) {
            (Transport::Stdio { command, .. }, _) if command.trim().is_empty() => {
                Err("stdio server needs a command".to_owned())
            }
            (Transport::Stdio { .. }, Some(_)) => {
                Err("oauth sign-in is for http servers only".to_owned())
            }
            (Transport::Http { url, .. }, _) if !is_http_url(url) => {
                Err("http server needs an http(s):// URL".to_owned())
            }
            (_, Some(oauth)) => oauth.validate(),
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
            oauth: self.oauth.as_ref().map(McpOAuth::masked),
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
        self.oauth = self.oauth.map(|o| o.unmask_from(old.oauth.as_ref()));
        self
    }

    /// A new server takes no sign-in from the API.
    pub fn without_sign_in(mut self) -> Self {
        self.oauth = self.oauth.map(|o| o.unmask_from(None));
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
