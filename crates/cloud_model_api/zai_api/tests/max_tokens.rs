//! The reply limit reaches the provider. It was dropped once: a model that
//! repeated one line then ran for 9 minutes with nothing to stop it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

use ai_interface_layer::message::Message;
use ai_interface_layer::provider::ChatProvider;
use ai_interface_layer::request::ChatRequest;
use serde_json::Value;
use zai_api::client::{MAX_TOKENS_FIELD, ZaiClient};

const LIMIT: usize = 4_321;

/// Answers one request and hands back the JSON body it got.
fn serve() -> (String, mpsc::Receiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/chat/completions", listener.local_addr().expect("addr"));
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        let mut reader = BufReader::new(sock.try_clone().expect("clone"));
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("header");
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().expect("length");
            }
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).expect("body");
        tx.send(serde_json::from_slice(&body).expect("json")).expect("send");
        let reply = r#"{"choices":[{"message":{"content":"ok"}}]}"#;
        let head = format!("HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n", reply.len());
        let _ = sock.write_all(format!("{head}{reply}").as_bytes());
    });
    (url, rx)
}

fn request() -> ChatRequest {
    ChatRequest::new(String::new(), vec![Message::user("hi")])
}

#[test]
fn the_limit_is_sent_streamed_and_one_shot() {
    let (url, body) = serve();
    let client = ZaiClient::from_key("test-key", "glm-test").with_url(&url);
    let _ = client.complete_stream(&request().with_max_tokens(LIMIT)).expect("stream");
    assert_eq!(body.recv().expect("body")[MAX_TOKENS_FIELD], LIMIT);

    let (url, body) = serve();
    let client = ZaiClient::from_key("test-key", "glm-test").with_url(&url);
    client.complete(&request().with_max_tokens(LIMIT)).expect("reply");
    assert_eq!(body.recv().expect("body")[MAX_TOKENS_FIELD], LIMIT);
}

#[test]
fn no_limit_leaves_the_field_out() {
    let (url, body) = serve();
    let client = ZaiClient::from_key("test-key", "glm-test").with_url(&url);
    client.complete(&request()).expect("reply");
    assert!(body.recv().expect("body").get(MAX_TOKENS_FIELD).is_none());
}
