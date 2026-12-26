//! The work loop of a sandbox card run, free of the board and the sandbox:
//! ask the model, run the one tool it calls, feed the result back, until it
//! gives its final answer. Everything outside (model, tools, card events)
//! sits behind [`LoopHost`], so `tests/harness_bench.rs` drives the very
//! same loop with scripted replies.

use std::time::Duration;

use async_trait::async_trait;

use crate::app::card_run::{
    CARD_ROUNDS_TOTAL, CHECKPOINT_EVENT, CHECKPOINT_MAX_CHARS, CHECKPOINT_PROMPT, MALFORMED_LABEL,
    MALFORMED_MAX, NEXT_STEP, REMINDER_LABEL, REMINDERS_MAX, REPEAT_LABEL, REPEAT_NOTE,
    RUN_EVENT_NOTE, RUN_EVENT_OUT, RUN_EVENT_TOOL, RepeatGuard, RepeatVerdict, RoundKind,
    TOOL_OUTPUT_MAX, WORK_REMINDER, call_label, checkpoint_block,
    is_final_answer, lenient_tool, retry_note, shows_commands, transcript_budget, truncate,
};
use crate::app::routine_run::{
    CONTINUE_HEAD, CONTINUE_MAX, CONTINUE_TAIL, NOTE_CALL_CUT, NOTE_CUT,
};
use crate::domain::{PendingCall, ToolCall};
use core_agent::podman::clip_middle;
use latenspace::ToolPruner;

/// How often a running model turn checks the cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(250);
/// Stands in for the output of a command that printed nothing.
pub const NOTE_SILENT_OK: &str = "(no output, the command succeeded)";
/// Fed back when one reply held several tool calls.
pub const NOTE_ONE_CALL: &str = "only the FIRST tool call of your reply was run; nothing else in it happened. Send the other calls one per reply.";
pub const DROPPED_HEAD: &str = "STEPS ALREADY DONE in this run (their output left your context; /context.md has it):\n";
/// Dropped steps listed at most (the newest), and how much of each.
pub const DROPPED_MAX: usize = 60;
pub const DROPPED_CHARS: usize = 120;

/// One model reply and whether it ran into the length limit.
#[derive(Debug, Clone, Default)]
pub struct ModelReply {
    pub text: String,
    pub cut: bool,
}

/// What one tool call produced.
pub enum ToolStep {
    Output(String),
    /// The policy asks and no human approved this exact call yet.
    NeedsApproval(PendingCall),
}

/// How the loop ended.
#[derive(Debug)]
pub enum LoopEnd {
    Final(String),
    Cancelled,
    /// The model could not be reached.
    Infer(String),
    Approval(PendingCall),
    RoundsOut,
    /// Going in circles.
    Stuck,
    /// Only tool calls that cannot be read.
    Malformed,
    /// Only empty replies.
    NoAnswer,
}

impl LoopEnd {
    /// The same end as it is recorded with the run.
    pub const fn kind(&self) -> task_rs::RunEnd {
        use task_rs::RunEnd;
        match self {
            Self::Final(_) => RunEnd::Final,
            Self::Cancelled => RunEnd::Cancelled,
            Self::Infer(_) => RunEnd::Infer,
            Self::Approval(_) => RunEnd::Approval,
            Self::RoundsOut => RunEnd::RoundsOut,
            Self::Stuck => RunEnd::Stuck,
            Self::Malformed => RunEnd::Malformed,
            Self::NoAnswer => RunEnd::NoAnswer,
        }
    }
}

/// What the loop needs from the outside.
#[async_trait]
pub trait LoopHost: Send + Sync {
    fn cancelled(&self) -> bool;
    /// The whole prompt for a turn; `seen` is the transcript so far.
    async fn prompt(&self, seen: &str) -> String;
    async fn infer(&self, prompt: String) -> Result<ModelReply, String>;
    async fn exec(&self, call: ToolCall) -> ToolStep;
    async fn event(&self, kind: &str, text: &str);
    async fn progress(&self, round: usize, label: &str, out: &str);
}

/// What one reply asks for.
enum Reply {
    Call { call: ToolCall, more: bool },
    /// A tool was offered that cannot be read; the note says why.
    Malformed(String),
    /// Nothing done yet, nothing said, or only the next step announced.
    Nudge,
    Final(String),
    Empty,
}

/// What the model has seen and done so far in this run.
pub struct WorkLoop {
    transcript: ToolPruner,
    checkpoint: String,
    /// Tool calls since the last checkpoint: transcript entry and label.
    steps: Vec<(u64, String)>,
    repeats: RepeatGuard,
    /// The last command taken from a code block instead of a tool line.
    shown: Option<ToolCall>,
    /// Replies without a call / with an unreadable one, since the last call.
    nudges: usize,
    malformed: usize,
    acted: bool,
}

impl WorkLoop {
    /// `ctx_limit` = the agent's context limit in tokens.
    pub fn new(ctx_limit: i64) -> Self {
        Self {
            transcript: ToolPruner::with_counter(
                ToolPruner::new(transcript_budget(ctx_limit)),
                Box::new(modelless::policy::token_count),
            ),
            checkpoint: String::new(),
            steps: Vec::new(),
            repeats: RepeatGuard::default(),
            shown: None,
            nudges: 0,
            malformed: 0,
            acted: false,
        }
    }

    /// Puts a block the model should see into the transcript.
    pub fn note(&mut self, label: &str, text: &str) -> u64 {
        self.transcript.append(
            &clip_middle(label, TOOL_OUTPUT_MAX),
            &clip_middle(text, TOOL_OUTPUT_MAX),
        )
    }

    /// Records a finished tool call.
    pub fn ran(&mut self, label: &str, out: &str) {
        self.acted = true;
        self.nudges = 0;
        self.malformed = 0;
        let id = self.note(label, out);
        let line = label.lines().next().unwrap_or_default();
        self.steps.push((id, truncate(line, DROPPED_CHARS)));
    }

    /// Everything the next prompt shows of the run so far.
    pub fn seen(&mut self) -> String {
        format!(
            "{}{}{}",
            checkpoint_block(&self.checkpoint),
            self.dropped_steps(),
            self.transcript.render()
        )
    }

    /// Steps whose output was evicted, by name: the model must not redo them.
    fn dropped_steps(&self) -> String {
        let steps = self.steps.iter();
        let dropped: Vec<&str> = steps
            .filter(|(id, _)| !self.transcript.holds(*id))
            .map(|(_, label)| label.as_str())
            .collect();
        if dropped.is_empty() {
            return String::new();
        }
        let newest = &dropped[dropped.len().saturating_sub(DROPPED_MAX)..];
        format!("{DROPPED_HEAD}- {}\n\n", newest.join("\n- "))
    }

    pub async fn drive(&mut self, host: &dyn LoopHost) -> LoopEnd {
        for round in 0..CARD_ROUNDS_TOTAL {
            if host.cancelled() {
                return LoopEnd::Cancelled;
            }
            if RoundKind::of(round) == RoundKind::Checkpoint {
                self.take_checkpoint(host).await;
                if host.cancelled() {
                    return LoopEnd::Cancelled;
                }
            }
            let seen = self.seen();
            let mut prompt = host.prompt(&seen).await;
            if self.acted {
                prompt.push_str(NEXT_STEP);
            }
            let reply = whole_reply(host, prompt).await;
            if host.cancelled() {
                return LoopEnd::Cancelled;
            }
            let reply = match reply {
                Ok(reply) => reply,
                Err(e) => return LoopEnd::Infer(e),
            };
            let (call, more) = match self.read(&reply) {
                Reply::Call { call, more } => (call, more),
                Reply::Malformed(note) => {
                    self.malformed += 1;
                    self.note(MALFORMED_LABEL, &note);
                    host.event(RUN_EVENT_NOTE, &note).await;
                    if self.malformed >= MALFORMED_MAX {
                        return LoopEnd::Malformed;
                    }
                    continue;
                }
                Reply::Nudge => {
                    self.nudges += 1;
                    self.note(REMINDER_LABEL, ToolCall::visible(&reply.text));
                    self.note(REMINDER_LABEL, WORK_REMINDER);
                    continue;
                }
                Reply::Final(text) => return LoopEnd::Final(text),
                Reply::Empty => return LoopEnd::NoAnswer,
            };
            let label = call_label(&call);
            // The label leaves file content out; a repeat is the whole call.
            let whole_call = format!("{call:?}");
            let shell = matches!(call, ToolCall::Shell(_) | ToolCall::AgentRun { .. });
            let out = match host.exec(call).await {
                ToolStep::Output(out) if shell && out.trim().is_empty() => {
                    NOTE_SILENT_OK.to_owned()
                }
                ToolStep::Output(out) => out,
                ToolStep::NeedsApproval(pending) => return LoopEnd::Approval(pending),
            };
            self.ran(&label, &out);
            host.event(RUN_EVENT_TOOL, &label).await;
            host.event(RUN_EVENT_OUT, &out).await;
            host.progress(round, &label, &out).await;
            if more {
                self.note(REPEAT_LABEL, NOTE_ONE_CALL);
            }
            match self.repeats.observe(&whole_call, &out) {
                RepeatVerdict::Fine => {}
                RepeatVerdict::Warn => {
                    self.note(REPEAT_LABEL, REPEAT_NOTE);
                }
                RepeatVerdict::Stuck => return LoopEnd::Stuck,
            }
        }
        LoopEnd::RoundsOut
    }

    fn read(&mut self, reply: &ModelReply) -> Reply {
        let text = &reply.text;
        if let Some(found) = ToolCall::find(text) {
            if reply.cut && !found.closed {
                return Reply::Malformed(NOTE_CALL_CUT.to_owned());
            }
            let more = ToolCall::parse(found.rest).is_some_and(|next| next != found.call);
            return Reply::Call {
                call: found.call,
                more,
            };
        }
        if ToolCall::offers(text) {
            return Reply::Malformed(match reply.cut {
                true => NOTE_CALL_CUT.to_owned(),
                false => retry_note(text),
            });
        }
        // A summary may show a command ("run it with …"): once the agent has
        // acted, the same shown command again is the answer, not a call.
        if let Some(call) = lenient_tool(text)
            && !(self.acted && (shows_commands(text) || self.shown.as_ref() == Some(&call)))
        {
            self.shown = Some(call.clone());
            return Reply::Call { call, more: false };
        }
        if !is_final_answer(ToolCall::visible(text), self.acted) && self.nudges < REMINDERS_MAX {
            return Reply::Nudge;
        }
        match ToolCall::visible(text).trim() {
            "" => Reply::Empty,
            answer if reply.cut => Reply::Final(format!("{answer}{NOTE_CUT}")),
            answer => Reply::Final(answer.to_owned()),
        }
    }

    /// An empty, failed or tool-shaped answer keeps the earlier checkpoint;
    /// a note that names its next call is still a note.
    async fn take_checkpoint(&mut self, host: &dyn LoopHost) {
        let seen = self.seen();
        let mut ask = host.prompt(&seen).await;
        ask.push_str(CHECKPOINT_PROMPT);
        let Ok(reply) = infer(host, ask).await else {
            return;
        };
        let note = ToolCall::visible(&reply.text).trim();
        let only_a_call = ToolCall::find(note).is_some_and(|f| {
            note.len() - f.rest.len() <= note.lines().next().unwrap_or_default().len()
        });
        if note.is_empty() || only_a_call || note.starts_with(INVOKE_TAG) {
            return;
        }
        self.checkpoint = truncate(note, CHECKPOINT_MAX_CHARS);
        // the note now stands for the steps that left the transcript
        let transcript = &self.transcript;
        self.steps.retain(|(id, _)| transcript.holds(*id));
        let event = format!("{CHECKPOINT_EVENT}{}", self.checkpoint);
        host.event(RUN_EVENT_NOTE, &event).await;
    }
}

const INVOKE_TAG: &str = "<invoke";
const NOTE_CANCELLED: &str = "cancelled";

/// One model turn, dropped as soon as the run is cancelled.
async fn infer(host: &dyn LoopHost, prompt: String) -> Result<ModelReply, String> {
    let mut turn = host.infer(prompt);
    loop {
        match tokio::time::timeout(CANCEL_POLL, &mut turn).await {
            Ok(reply) => return reply,
            Err(_) if host.cancelled() => return Err(NOTE_CANCELLED.to_owned()),
            Err(_) => {}
        }
    }
}

/// One model turn; a reply cut at the length limit is asked to go on (up to
/// [`CONTINUE_MAX`] times) unless its tool call is already complete.
async fn whole_reply(host: &dyn LoopHost, prompt: String) -> Result<ModelReply, String> {
    let mut reply = infer(host, prompt.clone()).await?;
    for _ in 0..CONTINUE_MAX {
        if !reply.cut || has_whole_call(&reply.text) || ToolCall::visible(&reply.text).is_empty() {
            break;
        }
        let ask = format!("{prompt}{CONTINUE_HEAD}{}{CONTINUE_TAIL}", reply.text);
        // what is there so far is judged as cut when the rest never comes
        let Ok(more) = infer(host, ask).await else {
            break;
        };
        reply.text.push_str(&more.text);
        reply.cut = more.cut;
    }
    reply.cut = reply.cut && !has_whole_call(&reply.text);
    Ok(reply)
}

/// The reply went on after its first tool call, so that call is complete.
fn has_whole_call(text: &str) -> bool {
    ToolCall::find(text)
        .is_some_and(|f| f.closed && (!f.rest.is_empty() || text.ends_with(INVOKE_END)))
}

const INVOKE_END: &str = "</invoke>";
