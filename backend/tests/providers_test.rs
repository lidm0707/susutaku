#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Provider registry: `provider:model` refs, routing to the right engine,
//! legacy bare names, and the provider listing.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use backend::domain::{ModelRef, ProviderKind};
use backend::infra::model_client::RemoteModel;
use backend::infra::providers::ProviderRegistry;
use backend::port::outbound::ModelEngines;

const MODELS_BODY: &str = r#"{"data":[{"id":"qwen3-8b"},{"id":"llama3:8b"}]}"#;

/// OpenAI-compatible stub: lists two models and echoes the requested model
/// name back as the reply text, so a test can see which model was used.
fn spawn_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            handle(stream);
        }
    });
    format!("http://{addr}")
}

fn handle(mut stream: TcpStream) {
    let request = read_request(&mut stream);
    let first = request.lines().next().unwrap_or_default().to_owned();
    let body = if first.starts_with("GET /v1/models") {
        MODELS_BODY.to_owned()
    } else {
        let json = request.split("\r\n\r\n").nth(1).unwrap_or("{}");
        let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let model = v["model"].as_str().unwrap_or_default();
        serde_json::json!({ "choices": [{ "message": { "content": format!("served by {model}") } }] })
            .to_string()
    };
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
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

fn registry(url: &str) -> ProviderRegistry {
    ProviderRegistry::new(Arc::new(RemoteModel::new(url)), std::env::temp_dir())
}

#[test]
fn model_refs_parse_provider_and_model() {
    let r = ModelRef::parse("local:llama3:8b").unwrap();
    assert_eq!(r.provider, ProviderKind::Local);
    assert_eq!(r.model, "llama3:8b", "only the first ':' splits");
    assert_eq!(r.text(), "local:llama3:8b");
    assert_eq!(
        ModelRef::parse("zai:glm-4.6").unwrap().provider,
        ProviderKind::Zai
    );
    assert_eq!(
        ModelRef::parse("claude:sonnet").unwrap().provider,
        ProviderKind::Claude
    );
    assert_eq!(
        ModelRef::parse("codex:gpt-5-codex").unwrap().provider,
        ProviderKind::Codex
    );
    // bare / unknown prefix / empty model are not refs
    assert!(ModelRef::parse("qwen3-8b").is_none());
    assert!(ModelRef::parse("llama3:8b").is_none());
    assert!(ModelRef::parse("local:").is_none());
}

#[tokio::test]
async fn local_ref_runs_on_that_exact_model() {
    let reg = registry(&spawn_stub());
    let engine = reg.engine_for("local:qwen3-8b").expect("local engine");
    let reply = engine
        .submit("hi".into(), 16, false)
        .unwrap()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.text, "served by qwen3-8b");
    assert_eq!(reply.model, "qwen3-8b");
}

#[test]
fn unknown_bare_names_fall_back_to_the_shared_engine() {
    let reg = registry(&spawn_stub());
    assert!(reg.engine_for("e2e-some-bare-model").is_none());
    assert!(reg.engine_for("   ").is_none());
}

#[test]
fn listing_covers_every_provider_with_qualified_values() {
    let reg = registry(&spawn_stub());
    let list = reg.list();
    let ids: Vec<&str> = list.iter().map(|p| p.id).collect();
    assert_eq!(ids, ["local", "zai", "claude", "codex"]);
    let local = &list[0];
    assert!(local.ready);
    let values: Vec<&str> = local.models.iter().map(|m| m.value.as_str()).collect();
    assert_eq!(values, ["local:qwen3-8b", "local:llama3:8b"]);
    let claude = list.iter().find(|p| p.id == "claude").unwrap();
    assert_eq!(claude.auth, "oauth");
    assert!(claude.models.iter().any(|m| m.value == "claude:sonnet"));
}

#[test]
fn unreachable_local_server_is_not_ready() {
    let reg = registry("http://127.0.0.1:1");
    let local = reg.list().into_iter().next().unwrap();
    assert!(!local.ready);
    assert!(local.status.starts_with("unreachable"), "{}", local.status);
}
