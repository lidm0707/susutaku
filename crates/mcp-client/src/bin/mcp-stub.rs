//! Test-only MCP stdio server: tools `echo` and `add`, plus a log
//! notification before every reply (clients must skip it).

use std::io::{BufRead, Write};

use serde_json::{Value, json};

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = req.get("id").cloned() else {
            continue; // notification
        };
        let result = match req.get("method").and_then(Value::as_str) {
            Some("initialize") => json!({
                "protocolVersion": "2025-03-26",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "stub", "version": "1" }
            }),
            Some("tools/list") => json!({ "tools": [
                { "name": "echo", "description": "Echo text back", "inputSchema": {
                    "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"] } },
                { "name": "add", "description": "Add two numbers", "inputSchema": {
                    "type": "object", "properties": { "a": { "type": "number" }, "b": { "type": "number" } } } }
            ]}),
            Some("tools/call") => call(req.get("params").cloned().unwrap_or_default()),
            _ => {
                let _ = writeln!(
                    out,
                    "{}",
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "unknown method" } })
                );
                let _ = out.flush();
                continue;
            }
        };
        let _ = writeln!(
            out,
            "{}",
            json!({ "jsonrpc": "2.0", "method": "notifications/message", "params": { "level": "info", "data": "working" } })
        );
        let _ = writeln!(
            out,
            "{}",
            json!({ "jsonrpc": "2.0", "id": id, "result": result })
        );
        let _ = out.flush();
    }
}

fn call(params: Value) -> Value {
    let args = params.get("arguments").cloned().unwrap_or_default();
    match params.get("name").and_then(Value::as_str) {
        Some("echo") => text(
            args.get("text").and_then(Value::as_str).unwrap_or_default(),
            false,
        ),
        Some("add") => {
            let n = |k: &str| args.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            text(&(n("a") + n("b")).to_string(), false)
        }
        _ => text("unknown tool", true),
    }
}

fn text(t: &str, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": t }], "isError": is_error })
}
