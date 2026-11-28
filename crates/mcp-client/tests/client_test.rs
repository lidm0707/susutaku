#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;

use mcp_client::{Session, Transport};
use serde_json::{Value, json};

fn stub() -> Transport {
    Transport::Stdio {
        command: env!("CARGO_BIN_EXE_mcp-stub").to_owned(),
        args: Vec::new(),
        env: BTreeMap::new(),
    }
}

#[test]
fn stdio_lists_and_calls_tools_skipping_notifications() {
    let mut s = Session::connect(&stub()).unwrap();
    let tools = s.list_tools().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["echo", "add"]);
    assert_eq!(tools[0].description, "Echo text back");
    assert_eq!(tools[0].input_schema["required"][0], "text");

    let r = s.call_tool("echo", json!({ "text": "hi mcp" })).unwrap();
    assert_eq!(r.text, "hi mcp");
    assert!(!r.is_error);
    assert_eq!(
        s.call_tool("add", json!({ "a": 2, "b": 3 })).unwrap().text,
        "5"
    );
    assert!(s.call_tool("nope", json!({})).unwrap().is_error);
}

#[test]
fn missing_command_is_a_clear_error() {
    let t = Transport::Stdio {
        command: "/definitely/not/a/server".into(),
        args: Vec::new(),
        env: BTreeMap::new(),
    };
    assert!(Session::connect(&t).err().unwrap().starts_with("spawn"));
}

/// HTTP stub: answers initialize with JSON + a session id, tools/list as
/// SSE, and checks the session id and custom header are sent back.
fn spawn_http() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = vec![0u8; 16384];
            let mut req = String::new();
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.push_str(&String::from_utf8_lossy(&buf[..n]));
                if let Some(h) = req.find("\r\n\r\n") {
                    let len: usize = req
                        .lines()
                        .find_map(|l| {
                            l.split_once(':')
                                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        })
                        .and_then(|(_, v)| v.trim().parse().ok())
                        .unwrap_or(0);
                    if req.len() >= h + 4 + len {
                        break;
                    }
                }
            }
            let body: Value = serde_json::from_str(req.split("\r\n\r\n").nth(1).unwrap_or("{}"))
                .unwrap_or_default();
            let lower = req.to_ascii_lowercase();
            let authed = lower.contains("authorization: bearer tok");
            let (ctype, payload, extra) = match body["method"].as_str() {
                Some("initialize") => (
                    "application/json",
                    json!({ "jsonrpc": "2.0", "id": body["id"], "result": { "protocolVersion": "2025-03-26" } }).to_string(),
                    "Mcp-Session-Id: sess-1\r\n",
                ),
                Some("tools/list") if authed && lower.contains("mcp-session-id: sess-1") => (
                    "text/event-stream",
                    format!(
                        "event: message\ndata: {}\n\n",
                        json!({ "jsonrpc": "2.0", "id": body["id"], "result": { "tools": [{ "name": "search_mail" }] } })
                    ),
                    "",
                ),
                Some("tools/list") => ("application/json", json!({ "jsonrpc": "2.0", "id": body["id"], "error": { "message": "no session" } }).to_string(), ""),
                _ => ("application/json", String::new(), ""),
            };
            let _ = stream.write_all(
                format!("HTTP/1.1 200 OK\r\ncontent-type: {ctype}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{payload}", payload.len()).as_bytes(),
            );
        }
    });
    format!("http://{addr}/mcp")
}

#[test]
fn http_keeps_session_id_headers_and_reads_sse() {
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_owned(), "Bearer tok".to_owned());
    let mut s = Session::connect(&Transport::Http {
        url: spawn_http(),
        headers,
    })
    .unwrap();
    let tools = s.list_tools().unwrap();
    assert_eq!(tools[0].name, "search_mail");
}

#[test]
fn transport_serde_round_trips() {
    let t: Transport = serde_json::from_value(
        json!({ "transport": "stdio", "command": "uvx", "args": ["blender-mcp"] }),
    )
    .unwrap();
    assert_eq!(
        t,
        Transport::Stdio {
            command: "uvx".into(),
            args: vec!["blender-mcp".into()],
            env: BTreeMap::new()
        }
    );
    let h: Transport =
        serde_json::from_value(json!({ "transport": "http", "url": "https://x.dev/mcp" })).unwrap();
    assert!(matches!(h, Transport::Http { .. }));
}
