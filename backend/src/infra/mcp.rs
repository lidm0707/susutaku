//! MCP connections: the owner's configured servers (stdio command or HTTP
//! URL), their live sessions and last-known tool lists. Agents reach them
//! through the [`McpTools`] port; every call passes the permission gate as
//! `Mcp(server:tool)` first.
//!
//! Stdio servers run as processes on the backend host — that is why only
//! the owner may add them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

use mcp_client::{Session, ToolInfo, Transport};
use serde::Serialize;
use serde_json::Value;

use crate::domain::McpToolEntry;
use crate::infra::mcp_oauth::{self as oauth, Tokens};
use crate::infra::settings::mcp::{self as store, McpOAuth, McpServer, SERVERS_MAX};
use crate::infra::zai::settings::{read_doc, write_doc};
use crate::port::outbound::McpTools;

/// Prompt budget: tools offered across all servers, description length.
pub const PROMPT_TOOLS_MAX: usize = 48;
pub const PROMPT_DESC_MAX: usize = 160;
const REQUIRED_MARK: &str = " (required)";

/// What a server offers right now (from its last connect).
#[derive(Debug, Clone, Default, Serialize, utoipa::ToSchema)]
pub struct ServerStatus {
    pub connected: bool,
    pub error: Option<String>,
    #[schema(value_type = Vec<Object>)]
    pub tools: Vec<ToolInfo>,
}

type Live = Arc<Mutex<Session>>;

pub const AUTH_HEADER: &str = "Authorization";
pub const BEARER_PREFIX: &str = "Bearer ";
pub const NOTE_NOT_SIGNED_IN: &str = "not signed in: press connect to sign in with the provider";
pub const NOTE_NO_OAUTH: &str = "this server has no OAuth sign-in configured";

/// A connected session; an OAuth one is rebuilt when its token runs out
/// (the bearer header is fixed for the life of a session).
struct LiveEntry {
    session: Live,
    expires: Option<Instant>,
}

impl LiveEntry {
    fn fresh(&self) -> bool {
        self.expires.is_none_or(|at| Instant::now() < at)
    }
}

/// An OAuth access token and when to stop using it.
#[derive(Clone)]
struct AccessToken {
    value: String,
    expires: Instant,
}

impl AccessToken {
    fn of(tokens: &Tokens) -> Self {
        Self {
            value: tokens.access_token.clone(),
            expires: Instant::now() + tokens.expires_in.saturating_sub(oauth::EXPIRY_MARGIN),
        }
    }

    fn fresh(&self) -> bool {
        Instant::now() < self.expires
    }
}

pub struct McpRegistry {
    servers: RwLock<Vec<McpServer>>,
    live: Mutex<HashMap<String, LiveEntry>>,
    status: RwLock<HashMap<String, ServerStatus>>,
    access: Mutex<HashMap<String, AccessToken>>,
}

static REGISTRY: OnceLock<Arc<McpRegistry>> = OnceLock::new();

/// The process-wide registry, loaded from `setting.json` on first use.
pub fn registry() -> Arc<McpRegistry> {
    Arc::clone(REGISTRY.get_or_init(|| Arc::new(McpRegistry::load())))
}

fn read<T: Clone>(l: &RwLock<T>) -> T {
    l.read().unwrap_or_else(|e| e.into_inner()).clone()
}

impl McpRegistry {
    pub fn load() -> Self {
        Self::with_servers(store::read(&read_doc()))
    }

    pub fn with_servers(servers: Vec<McpServer>) -> Self {
        Self {
            servers: RwLock::new(servers),
            live: Mutex::new(HashMap::new()),
            status: RwLock::new(HashMap::new()),
            access: Mutex::new(HashMap::new()),
        }
    }

    pub fn servers(&self) -> Vec<McpServer> {
        read(&self.servers)
    }

    pub fn status(&self, name: &str) -> ServerStatus {
        read(&self.status).get(name).cloned().unwrap_or_default()
    }

    fn find(&self, name: &str) -> Option<McpServer> {
        self.servers().into_iter().find(|s| s.name == name)
    }

    /// Add or replace by name and persist; masked secrets keep their stored
    /// value. The old session is dropped so the next use reconnects.
    pub fn upsert(&self, server: McpServer) -> Result<McpServer, String> {
        server.validate()?;
        let mut servers = self.servers();
        let server = match servers.iter().position(|s| s.name == server.name) {
            Some(i) => {
                let merged = server.unmask_from(&servers[i]);
                servers[i] = merged.clone();
                merged
            }
            None if servers.len() >= SERVERS_MAX => {
                return Err(format!("at most {SERVERS_MAX} MCP servers"));
            }
            None => {
                let server = server.without_sign_in();
                servers.push(server.clone());
                server
            }
        };
        self.save(servers)?;
        self.disconnect(&server.name);
        if !server.oauth.as_ref().is_some_and(McpOAuth::signed_in) {
            self.forget_access(&server.name);
        }
        Ok(server)
    }

    pub fn remove(&self, name: &str) -> Result<(), String> {
        let mut servers = self.servers();
        let before = servers.len();
        servers.retain(|s| s.name != name);
        if servers.len() == before {
            return Err(format!("MCP server {name:?} not found"));
        }
        self.save(servers)?;
        self.disconnect(name);
        self.forget_access(name);
        self.status
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(name);
        Ok(())
    }

    fn save(&self, servers: Vec<McpServer>) -> Result<(), String> {
        let mut doc = read_doc();
        store::write(&mut doc, &servers);
        write_doc(&doc)?;
        *self.servers.write().unwrap_or_else(|e| e.into_inner()) = servers;
        Ok(())
    }

    fn disconnect(&self, name: &str) {
        self.live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(name);
    }

    fn set_status(&self, name: &str, status: ServerStatus) {
        self.status
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_owned(), status);
    }

    /// (Re)connect a server and refresh its tool list. Blocking.
    pub fn refresh(&self, name: &str) -> Result<ServerStatus, String> {
        let server = self
            .find(name)
            .ok_or_else(|| format!("MCP server {name:?} not found"))?;
        self.disconnect(name);
        let status = match self.connect(&server) {
            Ok(tools) => ServerStatus {
                connected: true,
                error: None,
                tools,
            },
            Err(e) => ServerStatus {
                connected: false,
                error: Some(e),
                tools: Vec::new(),
            },
        };
        self.set_status(name, status.clone());
        Ok(status)
    }

    /// Connect every enabled server (startup), each on its own thread.
    pub fn refresh_all(self: &Arc<Self>) {
        for s in self.servers().into_iter().filter(|s| s.enabled) {
            let me = Arc::clone(self);
            std::thread::spawn(move || {
                if let Ok(st) = me.refresh(&s.name)
                    && let Some(e) = st.error
                {
                    tracing::warn!("mcp server {}: {e}", s.name);
                }
            });
        }
    }

    fn connect(&self, server: &McpServer) -> Result<Vec<ToolInfo>, String> {
        let (transport, expires) = self.transport_for(server)?;
        let mut session = Session::connect(&transport)?;
        let tools = session.list_tools()?;
        self.live.lock().unwrap_or_else(|e| e.into_inner()).insert(
            server.name.clone(),
            LiveEntry {
                session: Arc::new(Mutex::new(session)),
                expires,
            },
        );
        Ok(tools)
    }

    fn live_session(&self, name: &str) -> Option<Live> {
        self.live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .filter(|entry| entry.fresh())
            .map(|entry| Arc::clone(&entry.session))
    }

    fn session(&self, server: &McpServer) -> Result<Live, String> {
        if let Some(live) = self.live_session(&server.name) {
            return Ok(live);
        }
        let status = self.refresh(&server.name)?;
        if let Some(e) = status.error {
            return Err(e);
        }
        self.live_session(&server.name)
            .ok_or_else(|| format!("MCP server {:?} did not connect", server.name))
    }

    // ── OAuth sign-in (HTTP servers) ──

    /// The transport to connect with: an OAuth server gets a current
    /// `Authorization: Bearer` header and the time its session goes stale.
    fn transport_for(&self, server: &McpServer) -> Result<(Transport, Option<Instant>), String> {
        let (Some(cfg), Transport::Http { url, headers }) = (&server.oauth, &server.transport)
        else {
            return Ok((server.transport.clone(), None));
        };
        let token = self.access_token(&server.name, cfg)?;
        let mut headers = headers.clone();
        headers.insert(
            AUTH_HEADER.to_owned(),
            format!("{BEARER_PREFIX}{}", token.value),
        );
        let transport = Transport::Http {
            url: url.clone(),
            headers,
        };
        Ok((transport, Some(token.expires)))
    }

    /// The cached access token, or a new one from the refresh token.
    fn access_token(&self, name: &str, cfg: &McpOAuth) -> Result<AccessToken, String> {
        if !cfg.signed_in() {
            return Err(NOTE_NOT_SIGNED_IN.to_owned());
        }
        let cached = self
            .access
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .filter(|t| t.fresh())
            .cloned();
        if let Some(token) = cached {
            return Ok(token);
        }
        let tokens = oauth::refresh(cfg)?;
        self.keep_tokens(name, &tokens)
    }

    /// Cache the access token; store a (new) refresh token in the settings.
    fn keep_tokens(&self, name: &str, tokens: &Tokens) -> Result<AccessToken, String> {
        let token = AccessToken::of(tokens);
        self.access
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_owned(), token.clone());
        if let Some(refresh) = &tokens.refresh_token {
            self.set_refresh_token(name, refresh)?;
        }
        Ok(token)
    }

    fn forget_access(&self, name: &str) {
        self.access
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(name);
    }

    fn set_refresh_token(&self, name: &str, refresh: &str) -> Result<(), String> {
        let mut servers = self.servers();
        let Some(cfg) = servers
            .iter_mut()
            .find(|s| s.name == name)
            .and_then(|s| s.oauth.as_mut())
        else {
            return Err(NOTE_NO_OAUTH.to_owned());
        };
        if cfg.refresh_token == refresh {
            return Ok(());
        }
        cfg.refresh_token = refresh.to_owned();
        self.save(servers)
    }

    /// Start a sign-in: the consent page URL the owner's browser opens.
    pub fn oauth_begin(&self, name: &str) -> Result<String, String> {
        let server = self
            .find(name)
            .ok_or_else(|| format!("MCP server {name:?} not found"))?;
        let cfg = server.oauth.as_ref().ok_or(NOTE_NO_OAUTH)?;
        oauth::begin(name, cfg)
    }

    /// Finish a sign-in from the provider's redirect (`code` + `state`):
    /// trade the code, store the refresh token, connect. Returns the
    /// server's name. Blocking.
    pub fn oauth_finish(&self, callback: &oauth::Callback) -> Result<String, String> {
        let pending = oauth::take(&callback.state)?;
        let server = self
            .find(&pending.server)
            .ok_or_else(|| format!("MCP server {:?} not found", pending.server))?;
        let cfg = server.oauth.as_ref().ok_or(NOTE_NO_OAUTH)?;
        let tokens = oauth::exchange(cfg, &callback.code, &pending.verifier)?;
        if tokens.refresh_token.is_none() && !cfg.signed_in() {
            return Err(oauth::NOTE_NO_REFRESH_TOKEN.to_owned());
        }
        self.keep_tokens(&server.name, &tokens)?;
        self.refresh(&server.name)?;
        Ok(server.name)
    }

    /// Sign out: forget the refresh token and drop the session.
    pub fn oauth_disconnect(&self, name: &str) -> Result<(), String> {
        self.set_refresh_token(name, "")?;
        self.forget_access(name);
        self.disconnect(name);
        self.set_status(name, ServerStatus::default());
        Ok(())
    }
}

impl McpTools for McpRegistry {
    fn catalog(&self) -> Vec<McpToolEntry> {
        let status = read(&self.status);
        self.servers()
            .into_iter()
            .filter(|s| s.enabled)
            .flat_map(|s| {
                status
                    .get(&s.name)
                    .map(|st| st.tools.clone())
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |t| McpToolEntry {
                        server: s.name.clone(),
                        description: t.description.chars().take(PROMPT_DESC_MAX).collect(),
                        params: params_hint(&t.input_schema),
                        name: t.name,
                    })
            })
            .take(PROMPT_TOOLS_MAX)
            .collect()
    }

    fn call(&self, server: &str, tool: &str, args: &str) -> Result<String, String> {
        let config = self
            .find(server)
            .filter(|s| s.enabled)
            .ok_or_else(|| format!("no enabled MCP server named {server:?}"))?;
        let arguments: Value = serde_json::from_str(args)
            .map_err(|e| format!("MCP arguments must be a JSON object: {e}"))?;
        if !arguments.is_object() {
            return Err("MCP arguments must be a JSON object".to_owned());
        }
        let known = self.status(server).tools;
        if !known.is_empty() && !known.iter().any(|t| t.name == tool) {
            let names: Vec<&str> = known.iter().map(|t| t.name.as_str()).collect();
            return Err(format!(
                "{server} has no tool {tool:?}; it offers: {}",
                names.join(", ")
            ));
        }
        let live = self.session(&config)?;
        let result = live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .call_tool(tool, arguments);
        match result {
            Ok(r) if r.is_error => Err(r.text),
            Ok(r) => Ok(r.text),
            Err(e) => {
                // a broken session reconnects on the next call
                self.disconnect(server);
                Err(e)
            }
        }
    }
}

/// `{"query": string (required), "max": number}` from a JSON schema.
pub fn params_hint(schema: &Value) -> String {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return "{}".to_owned();
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let fields: Vec<String> = props
        .iter()
        .map(|(k, v)| {
            let ty = v.get("type").and_then(Value::as_str).unwrap_or("any");
            let req = if required.contains(&k.as_str()) {
                REQUIRED_MARK
            } else {
                ""
            };
            format!("\"{k}\": {ty}{req}")
        })
        .collect();
    format!("{{{}}}", fields.join(", "))
}
