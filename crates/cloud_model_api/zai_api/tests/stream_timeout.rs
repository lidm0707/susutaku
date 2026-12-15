//! A streamed reply may take longer than the whole-request limit as long as
//! text keeps arriving; only silence between chunks fails it. Card 36's
//! runs failed every try at exactly 5 minutes: the one-shot request timeout
//! was also applied to the stream and cut it mid-reply.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

use ai_interface_layer::message::Message;
use ai_interface_layer::request::ChatRequest;
use zai_api::client::{Timeouts, ZaiClient};

/// Whole-request limit in the test: far shorter than the stream below.
const REQUEST_LIMIT: Duration = Duration::from_millis(300);
/// Longest allowed silence between chunks.
const GAP_LIMIT: Duration = Duration::from_millis(800);
/// The server sends a chunk this often: inside the gap limit.
const CHUNK_EVERY: Duration = Duration::from_millis(150);
const CHUNKS: usize = 6;
/// A stalled server goes quiet for this long: past the gap limit.
const STALL: Duration = Duration::from_millis(2000);

/// Serves one request: SSE headers, `chunks` deltas `pause` apart, then
/// (unless it stalls) `[DONE]`. Returns the URL to post to.
fn serve(chunks: usize, pause: Duration, stall_after: Option<usize>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/chat/completions", listener.local_addr().expect("addr"));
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
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        sock.write_all(head.as_bytes()).expect("head");
        for i in 0..chunks {
            if stall_after == Some(i) {
                thread::sleep(STALL);
                return;
            }
            thread::sleep(pause);
            let line = format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"c{i} \"}}}}]}}\n\n");
            if sock.write_all(line.as_bytes()).is_err() {
                return;
            }
        }
        let _ = sock.write_all(b"data: [DONE]\n\n");
    });
    url
}

fn client(url: &str) -> ZaiClient {
    ZaiClient::from_key("test-key", "glm-test").with_url(url).with_timeouts(Timeouts {
        request: REQUEST_LIMIT,
        stream_gap: GAP_LIMIT,
        ..Timeouts::default()
    })
}

fn request() -> ChatRequest {
    ChatRequest::new(String::new(), vec![Message::user("write a long page")])
}

#[test]
fn a_stream_longer_than_the_request_limit_is_read_to_the_end() {
    let url = serve(CHUNKS, CHUNK_EVERY, None);
    let stream = client(&url).complete_stream(&request()).expect("stream opens");
    let parts: Result<Vec<String>, _> = stream.collect();
    let text = parts.expect("no timeout while text keeps coming").concat();
    let want: String = (0..CHUNKS).map(|i| format!("c{i} ")).collect();
    assert_eq!(text, want);
    assert!(CHUNK_EVERY * CHUNKS as u32 > REQUEST_LIMIT, "the stream outlasts the request limit");
}

#[test]
fn a_stream_that_goes_silent_still_fails() {
    let url = serve(CHUNKS, CHUNK_EVERY, Some(2));
    let stream = client(&url).complete_stream(&request()).expect("stream opens");
    let parts: Vec<_> = stream.collect();
    assert!(parts.iter().any(Result::is_err), "a stalled stream must error, got {parts:?}");
}
