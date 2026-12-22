#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

use std::fs;

use manager_rs::manager::{AGENTS_ROOT, Manager, chat_slot_key};

#[test]
fn stale_work_tree_is_reclaimed_on_spawn() {
    let stale = std::path::Path::new(AGENTS_ROOT).join("stale-agent");
    fs::create_dir_all(stale.join("leftover")).expect("create stale tree");
    fs::write(stale.join("leftover").join("junk.txt"), "old run").expect("junk");

    let manager = Manager::new();
    manager.spawn("stale-agent").expect("spawn over stale tree");

    assert!(!stale.join("leftover").exists(), "stale content wiped");
    manager.finish("stale-agent").expect("finish");
}

#[test]
fn spawn_run_finish_round_trip() {
    let manager = Manager::new();
    let work_tree = manager.spawn("tester-1").expect("spawn");
    assert!(work_tree.starts_with(AGENTS_ROOT));

    let out = manager.run("tester-1", "echo hello").expect("run");
    assert_eq!(out.trim(), "hello");

    let agents = manager.snapshot();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].agent, "tester-1");
    assert_eq!(agents[0].runs, 1);

    let outcome = manager.finish("tester-1").expect("finish");
    assert_eq!(outcome.result.as_deref(), Some("hello\n"));
    assert!(!outcome.state.history.is_empty(), "transcript returned");
    assert!(!work_tree.join("sandbox").exists(), "sandbox purged");

    assert!(manager.snapshot().is_empty(), "agent removed after finish");
    assert!(manager.run("tester-1", "echo x").is_err());
}

#[test]
fn spawn_is_idempotent_per_agent() {
    let manager = Manager::new();
    let a = manager.spawn("dup").expect("spawn");
    let b = manager.spawn("dup").expect("spawn again");
    assert_eq!(a, b, "same work tree reused");
    assert_eq!(manager.snapshot().len(), 1);
    manager.finish("dup").expect("finish");
}

#[test]
fn run_unknown_agent_fails() {
    let manager = Manager::new();
    assert!(manager.run("ghost", "echo x").is_err());
    assert!(manager.finish("ghost").is_err());
}

#[test]
fn slot_lookup_rejects_every_operation_for_unknown_agent() {
    let manager = Manager::new();
    assert!(manager.push_context("ghost", "hello").is_err());
    assert!(manager.logs("ghost").is_err());
    assert!(manager.snapshot().is_empty());
}

#[test]
fn sanitize_maps_special_characters_in_work_tree_name() {
    let manager = Manager::new();
    let work_tree = manager.spawn("bad name/x.y").expect("spawn");
    assert_eq!(
        work_tree,
        std::path::Path::new(AGENTS_ROOT).join("bad_name_x_y")
    );
    assert!(work_tree.exists());
    manager.finish("bad name/x.y").expect("finish");
    assert!(!work_tree.exists(), "work tree purged");
}

#[test]
fn logs_reports_runs_transcript_and_last_result() {
    let manager = Manager::new();
    manager.spawn("logger").expect("spawn");
    manager.push_context("logger", "task notes").expect("push");
    manager.run("logger", "echo hi").expect("run");

    let logs = manager.logs("logger").expect("logs");
    assert_eq!(logs.agent, "logger");
    assert_eq!(
        logs.work_tree,
        std::path::Path::new(AGENTS_ROOT).join("logger")
    );
    assert_eq!(logs.runs, 1);
    assert!(logs.transcript.len() >= 2);
    assert!(logs.transcript[0].contains("task notes"));
    assert!(logs.transcript[1].contains("echo hi"));
    assert_eq!(logs.last_result.as_deref(), Some("hi\n"));

    let agents = manager.snapshot();
    assert_eq!(agents[0].runs, 1);
    manager.finish("logger").expect("finish");
}

#[test]
fn finish_without_runs_returns_empty_transcript_and_no_result() {
    let manager = Manager::new();
    manager.spawn("quiet").expect("spawn");

    let outcome = manager.finish("quiet").expect("finish");
    assert_eq!(outcome.agent, "quiet");
    assert_eq!(outcome.result, None);
    assert!(outcome.state.history.is_empty());
    assert_eq!(outcome.state.cwd, ".");
    assert!(manager.logs("quiet").is_err());
}

#[test]
fn per_task_spawns_are_isolated_slots_of_one_agent() {
    let manager = Manager::new();
    let a = manager.spawn_task("par", "42", None).expect("spawn task 42");
    let b = manager.spawn_task("par", "43", None).expect("spawn task 43");
    assert_ne!(a, b, "each task gets its own work tree");
    assert!(a.join("sandbox/workspace").exists());
    assert!(b.join("sandbox/workspace").exists());

    // re-spawn of the same (agent, task) pair reuses the slot
    assert_eq!(manager.spawn_task("par", "42", None).expect("again"), a);

    manager.run("par#42", "echo from-42").expect("run in 42");
    manager.run("par#43", "echo from-43").expect("run in 43");

    let agents = manager.snapshot();
    assert_eq!(agents.len(), 2, "two concurrent task slots");

    let out = manager.finish("par#42").expect("finish 42");
    assert_eq!(out.result.as_deref(), Some("from-42\n"));
    assert!(!a.join("sandbox").exists(), "sandbox purged on finish");
    assert!(b.join("sandbox").exists(), "sibling task slot untouched");

    manager.finish("par#43").expect("finish 43");
    assert!(manager.snapshot().is_empty());
}

/// One agent talking in two chats gets two sandboxes: a file written in
/// one chat is not there in the other, and ending a chat tears down only
/// that chat's slot.
#[test]
fn chats_of_one_agent_do_not_share_a_sandbox() {
    let manager = Manager::new();
    let a = manager.spawn_chat("chatty", "101").expect("chat 101");
    let b = manager.spawn_chat("chatty", "102").expect("chat 102");
    assert_ne!(a, b, "one slot per chat");
    assert_eq!(a, chat_slot_key("chatty", "101"));
    assert_eq!(manager.spawn_chat("chatty", "101").expect("again"), a, "reused");

    manager.run(&a, "echo secret-of-101 > note.txt").expect("write in 101");
    let seen = manager.run(&b, "cat note.txt 2>/dev/null || echo missing").expect("read in 102");
    assert_eq!(seen.trim(), "missing", "chat 102 must not see chat 101's file");
    let own = manager.run(&a, "cat note.txt").expect("read in 101");
    assert_eq!(own.trim(), "secret-of-101");

    assert_eq!(manager.finish_chat("101"), 1);
    assert!(!manager.has_slot(&a));
    assert!(manager.has_slot(&b), "the other chat keeps its slot");
    assert_eq!(manager.finish_chat("102"), 1);
    assert_eq!(manager.finish_chat("102"), 0);
}

#[test]
fn idle_chat_slots_are_swept_and_other_slots_stay() {
    let manager = Manager::new();
    let chat = manager.spawn_chat("sweeper", "201").expect("chat");
    manager.spawn("sweeper").expect("bare slot");
    manager.spawn_task("sweeper", "card-7", None).expect("card slot");

    // nothing is older than a day
    assert_eq!(manager.finish_idle_chats(manager_rs::manager::CHAT_SLOT_TTL_SECS), 0);
    assert!(manager.has_slot(&chat));

    // a slot idle for more than one second counts as stale with ttl 0
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(manager.finish_idle_chats(0), 1, "only the chat slot is swept");
    assert!(!manager.has_slot(&chat));
    assert!(manager.has_slot("sweeper"));
    assert!(manager.has_slot("sweeper#card-7"));
    manager.finish("sweeper").expect("finish bare");
    manager.finish("sweeper#card-7").expect("finish card");
}

#[test]
fn slot_work_tree_is_the_newest_generation_of_exactly_this_slot() {
    use manager_rs::manager::slot_work_tree;
    let root = std::path::Path::new(AGENTS_ROOT);
    let key = "newest#chat-1";
    assert_eq!(slot_work_tree(key), root.join("newest_chat-1"));
    let made = ["newest_chat-1~2", "newest_chat-1~10", "newest_chat-11~99"].map(|n| root.join(n));
    for dir in &made {
        std::fs::create_dir_all(dir).unwrap();
    }
    let found = slot_work_tree(key);
    for dir in &made {
        let _ = std::fs::remove_dir_all(dir);
    }
    assert_eq!(found, made[1]);
}
