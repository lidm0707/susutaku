//! The tape of a card run: every model reply and tool result in the order
//! the work loop got them, so the very same loop can be driven again without
//! a model or a sandbox.
//!
//! A [`Recorder`] sits around the run's [`LoopHost`]; a [`Player`] is a
//! `LoopHost` that answers from a tape. What the model said is the only
//! thing a run cannot produce twice, and the tape holds it: a replay takes
//! every decision of [`WorkLoop::drive`] again, with today's code.
//! Not replayed: timing, and a cancel in the middle of a turn.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use task_rs::RunEnd;

use super::work_loop::{LoopEnd, LoopHost, ModelReply, ToolStep, WorkLoop};
use crate::domain::{PendingCall, ToolCall};

pub const TAPE_VERSION: u32 = 1;
const TAPE_LOCK: &str = "tape lock";
/// Given to the loop as a model failure once the tape cannot go on.
pub const NOTE_TAPE_OVER: &str = "the tape is over";
pub const NOTE_TAPE_DIVERGED: &str = "the replay left the tape";
const DIVERGED_OUT: &str = "(the tape has no result for this call)";
const WANTED_REPLY: &str = "the loop asked the model, the tape has a tool result next";
const WANTED_TOOL: &str = "the loop ran a tool, the tape has a model reply next";

/// What a run's transcript held before its first turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Primer {
    Note { label: String, text: String },
    /// A command run before the loop (an approved call).
    Ran { label: String, out: String },
}

/// One thing the loop got from outside.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum TapeStep {
    Reply { text: String, cut: bool },
    InferError { error: String },
    /// `call` is the whole call as the loop read it.
    Tool { call: String, out: String },
    Approval { call: String, pending: PendingCall },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tape {
    pub version: u32,
    /// The agent's context limit: it sets what the transcript may hold.
    pub ctx_limit: i64,
    #[serde(default)]
    pub setup: Vec<Primer>,
    pub steps: Vec<TapeStep>,
    /// How the recorded run ended.
    pub end: RunEnd,
    /// The end a replay has to reach; `None` = the recorded one. A bench
    /// case for a fix sets this to what the run should have been.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<RunEnd>,
    /// Where the tape came from, for people.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl Tape {
    /// The end a replay is checked against.
    pub fn expected(&self) -> RunEnd {
        self.expect.unwrap_or(self.end)
    }
}

/// Collects what goes into a run's transcript before the loop starts, while
/// putting it there.
#[derive(Default)]
pub struct Setup(Vec<Primer>);

impl Setup {
    pub fn note(&mut self, work: &mut WorkLoop, label: &str, text: &str) {
        work.note(label, text);
        self.0.push(Primer::Note {
            label: label.to_owned(),
            text: text.to_owned(),
        });
    }

    pub fn ran(&mut self, work: &mut WorkLoop, label: &str, out: &str) {
        work.ran(label, out);
        self.0.push(Primer::Ran {
            label: label.to_owned(),
            out: out.to_owned(),
        });
    }
}

/// Passes everything to the real host and keeps what came back.
pub struct Recorder<'a> {
    host: &'a dyn LoopHost,
    steps: Mutex<Vec<TapeStep>>,
}

impl<'a> Recorder<'a> {
    pub fn new(host: &'a dyn LoopHost) -> Self {
        Self {
            host,
            steps: Mutex::default(),
        }
    }

    fn push(&self, step: TapeStep) {
        self.steps.lock().expect(TAPE_LOCK).push(step);
    }

    /// Model turns answered so far.
    pub fn turns(&self) -> usize {
        let steps = self.steps.lock().expect(TAPE_LOCK);
        let replies = steps.iter();
        replies
            .filter(|s| matches!(s, TapeStep::Reply { .. }))
            .count()
    }

    pub fn tape(self, ctx_limit: i64, setup: Setup, end: RunEnd) -> Tape {
        Tape {
            version: TAPE_VERSION,
            ctx_limit,
            setup: setup.0,
            steps: self.steps.into_inner().expect(TAPE_LOCK),
            end,
            expect: None,
            note: String::new(),
        }
    }
}

#[async_trait]
impl LoopHost for Recorder<'_> {
    fn cancelled(&self) -> bool {
        self.host.cancelled()
    }

    async fn prompt(&self, seen: &str) -> String {
        self.host.prompt(seen).await
    }

    async fn infer(&self, prompt: String) -> Result<ModelReply, String> {
        let reply = self.host.infer(prompt).await;
        self.push(match &reply {
            Ok(reply) => TapeStep::Reply {
                text: reply.text.clone(),
                cut: reply.cut,
            },
            Err(error) => TapeStep::InferError {
                error: error.clone(),
            },
        });
        reply
    }

    async fn exec(&self, call: ToolCall) -> ToolStep {
        let whole = format!("{call:?}");
        let step = self.host.exec(call).await;
        self.push(match &step {
            ToolStep::Output(out) => TapeStep::Tool {
                call: whole,
                out: out.clone(),
            },
            ToolStep::NeedsApproval(pending) => TapeStep::Approval {
                call: whole,
                pending: pending.clone(),
            },
        });
        step
    }

    async fn event(&self, kind: &str, text: &str) {
        self.host.event(kind, text).await;
    }

    async fn progress(&self, round: usize, label: &str, out: &str) {
        self.host.progress(round, label, out).await;
    }
}

/// A `LoopHost` that answers from a tape.
struct Player {
    steps: Mutex<VecDeque<TapeStep>>,
    /// The first place where the loop did not do what the tape holds.
    diverged: Mutex<Option<String>>,
    /// The recorded run was cancelled: so is the replay, once the tape is over.
    cancel_at_end: bool,
    over: AtomicBool,
}

impl Player {
    fn new(tape: &Tape) -> Self {
        Self {
            steps: Mutex::new(tape.steps.iter().cloned().collect()),
            diverged: Mutex::default(),
            cancel_at_end: tape.end == RunEnd::Cancelled,
            over: AtomicBool::new(tape.steps.is_empty()),
        }
    }

    fn next(&self) -> Option<TapeStep> {
        let mut steps = self.steps.lock().expect(TAPE_LOCK);
        let step = steps.pop_front();
        self.over.store(steps.is_empty(), Ordering::SeqCst);
        step
    }

    fn left(&self) -> usize {
        self.steps.lock().expect(TAPE_LOCK).len()
    }

    fn diverge(&self, why: String) {
        self.diverged.lock().expect(TAPE_LOCK).get_or_insert(why);
    }

    fn has_diverged(&self) -> bool {
        self.diverged.lock().expect(TAPE_LOCK).is_some()
    }
}

#[async_trait]
impl LoopHost for Player {
    fn cancelled(&self) -> bool {
        self.cancel_at_end && self.over.load(Ordering::SeqCst)
    }

    async fn prompt(&self, seen: &str) -> String {
        seen.to_owned()
    }

    async fn infer(&self, _: String) -> Result<ModelReply, String> {
        if self.has_diverged() {
            return Err(NOTE_TAPE_DIVERGED.to_owned());
        }
        match self.next() {
            Some(TapeStep::Reply { text, cut }) => Ok(ModelReply { text, cut }),
            Some(TapeStep::InferError { error }) => Err(error),
            Some(TapeStep::Tool { .. } | TapeStep::Approval { .. }) => {
                self.diverge(WANTED_REPLY.to_owned());
                Err(NOTE_TAPE_DIVERGED.to_owned())
            }
            None => Err(NOTE_TAPE_OVER.to_owned()),
        }
    }

    async fn exec(&self, call: ToolCall) -> ToolStep {
        let whole = format!("{call:?}");
        let (taped, step) = match self.next() {
            Some(TapeStep::Tool { call, out }) => (call, ToolStep::Output(out)),
            Some(TapeStep::Approval { call, pending }) => (call, ToolStep::NeedsApproval(pending)),
            Some(TapeStep::Reply { .. } | TapeStep::InferError { .. }) => {
                self.diverge(format!("{WANTED_TOOL}: {whole}"));
                return ToolStep::Output(DIVERGED_OUT.to_owned());
            }
            None => {
                self.diverge(format!("{NOTE_TAPE_OVER}, the loop went on with: {whole}"));
                return ToolStep::Output(DIVERGED_OUT.to_owned());
            }
        };
        if taped != whole {
            self.diverge(format!("the loop ran {whole} where the tape has {taped}"));
            return ToolStep::Output(DIVERGED_OUT.to_owned());
        }
        step
    }

    async fn event(&self, _: &str, _: &str) {}
    async fn progress(&self, _: usize, _: &str, _: &str) {}
}

/// What driving the loop from a tape gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Replay {
    /// How the replay ended.
    pub end: RunEnd,
    /// How the recorded run ended, and what the tape asks of a replay.
    pub recorded: RunEnd,
    pub expected: RunEnd,
    /// The expected end was reached without leaving the tape.
    pub passed: bool,
    /// Where the loop first did something else than the tape holds.
    pub diverged: Option<String>,
    pub steps_used: usize,
    pub steps_total: usize,
    /// The final answer, when the replay reached one.
    pub answer: Option<String>,
}

/// Drive the work loop from `tape` with today's code.
pub async fn replay(tape: &Tape) -> Replay {
    let mut work = WorkLoop::new(tape.ctx_limit);
    for primer in &tape.setup {
        match primer {
            Primer::Note { label, text } => {
                work.note(label, text);
            }
            Primer::Ran { label, out } => work.ran(label, out),
        }
    }
    let player = Player::new(tape);
    let end = work.drive(&player).await;
    let steps_total = tape.steps.len();
    let diverged = player.diverged.lock().expect(TAPE_LOCK).clone();
    let kind = end.kind();
    Replay {
        end: kind,
        recorded: tape.end,
        expected: tape.expected(),
        passed: kind == tape.expected() && diverged.is_none(),
        diverged,
        steps_used: steps_total - player.left(),
        steps_total,
        answer: match end {
            LoopEnd::Final(text) => Some(text),
            _ => None,
        },
    }
}
