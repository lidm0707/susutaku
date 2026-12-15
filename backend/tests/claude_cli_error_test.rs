//! The claude CLI reports a usage limit as a `result` event with
//! `is_error: true` (and a synthetic assistant message carrying the same
//! note). That must come out as an error, never as the agent's reply — or a
//! rate-limited card run finished "done" with the limit note as its output.

use std::process::{Command, Stdio};

use backend::infra::claude::chat::extract;
use backend::infra::cli_child::ChildSlot;

const LIMIT_NOTE: &str = "Claude AI usage limit reached|1800000000";

fn run(lines: &[String]) -> (String, String) {
    let (mut text, mut err) = (String::new(), String::new());
    for line in lines {
        extract(line, &mut text, &mut err);
    }
    (text, err)
}

#[test]
fn an_error_result_is_an_error_not_a_reply() {
    let lines = [
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{LIMIT_NOTE}"}}]}}}}"#
        ),
        format!(r#"{{"type":"result","is_error":true,"result":"{LIMIT_NOTE}"}}"#),
    ];
    let (text, err) = run(&lines);
    assert!(text.is_empty(), "limit note leaked as a reply: {text}");
    assert_eq!(err, LIMIT_NOTE);
}

#[test]
fn a_normal_result_is_the_reply() {
    let lines = [r#"{"type":"result","is_error":false,"result":"all done"}"#.to_owned()];
    let (text, err) = run(&lines);
    assert_eq!(text, "all done");
    assert!(err.is_empty());
}

#[test]
fn a_killed_slot_stops_its_child_and_refuses_new_ones() {
    let child = Command::new("sleep")
        .arg("30")
        .stdout(Stdio::null())
        .spawn()
        .expect("spawn sleep");
    let slot = ChildSlot::default();
    assert!(slot.hold(child));
    slot.kill();
    assert!(slot.is_killed());
    assert!(slot.take().is_none(), "a killed child is not handed back");
    let late = Command::new("sleep").arg("30").spawn().expect("spawn sleep");
    assert!(!slot.hold(late), "a child handed in after the kill is killed");
}
