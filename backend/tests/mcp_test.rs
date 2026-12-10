#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! MCP connections: `TOOL: MCP server.tool {json}` parsing, the
//! `Mcp(server:tool)` permission rules, secret masking, and the registry
//! talking to a real (stub) Streamable HTTP server.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use backend::domain::{PermissionGate, ToolCall, ToolKind, ToolSet};
use backend::infra::mcp::{McpRegistry, params_hint};
use backend::infra::settings::mcp::{McpServer, SECRET_MASK};
use backend::port::outbound::McpTools;
use mcp_client::Transport;
use serde_json::{Value, json};
use task_rs::{Decision, Permissions, PermissionsDoc};

fn mcp(server: &str, tool: &str, args: &str) -> ToolCall {
    ToolCall::Mcp {
        server: server.into(),
        tool: tool.into(),
        args: args.into(),
    }
}

#[test]
fn parses_tool_line_and_xml_forms() {
    assert_eq!(
        ToolCall::parse(r#"TOOL: MCP gmail.search {"query": "invoice"}"#),
        Some(mcp("gmail", "search", r#"{"query": "invoice"}"#))
    );
    assert_eq!(
        ToolCall::parse("Let me look. TOOL: MCP blender.get_scene_info"),
        Some(mcp("blender", "get_scene_info", "{}"))
    );
    assert_eq!(
        ToolCall::parse(
            r#"<invoke name="mcp"><parameter name="server">gmail</parameter><parameter name="tool">send</parameter><parameter name="arguments">{"to":"a@b.c"}</parameter></invoke>"#
        ),
        Some(mcp("gmail", "send", r#"{"to":"a@b.c"}"#))
    );
    // no server.tool split → not a call
    assert_eq!(ToolCall::parse("TOOL: MCP search {}"), None);
    assert!(ToolCall::offers("TOOL: MCP search {}"));
}

fn policy(mode: &str, allow: &[&str], ask: &[&str], deny: &[&str]) -> Permissions {
    let v = |r: &[&str]| r.iter().map(|s| s.to_string()).collect();
    Permissions::from_doc(&PermissionsDoc {
        mode: mode.into(),
        allow: v(allow),
        ask: v(ask),
        deny: v(deny),
    })
    .unwrap()
}

#[test]
fn mcp_calls_ask_by_default_and_follow_rules() {
    let call = mcp("gmail", "send_email", "{}");
    assert_eq!(
        PermissionGate::request(&call),
        (task_rs::PermTool::Mcp, "gmail:send_email".to_owned())
    );
    let v = PermissionGate::check(&policy("default", &[], &[], &[]), &call, false);
    assert_eq!(v.decision, Decision::Ask);
    // a server-wide allow, with one tool still denied — deny wins
    let p = policy("default", &["Mcp(gmail:*)"], &[], &["Mcp(gmail:send_email)"]);
    assert_eq!(PermissionGate::check(&p, &call, true).decision, Decision::Deny);
    assert_eq!(
        PermissionGate::check(&p, &mcp("gmail", "search", "{}"), true).decision,
        Decision::Allow
    );
    // "always allow" suggests exactly this tool
    let pending = PermissionGate::pending(&call, &v, Some("mailer"));
    assert_eq!(pending.suggested_rule.as_deref(), Some("Mcp(gmail:send_email)"));
    // plan mode only reads: MCP tools are blocked, and not offered
    let plan = policy("plan", &[], &[], &[]);
    assert_eq!(PermissionGate::check(&plan, &call, false).decision, Decision::Deny);
    assert!(!PermissionGate::offered(&ToolSet::all(), &plan).allows(ToolKind::Mcp));
}

#[test]
fn tool_set_names_include_mcp() {
    let set = ToolSet::from_names(&["mcp".into()]).unwrap();
    assert!(set.allows(ToolKind::Mcp));
    assert!(!set.allows(ToolKind::Shell));
}

fn http_server(name: &str, url: &str, token: &str) -> McpServer {
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_owned(), format!("Bearer {token}"));
    McpServer {
        name: name.into(),
        enabled: true,
        transport: Transport::Http {
            url: url.into(),
            headers,
        },
        oauth: None,
    }
}

#[test]
fn secrets_are_masked_and_a_masked_echo_keeps_them() {
    let s = http_server("gmail", "https://x.dev/mcp", "real-token");
    let masked = s.masked();
    let Transport::Http { headers, .. } = &masked.transport else {
        panic!("http")
    };
    assert_eq!(headers["Authorization"], SECRET_MASK);
    assert_eq!(masked.unmask_from(&s), s);
    // validation
    assert!(http_server("bad name", "https://x", "t").validate().is_err());
    assert!(http_server("ok", "ftp://x", "t").validate().is_err());
    let json: McpServer = serde_json::from_value(
        json!({ "name": "blender", "transport": "stdio", "command": "uvx", "args": ["blender-mcp"] }),
    )
    .unwrap();
    assert!(json.enabled, "enabled defaults to true");
    assert!(json.validate().is_ok());
}

#[test]
fn params_hint_marks_required_fields() {
    let schema = json!({ "type": "object", "properties": { "query": { "type": "string" }, "max": { "type": "integer" } }, "required": ["query"] });
    let hint = params_hint(&schema);
    assert!(hint.contains("\"query\": string (required)"), "{hint}");
    assert!(hint.contains("\"max\": integer"), "{hint}");
    assert_eq!(params_hint(&json!({})), "{}");
}

// ── stub Streamable HTTP server: tools `search` (echo) and `fail` ──

fn spawn_stub(token: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve(stream, token);
        }
    });
    format!("http://{addr}/mcp")
}

fn serve(mut stream: TcpStream, token: &str) {
    let req = read_request(&mut stream);
    let authed = req
        .to_ascii_lowercase()
        .contains(&format!("authorization: bearer {token}"));
    let body: Value =
        serde_json::from_str(req.split("\r\n\r\n").nth(1).unwrap_or("{}")).unwrap_or_default();
    let id = body["id"].clone();
    let result = match (authed, body["method"].as_str()) {
        (false, _) => Some(json!({ "error": { "message": "unauthorized" } })),
        (_, Some("initialize")) => Some(json!({ "result": { "protocolVersion": "2025-03-26" } })),
        (_, Some("tools/list")) => Some(json!({ "result": { "tools": [
            { "name": "search", "description": "Search mail", "inputSchema": { "type": "object", "properties": { "query": { "type": "string" } }, "required": ["query"] } },
            { "name": "fail", "description": "Always fails" }
        ] } })),
        (_, Some("tools/call")) => {
            let p = &body["params"];
            Some(match p["name"].as_str() {
                Some("search") => json!({ "result": { "content": [{ "type": "text", "text": format!("found: {}", p["arguments"]["query"].as_str().unwrap_or("")) }] } }),
                _ => json!({ "result": { "content": [{ "type": "text", "text": "boom" }], "isError": true } }),
            })
        }
        _ => None, // notifications
    };
    let payload = result
        .map(|mut r| {
            r["jsonrpc"] = json!("2.0");
            r["id"] = id;
            r.to_string()
        })
        .unwrap_or_default();
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
            payload.len()
        )
        .as_bytes(),
    );
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&data).to_string();
        let Some(head) = text.find("\r\n\r\n") else {
            continue;
        };
        let len = text
            .lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            })
            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if data.len() >= head + 4 + len {
            break;
        }
    }
    String::from_utf8_lossy(&data).to_string()
}

#[test]
fn registry_connects_lists_and_calls_tools() {
    let reg = McpRegistry::with_servers(vec![http_server("mail", &spawn_stub("tok"), "tok")]);
    assert!(reg.catalog().is_empty(), "nothing offered before connecting");
    let st = reg.refresh("mail").unwrap();
    assert!(st.connected, "{:?}", st.error);
    let catalog = reg.catalog();
    assert_eq!(catalog.len(), 2);
    assert_eq!(catalog[0].server, "mail");
    assert!(catalog[0].params.contains("(required)"));

    assert_eq!(
        reg.call("mail", "search", r#"{"query":"invoice"}"#).unwrap(),
        "found: invoice"
    );
    assert_eq!(reg.call("mail", "fail", "{}").unwrap_err(), "boom");
    let err = reg.call("mail", "nope", "{}").unwrap_err();
    assert!(err.contains("offers: search, fail"), "{err}");
    assert!(reg.call("mail", "search", "[1]").unwrap_err().contains("JSON object"));
    assert!(reg.call("other", "search", "{}").is_err());
}

#[test]
fn wrong_token_reports_an_error_status() {
    let reg = McpRegistry::with_servers(vec![http_server("mail", &spawn_stub("tok"), "bad")]);
    let st = reg.refresh("mail").unwrap();
    assert!(!st.connected);
    assert!(st.error.unwrap().contains("unauthorized"));
    assert!(reg.catalog().is_empty());
}

#[test]
fn disabled_servers_are_not_offered_or_callable() {
    let mut s = http_server("mail", &spawn_stub("tok"), "tok");
    s.enabled = false;
    let reg = McpRegistry::with_servers(vec![s]);
    reg.refresh("mail").unwrap();
    assert!(reg.catalog().is_empty());
    assert!(reg.call("mail", "search", "{}").unwrap_err().contains("no enabled"));
}
