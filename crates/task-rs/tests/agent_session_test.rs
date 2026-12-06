//! Agent session model: status names, running counts, list paging,
//! command summaries.

use task_rs::agent_session::{LAST_CMD_MAX_CHARS, SESSION_LIST_DEFAULT, SESSION_LIST_MAX};
use task_rs::{AgentSessionFilter, SessionCounts, SessionStatus, last_cmd_summary};

#[test]
fn status_round_trips() {
    for s in SessionStatus::ALL {
        assert_eq!(SessionStatus::parse(s.as_str()), Some(s));
    }
    assert_eq!(SessionStatus::parse("paused"), None);
}

#[test]
fn counts_sum_per_kind() {
    let c = SessionCounts::from_pairs([
        ("chat".to_owned(), 2),
        ("card".to_owned(), 3),
        ("chat".to_owned(), 1),
    ]);
    assert_eq!(c.running, 6);
    assert_eq!(c.by_kind.get("chat"), Some(&3));
    assert_eq!(c.by_kind.get("card"), Some(&3));
}

#[test]
fn page_size_defaults_and_clamps() {
    assert_eq!(AgentSessionFilter::default().page_size(), SESSION_LIST_DEFAULT);
    let big = AgentSessionFilter {
        limit: Some(SESSION_LIST_MAX * 10),
        ..Default::default()
    };
    assert_eq!(big.page_size(), SESSION_LIST_MAX);
    let zero = AgentSessionFilter {
        limit: Some(0),
        ..Default::default()
    };
    assert_eq!(zero.page_size(), 1);
}

#[test]
fn last_cmd_keeps_first_line_capped() {
    assert_eq!(last_cmd_summary("cargo test\n--nocapture"), "cargo test");
    let long = "x".repeat(LAST_CMD_MAX_CHARS * 2);
    assert_eq!(last_cmd_summary(&long).chars().count(), LAST_CMD_MAX_CHARS);
}
