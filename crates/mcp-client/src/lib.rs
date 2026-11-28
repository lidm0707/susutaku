//! Minimal Model Context Protocol client: connect to an MCP server over
//! stdio (a spawned command speaking newline-delimited JSON-RPC) or
//! Streamable HTTP (JSON-RPC POSTs answered with JSON or SSE), then list and
//! call its tools. Blocking API — callers wrap it in their own thread pool.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const PROTOCOL_VERSION: &str = "2025-03-26";
pub const CLIENT_NAME: &str = "susutaku";
pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// One request (handshake, list or call) may take at most this long.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Tool output fed back to a model is capped (chars).
pub const RESULT_TEXT_MAX: usize = 8000;

const JSONRPC: &str = "2.0";
const SESSION_HEADER: &str = "Mcp-Session-Id";
const SSE_DATA: &str = "data:";
const EVENT_STREAM: &str = "text/event-stream";
const ACCEPT_BOTH: &str = "application/json, text/event-stream";

/// How to reach one server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase")]
pub enum Transport {
    /// Spawn `command args…` with extra `env`; JSON-RPC over stdin/stdout.
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    /// POST JSON-RPC to `url` with extra `headers` (e.g. Authorization).
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

/// One tool a server offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, rename = "inputSchema")]
    pub input_schema: Value,
}

/// A tool call's outcome as text (non-text content is summarized).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallResult {
    pub text: String,
    pub is_error: bool,
}

/// A connected, initialized server.
pub enum Session {
    Stdio(StdioSession),
    Http(HttpSession),
}

impl Session {
    /// Connect and run the MCP handshake.
    pub fn connect(transport: &Transport) -> Result<Self, String> {
        let mut session = match transport {
            Transport::Stdio { command, args, env } => {
                Self::Stdio(StdioSession::spawn(command, args, env)?)
            }
            Transport::Http { url, headers } => Self::Http(HttpSession::new(url, headers)),
        };
        session.initialize()?;
        Ok(session)
    }

    fn initialize(&mut self) -> Result<(), String> {
        self.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": CLIENT_NAME, "version": CLIENT_VERSION },
            }),
        )?;
        self.notify("notifications/initialized")
    }

    pub fn list_tools(&mut self) -> Result<Vec<ToolInfo>, String> {
        let result = self.request("tools/list", json!({}))?;
        serde_json::from_value(result.get("tools").cloned().unwrap_or_else(|| json!([])))
            .map_err(|e| format!("tools/list: bad reply: {e}"))
    }

    pub fn call_tool(&mut self, name: &str, arguments: Value) -> Result<CallResult, String> {
        let result = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )?;
        Ok(CallResult {
            text: truncate(&content_text(&result), RESULT_TEXT_MAX),
            is_error: result
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match self {
            Self::Stdio(s) => s.request(method, params),
            Self::Http(s) => s.request(method, params),
        }
    }

    fn notify(&mut self, method: &str) -> Result<(), String> {
        match self {
            Self::Stdio(s) => s.notify(method),
            Self::Http(s) => s.notify(method),
        }
    }
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// The JSON-RPC `result` of a response, or its error as text.
fn unwrap_response(v: &Value, method: &str) -> Result<Value, String> {
    if let Some(err) = v.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("error");
        return Err(format!("{method}: {msg}"));
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| format!("{method}: response without result"))
}

/// Text parts joined; other content types summarized so the model knows
/// something was returned.
fn content_text(result: &Value) -> String {
    let parts: Vec<String> = result
        .get("content")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|c| match c.get("type").and_then(Value::as_str) {
                    Some("text") => c
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    Some(other) => format!("[{other} content]"),
                    None => String::new(),
                })
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if parts.is_empty() {
        result
            .get("structuredContent")
            .map(Value::to_string)
            .unwrap_or_default()
    } else {
        parts.join("\n")
    }
}

fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// A spawned stdio server. Its stdout is read on a thread so every request
/// can time out instead of hanging on a stuck server; dropping it kills the
/// process.
pub struct StdioSession {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

impl StdioSession {
    fn spawn(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let mut child = Command::new(command)
            .args(args)
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn {command}: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            lines,
        })
    }

    fn send(&mut self, msg: &Value) -> Result<(), String> {
        writeln!(self.stdin, "{msg}")
            .and_then(|()| self.stdin.flush())
            .map_err(|e| format!("write to server: {e}"))
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = next_id();
        self.send(&json!({ "jsonrpc": JSONRPC, "id": id, "method": method, "params": params }))?;
        let deadline = std::time::Instant::now() + REQUEST_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => return Err(format!("{method}: timed out")),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("{method}: server exited"));
                }
            };
            // skip notifications, logs and replies to other ids
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                return unwrap_response(&v, method);
            }
        }
    }

    fn notify(&mut self, method: &str) -> Result<(), String> {
        self.send(&json!({ "jsonrpc": JSONRPC, "method": method }))
    }
}

impl Drop for StdioSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A Streamable HTTP server: every message is a POST; the server answers
/// with JSON or an SSE stream, and may hand out a session id to echo back.
pub struct HttpSession {
    url: String,
    headers: BTreeMap<String, String>,
    session_id: Option<String>,
    agent: ureq::Agent,
}

impl HttpSession {
    fn new(url: &str, headers: &BTreeMap<String, String>) -> Self {
        Self {
            url: url.trim().to_owned(),
            headers: headers.clone(),
            session_id: None,
            agent: ureq::AgentBuilder::new().timeout(REQUEST_TIMEOUT).build(),
        }
    }

    fn post(&mut self, body: &Value) -> Result<ureq::Response, String> {
        let mut req = self
            .agent
            .post(&self.url)
            .set("Content-Type", "application/json")
            .set("Accept", ACCEPT_BOTH);
        for (k, v) in &self.headers {
            req = req.set(k, v);
        }
        if let Some(id) = &self.session_id {
            req = req.set(SESSION_HEADER, id);
        }
        let resp = req
            .send_string(&body.to_string())
            .map_err(|e| format!("POST {}: {e}", self.url))?;
        if let Some(id) = resp.header(SESSION_HEADER) {
            self.session_id = Some(id.to_owned());
        }
        Ok(resp)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = next_id();
        let resp = self
            .post(&json!({ "jsonrpc": JSONRPC, "id": id, "method": method, "params": params }))?;
        let is_sse = resp.content_type() == EVENT_STREAM;
        let body = resp
            .into_string()
            .map_err(|e| format!("{method}: read reply: {e}"))?;
        let message = if is_sse {
            body.lines()
                .filter_map(|l| l.strip_prefix(SSE_DATA))
                .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
                .find(|v| v.get("id").and_then(Value::as_u64) == Some(id))
                .ok_or_else(|| format!("{method}: no reply in event stream"))?
        } else {
            serde_json::from_str(&body).map_err(|e| format!("{method}: bad reply: {e}"))?
        };
        unwrap_response(&message, method)
    }

    fn notify(&mut self, method: &str) -> Result<(), String> {
        self.post(&json!({ "jsonrpc": JSONRPC, "method": method }))
            .map(|_| ())
    }
}
