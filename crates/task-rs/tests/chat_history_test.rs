//! A chat thread's earlier turns as a prompt block: oldest first, newest
//! kept when the budget is tight, long messages cut.

use task_rs::{
    ChatMessageRow, HISTORY_CUT_MARK, HISTORY_HEADER, HISTORY_MAX_CHARS, HISTORY_MSG_MAX_CHARS,
    ROLE_ASSISTANT, ROLE_USER, history_block,
};

const THREAD: i64 = 7;

fn msg(id: i64, role: &str, text: &str) -> ChatMessageRow {
    ChatMessageRow {
        id,
        thread_id: THREAD,
        role: role.to_owned(),
        text: text.to_owned(),
        created_at: chrono::Utc::now(),
    }
}

#[test]
fn no_messages_no_block() {
    assert_eq!(history_block(&[], HISTORY_MAX_CHARS), "");
    assert_eq!(history_block(&[msg(1, ROLE_USER, "  ")], HISTORY_MAX_CHARS), "");
}

#[test]
fn turns_are_listed_oldest_first_with_their_role() {
    let block = history_block(
        &[
            msg(1, ROLE_USER, "my name is Moo"),
            msg(2, ROLE_ASSISTANT, "hi Moo"),
            msg(3, ROLE_USER, "what is my name?"),
        ],
        HISTORY_MAX_CHARS,
    );
    assert_eq!(
        block,
        format!("{HISTORY_HEADER}user: my name is Moo\nassistant: hi Moo\nuser: what is my name?\n")
    );
}

#[test]
fn a_tight_budget_keeps_the_newest_turns() {
    let msgs = [
        msg(1, ROLE_USER, "oldest turn"),
        msg(2, ROLE_ASSISTANT, "middle turn"),
        msg(3, ROLE_USER, "newest turn"),
    ];
    // room for the last two lines only
    let budget = "assistant: middle turn\n".len() + "user: newest turn\n".len();
    let block = history_block(&msgs, budget);
    assert!(!block.contains("oldest turn"));
    assert!(block.ends_with("assistant: middle turn\nuser: newest turn\n"));
}

#[test]
fn a_long_message_is_cut_and_marked() {
    let long = "x".repeat(HISTORY_MSG_MAX_CHARS + 50);
    let block = history_block(&[msg(1, ROLE_ASSISTANT, &long)], HISTORY_MAX_CHARS);
    assert!(block.contains(HISTORY_CUT_MARK));
    assert!(!block.contains(&long));
}
