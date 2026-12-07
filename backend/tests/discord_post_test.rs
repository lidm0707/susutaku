//! The routine alert is a rich embed; an HTML page goes along as a file
//! (plus a PNG preview when a browser is available).
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use backend::infra::alerts::{RoutinePost, notify_routine_finished};

fn capture_one_request(listener: TcpListener) -> std::thread::JoinHandle<(String, Vec<u8>)> {
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("test io");
        let mut reader = BufReader::new(sock.try_clone().expect("test io"));
        let mut head = String::new();
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("test io");
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().expect("test io");
            }
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).expect("test io");
        sock.write_all(b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\n\r\n").expect("test io");
        (head, body)
    })
}

fn post(output: &str) -> RoutinePost {
    RoutinePost {
        name: "daily news".into(),
        agent: "writer".into(),
        trigger: "cron".into(),
        ok: true,
        output: output.into(),
        mentions: vec![],
    }
}

#[test]
fn text_output_posts_a_json_embed() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("test io");
    let url = format!("http://{}/hook", listener.local_addr().expect("test io"));
    let got = capture_one_request(listener);
    notify_routine_finished(&url, &post("**headline** one\nheadline two"));
    let (head, body) = got.join().expect("test io");
    assert!(head.to_ascii_lowercase().contains("content-type: application/json"));
    let v: serde_json::Value = serde_json::from_slice(&body).expect("test io");
    let embed = &v["embeds"][0];
    assert_eq!(embed["title"], "🗓️ daily news");
    assert_eq!(embed["description"], "**headline** one\nheadline two");
    assert_eq!(embed["fields"][1]["value"], "writer");
}

#[test]
fn html_output_posts_multipart_with_the_page() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("test io");
    let url = format!("http://{}/hook", listener.local_addr().expect("test io"));
    let got = capture_one_request(listener);
    notify_routine_finished(&url, &post("summary line\n```html\n<h1>hi</h1>\n```"));
    let (head, body) = got.join().expect("test io");
    assert!(head.to_ascii_lowercase().contains("multipart/form-data; boundary="));
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("name=\"payload_json\""));
    assert!(text.contains("filename=\"page.html\""));
    assert!(text.contains("<h1>hi</h1>"));
    assert!(text.contains("\"description\":\"summary line\""));
}
