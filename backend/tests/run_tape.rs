//! Run tapes: a recorded run driven through the work loop again.
//!
//! Run: cargo test -p backend --test run_tape
//!
//! Every file in `tests/tapes/` is a case: it must reach its `expect` end
//! (or its recorded `end`) without leaving the tape. A real run that went
//! wrong becomes a case by saving its tape there
//! (`GET /api/tasks/{id}/tape`) — see docs/experience.md.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use async_trait::async_trait;
use backend::app::run_tape::{Recorder, Replay, Setup, TAPE_VERSION, Tape, TapeStep, replay};
use backend::app::work_loop::{LoopHost, ModelReply, ToolStep, WorkLoop};
use backend::domain::{PendingCall, ToolCall};
use backend::infra::run_tapes::{self, TAPES_PER_CARD};
use task_rs::RunEnd;

const CTX_LIMIT: i64 = 128_000;
const SUMMARY: &str = "Done: the task is finished and checked.";
const CASES_DIR: &str = "tests/tapes";
const CARD: i64 = 7;
const ASK_ON: &str = "git push";

/// A model that sends `replies` in order, then the summary.
struct Scripted {
    replies: Vec<&'static str>,
    turn: Mutex<usize>,
    cancel_after: Option<usize>,
}

impl Scripted {
    fn new(replies: &[&'static str]) -> Self {
        Self {
            replies: replies.to_vec(),
            turn: Mutex::new(0),
            cancel_after: None,
        }
    }
}

#[async_trait]
impl LoopHost for Scripted {
    fn cancelled(&self) -> bool {
        let turn = *self.turn.lock().expect("lock");
        self.cancel_after.is_some_and(|at| turn >= at)
    }

    async fn prompt(&self, seen: &str) -> String {
        seen.to_owned()
    }

    async fn infer(&self, _: String) -> Result<ModelReply, String> {
        let mut turn = self.turn.lock().expect("lock");
        let text = self.replies.get(*turn).copied().unwrap_or(SUMMARY);
        *turn += 1;
        Ok(ModelReply {
            text: text.to_owned(),
            cut: false,
        })
    }

    async fn exec(&self, call: ToolCall) -> ToolStep {
        match call {
            ToolCall::Shell(cmd) if cmd.contains(ASK_ON) => {
                ToolStep::NeedsApproval(PendingCall {
                    tool: "Shell".into(),
                    subject: cmd,
                    reason: "mode:default".into(),
                    why: String::new(),
                    suggested_rule: Some("Shell(git push *)".into()),
                    agent: Some("boss".into()),
                })
            }
            other => ToolStep::Output(format!("ran {other:?}")),
        }
    }

    async fn event(&self, _: &str, _: &str) {}
    async fn progress(&self, _: usize, _: &str, _: &str) {}
}

/// Run the script through the real loop and keep its tape.
async fn record(host: Scripted) -> Tape {
    let mut work = WorkLoop::new(CTX_LIMIT);
    let mut setup = Setup::default();
    setup.note(&mut work, "previous run", "nothing was done yet");
    let recorder = Recorder::new(&host);
    let end = work.drive(&recorder).await;
    recorder.tape(CTX_LIMIT, setup, end.kind())
}

fn same_run(tape: &Tape, replayed: &Replay) {
    assert!(replayed.passed, "{replayed:?}");
    assert_eq!(replayed.end, tape.end);
    assert_eq!(replayed.diverged, None);
    assert_eq!(replayed.steps_used, tape.steps.len());
}

#[tokio::test]
async fn a_finished_run_replays_to_the_same_answer() {
    let tape = record(Scripted::new(&["TOOL: SHELL cargo check", "TOOL: SHELL cargo test"])).await;
    assert_eq!(tape.end, RunEnd::Final);
    assert_eq!(tape.version, TAPE_VERSION);
    let replayed = replay(&tape).await;
    same_run(&tape, &replayed);
    assert_eq!(replayed.answer.as_deref(), Some(SUMMARY));
}

#[tokio::test]
async fn the_recorder_counts_model_turns() {
    let host = Scripted::new(&["TOOL: SHELL ls"]);
    let mut work = WorkLoop::new(CTX_LIMIT);
    let recorder = Recorder::new(&host);
    work.drive(&recorder).await;
    assert_eq!(recorder.turns(), 2);
}

#[tokio::test]
async fn a_stuck_run_replays_as_stuck() {
    let tape = record(Scripted::new(&["TOOL: SHELL false"; 40])).await;
    assert_eq!(tape.end, RunEnd::Stuck);
    same_run(&tape, &replay(&tape).await);
}

#[tokio::test]
async fn a_run_waiting_for_approval_replays_to_the_same_call() {
    let tape = record(Scripted::new(&["TOOL: SHELL git push origin main"])).await;
    assert_eq!(tape.end, RunEnd::Approval);
    assert!(matches!(tape.steps.last(), Some(TapeStep::Approval { .. })));
    same_run(&tape, &replay(&tape).await);
}

#[tokio::test]
async fn a_cancelled_run_replays_as_cancelled() {
    let mut host = Scripted::new(&["TOOL: SHELL sleep 1", "TOOL: SHELL sleep 2"]);
    host.cancel_after = Some(2);
    let tape = record(host).await;
    assert_eq!(tape.end, RunEnd::Cancelled);
    same_run(&tape, &replay(&tape).await);
}

#[tokio::test]
async fn a_tape_survives_json() {
    let tape = record(Scripted::new(&["TOOL: SHELL git push origin main"])).await;
    let json = serde_json::to_string(&tape).expect("to json");
    let back: Tape = serde_json::from_str(&json).expect("from json");
    assert_eq!(back, tape);
}

#[tokio::test]
async fn a_different_call_is_reported_where_it_happens() {
    let mut tape = record(Scripted::new(&["TOOL: SHELL cargo check"])).await;
    for step in &mut tape.steps {
        if let TapeStep::Tool { call, .. } = step {
            *call = "Shell(\"cargo build\")".to_owned();
        }
    }
    let replayed = replay(&tape).await;
    assert!(!replayed.passed);
    let why = replayed.diverged.expect("diverged");
    assert!(why.contains("cargo check") && why.contains("cargo build"), "{why}");
}

#[tokio::test]
async fn a_tape_that_stops_early_does_not_pass() {
    let mut tape = record(Scripted::new(&["TOOL: SHELL cargo check"])).await;
    tape.steps.pop();
    let replayed = replay(&tape).await;
    assert!(!replayed.passed);
    assert_eq!(replayed.end, RunEnd::Infer);
}

#[tokio::test]
async fn expect_is_what_a_replay_is_checked_against() {
    let mut tape = record(Scripted::new(&["TOOL: SHELL cargo check"])).await;
    tape.expect = Some(RunEnd::Stuck);
    assert!(!replay(&tape).await.passed);
    tape.expect = Some(RunEnd::Final);
    assert!(replay(&tape).await.passed);
}

fn cases() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(CASES_DIR);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("tests/tapes")
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
}

#[tokio::test]
async fn every_tape_case_passes() {
    let cases = cases();
    assert!(!cases.is_empty(), "no tape cases found");
    let mut failed = Vec::new();
    for path in &cases {
        let json = std::fs::read_to_string(path).expect("read case");
        let tape: Tape = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let replayed = replay(&tape).await;
        println!(
            "{:<32} {:<10} {}",
            path.file_stem().and_then(|s| s.to_str()).unwrap_or_default(),
            replayed.end.as_str(),
            if replayed.passed { "ok" } else { "FAILED" }
        );
        if !replayed.passed {
            failed.push(format!("{path:?}: {replayed:?}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("susutaku-tapes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn only_the_newest_tapes_of_a_card_are_kept() {
    let root = scratch("keep");
    assert_eq!(run_tapes::latest(&root, CARD).expect("latest"), None);
    let saves = TAPES_PER_CARD as u128 + 3;
    for stamp in 1..=saves {
        run_tapes::save(&root, CARD, stamp, &format!("tape {stamp}")).expect("save");
    }
    let kept = std::fs::read_dir(root.join(CARD.to_string())).expect("dir").count();
    assert_eq!(kept, TAPES_PER_CARD);
    let newest = run_tapes::latest(&root, CARD).expect("latest");
    assert_eq!(newest, Some(format!("tape {saves}")));
    // another card's tapes are its own
    assert_eq!(run_tapes::latest(&root, CARD + 1).expect("latest"), None);
    run_tapes::forget(&root, CARD).expect("forget");
    assert_eq!(run_tapes::latest(&root, CARD).expect("latest"), None);
    run_tapes::forget(&root, CARD).expect("forget twice");
    let _ = std::fs::remove_dir_all(&root);
}
