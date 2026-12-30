//! Runs a card's assigned agent: the agent config (persona, instruction,
//! output format) is prepended to the card's title/description and submitted
//! to the model; the run ledger is merged into the card's agent state.
//!
//! Sandbox mode: when a [`WorkTree`] is wired in and the card pins a sandbox
//! image OR its agent may use the shell, the run executes in a real manager task slot
//! (the model runs shell commands and writes files via toolcalls); the
//! terminal output lands on the card as a comment.

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::domain::CancelFlag;

use manager_rs::manager::{Manager, TaskOutcome};
use task_rs::store::{CardRow, RunRecordNew, StoreError};
use task_rs::{
    AgentConfigRow, Decision, PermTool, Permissions, RepoUrl, RunEnd, RunFacts, SkillRow,
    TaskStatus,
};

use crate::domain::valueobject::rate_limit::RATE_LIMIT_WAIT_BUDGET_SECS;
use crate::domain::valueobject::tool_set::ToolKind;
use crate::domain::valueobject::{MemName, MemScope, RateLimit};
use crate::domain::{CardMove, PendingCall, PermissionGate, ToolCall, ToolSet};
use crate::infra::mem_notes::MemNotes;
use crate::infra::{card_workspace, run_tapes, workspace_seed};
use crate::port::outbound::{Inference, MemNoteStore, ModelEngines};
use latenspace::{JsonStuck, check_json, repair_prompt};

use super::routine_run::CUT_MARGIN_TOKENS;
use super::run_tape::{Recorder, Setup, Tape};
use super::score_loop::{JudgeTools, Landing, Plan};
use super::task::TaskApp;
use super::work_loop::{LoopEnd, LoopHost, ModelReply, ToolStep, WorkLoop};

pub const RUN_KEY: &str = "run";
pub const RUN_PROGRESS_KEY: &str = "progress";
pub const MOVE_POSITION_TOP: i32 = 0;
pub const NOTE_NO_AGENT: &str = "no agent assigned to the card";
pub const NOTE_RUN_CANCELLED: &str = "run cancelled by user";
pub const NOTE_NO_ENGINE: &str = "no inference engine configured";
pub const INFER_MAX_TOKENS: usize = 1024;
pub const OUTPUT_PREVIEW_MAX: usize = 400;
pub const PROMPT_PERSONA: &str = "persona: ";
pub const PROMPT_INSTRUCTION: &str = "instruction: ";
pub const PROMPT_OUTPUT: &str = "output format: ";
pub const PROMPT_TASK: &str = "\n\ntask:\n";
pub const PROMPT_SKILLS: &str = "\n\nproject skills:\n";
pub const TEXT_SEP: &str = "\n\n";
/// Per-skill body cap so a long skill sheet cannot eat the prompt budget.
pub const MAX_SKILL_CHARS: usize = 6000;
/// Sandbox runs need far more turns than chat (explore, edit several files,
/// verify) — chat's TOOL_ROUNDS_MAX starves them. This is ONE leg: when it
/// is used up the agent writes a checkpoint and the run goes on by itself.
pub const CARD_TOOL_ROUNDS: usize = 24;
/// Legs a run may take before it is failed as never finishing — the only
/// stop besides "done", a cancel, an approval wait and the repeat guard.
pub const CARD_LEGS_MAX: usize = 8;
pub const CARD_ROUNDS_TOTAL: usize = CARD_TOOL_ROUNDS * CARD_LEGS_MAX;
/// Ends the work prompt once this run did something: without it the last thing
/// the model reads is raw tool output, and a finished task was checked again and
/// again. Not before: a new question must not be answered from old outputs.
pub const NEXT_STEP: &str = "\n\nNOW: if the outputs above show that the task is done, reply with your final summary (no tool line). Do not check again what they already show. Otherwise reply with the ONE next tool call.\n";
/// Asked at the end of each leg. The answer stays at the top of the
/// transcript for the rest of the run, so pruned tool outputs cost nothing.
pub const CHECKPOINT_PROMPT: &str = "\n\nCHECKPOINT: you have worked for a while and older steps are about to leave your context. Reply with NO tool line — only a short progress note for yourself: (1) what is DONE (file paths, branch names, URLs, ids), (2) what is LEFT, (3) the exact NEXT step. Include everything from the earlier checkpoint that still matters; it is replaced by this one. The full log stays in /context.md.";
pub const CHECKPOINT_LABEL: &str =
    "PROGRESS CHECKPOINT (your own note from earlier in this run; continue from its NEXT step)";
pub const CHECKPOINT_MAX_CHARS: usize = 3000;
pub const CHECKPOINT_EVENT: &str = "checkpoint: ";
/// The same call with the same result this many times in a row: the model
/// is told once …
pub const REPEAT_WARN: usize = 3;
/// … and at this many the run is failed as stuck instead of burning legs.
pub const REPEAT_MAX: usize = 6;
pub const REPEAT_LABEL: &str = "system";
pub const REPEAT_NOTE: &str = "you ran this exact call several times in a row with the same result. Repeating it changes nothing: do a DIFFERENT step, or if the task is done reply with the final summary (no tool line).";
pub const NOTE_STUCK: &str =
    "\n\nrun ended: the agent kept repeating the same call with the same result";

pub const NOTE_MALFORMED_OUT: &str =
    "\n\nrun ended: the agent kept sending tool calls that cannot be read";
pub const NOTE_NO_ANSWER: &str = "\n\nrun ended: the agent kept sending empty replies";
/// Unreadable tool calls in a row before the run is failed.
pub const MALFORMED_MAX: usize = 5;

/// What the work loop does before a round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundKind {
    /// Straight to the next tool round.
    Work,
    /// A leg just ended: take a checkpoint first.
    Checkpoint,
}

impl RoundKind {
    pub const fn of(round: usize) -> Self {
        if round > 0 && round.is_multiple_of(CARD_TOOL_ROUNDS) {
            Self::Checkpoint
        } else {
            Self::Work
        }
    }
}

/// What a repeated call means for the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatVerdict {
    Fine,
    Warn,
    Stuck,
}

/// Longest cycle of calls watched for (`A B C D A B C D …`).
pub const REPEAT_CYCLE_MAX: usize = 4;
/// Waiting for something outside (`sleep 60; gh run view 7`) repeats by
/// design: such a call may run this many times before it counts as stuck.
pub const REPEAT_WAIT_MAX: usize = 20;
const WAIT_WORD: &str = "sleep ";

/// Spots a run going in circles: the same (call, result) again and again,
/// alone or as a short cycle of calls.
#[derive(Debug, Default)]
pub struct RepeatGuard {
    /// Newest last, only as many as the longest watched cycle needs.
    seen: VecDeque<(String, String)>,
    /// Per cycle length: calls in a row equal to the one a cycle earlier.
    matched: [usize; REPEAT_CYCLE_MAX],
}

impl RepeatGuard {
    /// `call` must hold the whole call: a file written again with other
    /// content is a new step.
    pub fn observe(&mut self, call: &str, out: &str) -> RepeatVerdict {
        let now = (call.to_owned(), without_timings(out));
        let max = if call.contains(WAIT_WORD) {
            REPEAT_WAIT_MAX
        } else {
            REPEAT_MAX
        };
        let mut verdict = RepeatVerdict::Fine;
        for (i, matched) in self.matched.iter_mut().enumerate() {
            let cycle = i + 1;
            let before = self.seen.len().checked_sub(cycle);
            let same = before.is_some_and(|at| self.seen[at] == now);
            *matched = if same { *matched + 1 } else { 0 };
            let calls = *matched + cycle;
            if calls >= cycle * max {
                verdict = RepeatVerdict::Stuck;
            } else if same && calls == cycle * REPEAT_WARN && verdict == RepeatVerdict::Fine {
                verdict = RepeatVerdict::Warn;
            }
        }
        self.seen.push_back(now);
        if self.seen.len() > REPEAT_CYCLE_MAX {
            self.seen.pop_front();
        }
        verdict
    }
}

/// `out` with run times (`0.12s`, `3.4ms`) blanked: a test run that fails
/// the same way takes a slightly different time each round.
fn without_timings(out: &str) -> String {
    let is_time = |word: &str| {
        let word = word.trim_end_matches(['.', ',', ')', ';']);
        let number = word.strip_suffix("ms").or_else(|| word.strip_suffix('s'));
        number.is_some_and(|n| n.contains('.') && n.trim_start_matches('(').parse::<f64>().is_ok())
    };
    out.split(' ')
        .map(|w| if is_time(w.trim_end()) { "" } else { w })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The checkpoint block that opens the transcript (empty before the first).
pub fn checkpoint_block(checkpoint: &str) -> String {
    if checkpoint.trim().is_empty() {
        String::new()
    } else {
        format!("{CHECKPOINT_LABEL}:\n{}{TEXT_SEP}", checkpoint.trim())
    }
}

/// Fed back to the model when it offers a tool that does not parse, so the
/// run retries with a well-formed call instead of dead-ending.
pub const CARD_TOOL_MALFORMED: &str = "malformed tool call: nothing was run. Every tool line MUST start with exactly 'TOOL: ' at the start of a line, e.g. `TOOL: SHELL cargo check`, or use a full <invoke name=\"...\"> block with every required <parameter name=\"...\">. Repeat the call well-formed.";

/// What the work loop does with one model reply: run the parsed tool,
/// retry once on a malformed tool offer, or take the text as the final
/// answer.
pub enum WorkStep {
    Tool(ToolCall),
    Retry,
    Final(String),
}

pub fn work_step(reply: String) -> WorkStep {
    match ToolCall::parse(&reply) {
        Some(call) => WorkStep::Tool(call),
        None if ToolCall::offers(&reply) => WorkStep::Retry,
        None => WorkStep::Final(reply),
    }
}
pub const WORK_MAX_TOKENS: usize = 2048;
pub const TOOL_OUTPUT_MAX: usize = 2000;
pub const OUTPUT_COMMENT_MAX: usize = 8000;
pub const SLOT_KEY_SEP: char = manager_rs::manager::TASK_KEY_SEP;
pub const NOTE_SPAWN_ERR: &str = "work tree spawn failed: ";
pub const NOTE_WRITE_ERR: &str = "file write failed: ";
pub const NOTE_JOIN: &str = "manager task panicked";
pub const DENIED_NOTE: &str = "tool denied in a card run: use SHELL, AGENT_RUN or the coding write_file block, or the memory block";
pub const TOOL_HINT: &str = "You are working alone in a sandboxed work tree. Do the task with real commands and files, one tool call per reply. Every tool line MUST start with exactly 'TOOL: ' — a line that only says 'SHELL ...' is NOT a tool call and ends the run:\n- TOOL: SHELL <cmd> - run a shell command in the work tree\n- TOOL: AGENT_RUN <cmd> - run a shell command in the work tree (alias)\n- coding block: <invoke name=\"coding\"><parameter name=\"path\">rel/path</parameter><parameter name=\"code\">file content</parameter></invoke>\nKeep working until the task is really finished and checked — you have plenty of steps and nobody is there to answer questions, so never stop to ask or to report partial progress. When done, reply with a final text summary (no tool line); it is posted to the card together with the terminal output.\n";
/// Prepended to the clone so a private repository fails at once instead of
/// waiting for a password nobody types.
const CLONE_CMD: &str = "GIT_TERMINAL_PROMPT=0 git clone --filter=blob:none";
const GIT_DIR: &str = ".git";
pub const NOTE_CLONE_ERR: &str = "the project's repository could not be cloned: ";
pub const NOTE_CLONE_OFFLINE: &str = "the project has a repository but this agent has no internet — open the card and press \"turn on git\" under git access, then run again";
const CLONED_EVENT: &str = "repository cloned: ";

/// Prompt line for a run that starts with the project's repository.
pub fn repo_hint(repo: &RepoUrl) -> String {
    let (url, dir) = (repo.as_str(), repo.dir());
    format!(
        "REPOSITORY: this project works on {url}. It is ALREADY cloned in `{dir}/` — do not clone it again. The task is about this repository unless it says otherwise: start with `cd {dir} && git status`, read its AGENTS.md / README, and put file paths under `{dir}/` in coding blocks.\n"
    )
}

/// Env var that signs git and gh in to GitHub (docs/github-agent.md).
pub const GITHUB_TOKEN_VAR: &str = "GH_TOKEN";
pub const GIT_LOCAL_HINT: &str = "GIT: `git` works on files in the work tree, but clone/fetch/push cannot work without internet. If the task needs a remote repository, say in your summary that this agent needs the `Network` permission (card → git access).\n";
pub const GIT_READ_HINT: &str = "GIT: `git` and `gh` are installed. When the task is about a repository, clone it FIRST (`git clone https://github.com/<owner>/<repo>.git`) and work inside it — never write from memory what the repository should contain. No GitHub account is connected, so only public repositories can be read and nothing can be pushed; say so in your summary when the task needs a push. Every command starts in the work tree root: use `cd <repo> && <cmd>`.\n";
pub const GIT_FULL_HINT: &str = "GIT: `git` and `gh` are installed and signed in to GitHub. When the task is about a repository: (1) clone it FIRST (`git clone https://github.com/<owner>/<repo>.git`; `gh repo list` finds it when the task gives only a name), (2) read its AGENTS.md / README and create a branch, (3) edit, build and test, (4) commit, `git push -u origin <branch>` and open a pull request with `gh pr create`. The work tree stays on this card only: nobody sees work that is not pushed. Never push to the default branch and never force-push unless the task says so. Every command starts in the work tree root: use `cd <repo> && <cmd>`. Keep commit messages on one line without `;`, `|` or `&`; for longer text write a file and use `git commit -F <file>` / `gh pr create --body-file <file>`. Name the branch and the pull request URL in your summary.\n";

/// What an agent can do with git in this run, from its network rule and its
/// env vars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitAccess {
    /// No internet: local git only.
    Local,
    /// Internet but no GitHub account: public repositories, read-only.
    Read,
    /// Internet and a GitHub token: clone, push, pull requests.
    Full,
}

impl GitAccess {
    pub fn of(cfg: &AgentConfigRow, network: bool) -> Self {
        let signed_in = cfg.env().names().contains(&GITHUB_TOKEN_VAR);
        match (network, signed_in) {
            (false, _) => Self::Local,
            (true, false) => Self::Read,
            (true, true) => Self::Full,
        }
    }

    pub const fn hint(self) -> &'static str {
        match self {
            Self::Local => GIT_LOCAL_HINT,
            Self::Read => GIT_READ_HINT,
            Self::Full => GIT_FULL_HINT,
        }
    }
}

/// Appended to the work prompt so the model never burns rounds on downloads
/// that cannot work (or knows they can).
pub const NETWORK_OFF: &str = "NETWORK: this sandbox has NO internet access (the agent's permission rules do not allow `Network`). Do not try to download packages or fetch URLs; work with what is in the work tree.\n";
pub const NETWORK_ON: &str =
    "NETWORK: this sandbox has internet access (allowed by the agent's `Network` rule).\n";
/// Where finished media goes: the work tree is scanned after the run and
/// image/video/HTML files are kept (see `app::artifact`); people view them
/// on the card and the Artifacts page. Nothing else leaves the sandbox.
pub const OUTPUT_FILES_HINT: &str = "OUTPUT FILES: save every result file people should see (png/jpg/gif/webp/svg images, mp4/webm videos up to 64 MB, html pages) inside the work tree. After the run they are kept and shown on this card and on the Artifacts page; everything else stays private to this card. In your final summary name each output file by its path. Never claim a file is in the cloud or behind a link you did not create.\n";
pub const NOTE_TRANSCRIPT: &str = "\n\nlast steps:\n";
pub const TRANSCRIPT_TAIL_MAX: usize = 2000;
/// Token budget for the work-loop transcript: the kat pruner evicts cold,
/// old tool outputs first instead of letting round 24 carry rounds 1..24.
pub const TRANSCRIPT_BUDGET_MIN: usize = latenspace::kat_tool_call::PRUNER_DEFAULT_BUDGET;
pub const TRANSCRIPT_BUDGET_MAX: usize = 16384;
/// The transcript gets one part in this many of the agent's context limit.
const TRANSCRIPT_CTX_SHARE: usize = 8;

/// Transcript budget for an agent's context limit (tokens).
pub fn transcript_budget(ctx_limit: i64) -> usize {
    (usize::try_from(ctx_limit).unwrap_or_default() / TRANSCRIPT_CTX_SHARE)
        .clamp(TRANSCRIPT_BUDGET_MIN, TRANSCRIPT_BUDGET_MAX)
}
pub const NOTE_ROUNDS_OUT: &str = "\n\nrun ended: out of tool rounds before the agent finished";
/// Card agent_state key: calls a human approved once for the next run.
pub const APPROVED_CALLS_KEY: &str = "approved_calls";
pub const NOTE_WAITING_APPROVAL: &str = "waiting for approval: ";
pub const NOTE_APPROVAL_DENIED: &str = "approval denied: ";

/// `run_events.kind` values: the full agent stream (generation, tool calls,
/// command output, retries) persisted per card.
pub const RUN_EVENT_RUN: &str = "run";
pub const RUN_EVENT_GEN: &str = "gen";
pub const RUN_EVENT_TOOL: &str = "tool";
pub const RUN_EVENT_OUT: &str = "out";
pub const RUN_EVENT_RETRY: &str = "retry";
pub const RUN_EVENT_NOTE: &str = "note";
/// How a run ended, one kind each so a history shows the right state. Rows
/// written before these existed say `final` for every ending.
pub const RUN_EVENT_DONE: &str = "done";
pub const RUN_EVENT_FAILED: &str = "failed";
pub const RUN_EVENT_WAITING: &str = "waiting";
/// What a person did to start the next run: wrote a message / allowed a call.
pub const RUN_EVENT_ASK: &str = "ask";
pub const RUN_EVENT_ALLOWED: &str = "allowed";
/// Longest follow-up message (chars).
pub const MESSAGE_MAX_CHARS: usize = 8000;
pub const FOLLOW_UP_HEADING: &str = "NEW MESSAGE from the person — do ONLY this now. The request above is what the card was about before: it is already handled, do not redo it and do not undo later changes to match it. The files and commits of the earlier runs are still in your work tree.\n";

/// Retry-with-context: a fresh run primed with the prior run's event stream.
pub const CONTEXT_HEADING: &str = "PREVIOUS ATTEMPT CONTEXT: a prior run of this card produced the events below (its final failure included). Use them as context and continue or complete the task.\n";
pub const CONTEXT_LABEL: &str = "previous run";
/// Transcript label for the archived context of this card's last session.
pub const SESSION_CONTEXT_LABEL: &str = "previous session context";
/// Transcript label of the note that the chat's files were copied in.
pub const SEED_LABEL: &str = "files from the chat";
/// Most of a previous session's context.md fed into a new run (chars,
/// kept from the end — the latest steps matter most).
pub const SESSION_CONTEXT_MAX_CHARS: usize = 8000;
/// Prompt line telling the agent where its live context is.
/// Language rule of every sandbox card run: Rust first. The default sandbox
/// image ships `rustc` + `cargo`; other languages are the fallback.
pub const ENV_HINT_PREFIX: &str = "ENV: these environment variables are set for every SHELL command in your sandbox (read them as `$NAME`; never print their values): ";
pub const ENV_HINT_SUFFIX: &str = "\n";
pub const RUST_FIRST_HINT: &str = "SCRIPTS: when the task needs a script or a helper program, write it in Rust FIRST — one file compiled with `rustc --edition 2021 -O -o tool tool.rs && ./tool` (std only, works offline), or a cargo project when it needs crates (crates need internet). Use bash only to chain a few commands. Reach for Python/Node/other languages only when the task names that language or Rust cannot do it, and say why in your summary.\n";

pub const CONTEXT_FILE_HINT: &str = "CONTEXT: /context.md (read-only) holds this sandbox's commands and results so far — `cat /context.md` to re-read it.\n";
pub const CONTEXT_EVENT_MAX: usize = 1500;
pub const RETRY_CONTEXT_EVENTS: i64 = 40;

/// Append one full-text run event and publish the board event so open cards
/// stream it live over the websocket.
async fn log_event(app: &TaskApp, card_id: i64, kind: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    if app
        .store
        .insert_run_event(card_id, kind, text)
        .await
        .is_ok()
    {
        crate::app::events::publish(crate::app::events::EventKind::Card);
    }
}
/// Bare verb lines accepted as tool calls when the model skipped the exact
/// `TOOL: ` prefix (work runs only; chat keeps strict parsing).
pub const LENIENT_TOOLS: [&str; 2] = ["SHELL", "AGENT_RUN"];
pub const LENIENT_PREFIX: &str = "TOOL: ";
pub const REMINDER_LABEL: &str = "assistant";
pub const MALFORMED_LABEL: &str = "malformed";
/// No-tool replies tolerated before the run ends: one strict reminder per
/// reply. Small models often need a second nudge before they emit a tool
/// line, and each extra nudge is cheaper than a wasted failed run.
pub const REMINDERS_MAX: usize = 2;
/// Endings of a reply that announces the next step instead of finishing.
const ANNOUNCES: [&str; 3] = [":", "...", "…"];
pub const WORK_REMINDER: &str = "Your reply contained no tool call and no code, so nothing was done. You MUST reply with a line starting exactly `TOOL: ` (e.g. `TOOL: SHELL <cmd>`), or a coding block, to act on the work tree. Plain explanations are NOT accepted before the work is done. Only when the task is finished, or needs nothing but a written answer, repeat your full final answer.";
pub const PATH_ESCAPE: &str = "path escape rejected: ";
/// MEMORY in a card run: share keeps the note for the project, own keeps it
/// in this card's work tree.
pub const CARD_MEMORY_HINT: &str = "- memory block: <invoke name=\"memory\"><parameter name=\"scope\">share or own</parameter><parameter name=\"name\">short-name</parameter><parameter name=\"text\">markdown</parameter></invoke> — share = keep for the whole project (mem_share; never secrets), own = this card only\n";

/// Optional work-tree dependency: wraps the manager so card runs execute in
/// a real sandboxed work tree instead of pure text inference.
pub struct WorkTree {
    manager: Arc<Manager>,
}

impl WorkTree {
    pub fn new(manager: Arc<Manager>) -> Self {
        Self { manager }
    }

    /// Starts the slot; returns the folder its commands run in, so files
    /// written there are the ones the agent's shell (and git) sees.
    pub async fn spawn_task(
        &self,
        agent: &str,
        slot: &str,
        task: &str,
        image: Option<String>,
    ) -> Result<PathBuf, String> {
        let (m, agent, slot, task) = (
            self.manager.clone(),
            agent.to_owned(),
            slot.to_owned(),
            task.to_owned(),
        );
        tokio::task::spawn_blocking(move || {
            // A leftover slot from an earlier run of this card starts fresh.
            if m.snapshot().iter().any(|a| a.agent == slot) {
                let _ = m.finish(&slot);
            }
            // The manager composes the slot key as agent#task itself.
            m.spawn_task(&agent, &task, image.as_deref())?;
            m.workspace(&slot)
        })
        .await
        .map_err(|_| NOTE_JOIN.to_owned())?
    }

    /// Hands the agent's env vars to every later command of the slot.
    pub fn set_env(&self, slot: &str, env: Vec<(String, String)>) -> Result<(), String> {
        self.manager.set_env(slot, env)
    }

    /// Runs one command in the slot; `network` = outbound internet (only
    /// when the agent's policy has a `Network` allow rule).
    pub async fn run(&self, slot: &str, cmd: &str, network: bool) -> Result<String, String> {
        let (m, slot, cmd) = (self.manager.clone(), slot.to_owned(), cmd.to_owned());
        tokio::task::spawn_blocking(move || {
            if network {
                m.run_with_network(&slot, &cmd)
            } else {
                m.run(&slot, &cmd)
            }
        })
        .await
        .map_err(|_| NOTE_JOIN)?
    }

    pub async fn finish(&self, slot: &str) -> Result<TaskOutcome, String> {
        let (m, slot) = (self.manager.clone(), slot.to_owned());
        tokio::task::spawn_blocking(move || m.finish(&slot))
            .await
            .map_err(|_| NOTE_JOIN.to_owned())?
    }
}

/// Manager slot identity of a sandbox run: slot key `agent#<card_id>`,
/// task string `<card_id>`, and the card-pinned sandbox image (`None`: the
/// agent's cached image, else the default sandbox image).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxRun {
    pub slot: String,
    pub agent: String,
    pub task: String,
    /// Card-pinned image; `None` = the agent's own image (its cache, else the
    /// default sandbox image, which ships git, gh, cargo and a browser).
    pub image: Option<String>,
    /// Outbound internet for the run's commands (policy `Network` rule).
    pub network: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunMode {
    Text,
    Work(SandboxRun),
}

/// Where a card's run happens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunPlace {
    /// Model text only: no shell, git or network.
    Text,
    /// The agent's sandbox; `image` is the card's pin, `None` = the agent's
    /// cached image, else the default sandbox image.
    Sandbox { image: Option<String> },
}

/// A card with a pinned image runs in the sandbox, and so does a card whose
/// agent has GitHub connected (`GH_TOKEN`): git and `gh` exist only there,
/// so without it a connected agent could never push (nothing ever reached
/// the agent's GitHub account while every card ran as text).
pub fn run_place(card_image: Option<&str>, agent_env: &task_rs::AgentEnv) -> RunPlace {
    let pinned = card_image.map(str::trim).filter(|i| !i.is_empty());
    match pinned {
        Some(image) => RunPlace::Sandbox {
            image: Some(image.to_owned()),
        },
        None if agent_env.names().contains(&task_rs::GitEnv::Token.name()) => {
            RunPlace::Sandbox { image: None }
        }
        None => RunPlace::Text,
    }
}

/// Sandbox mode when a work tree is wired and [`run_place`] says so, or the
/// agent may use the shell: no image needs to be set for an agent to run
/// commands and git. Text inference is left for agents without a shell.
pub fn select_mode(has_work_tree: bool, card: &CardRow, cfg: Option<&AgentConfigRow>) -> RunMode {
    let (true, Some(agent)) = (has_work_tree, card.agent_name.as_deref()) else {
        return RunMode::Text;
    };
    let env = cfg.map(AgentConfigRow::env).unwrap_or_default();
    let image = match run_place(card.image.as_deref(), &env) {
        RunPlace::Sandbox { image } => image,
        RunPlace::Text if cfg.is_some_and(may_use_shell) => None,
        RunPlace::Text => return RunMode::Text,
    };
    RunMode::Work(SandboxRun {
        slot: slot_key(agent, card.id),
        agent: agent.to_owned(),
        task: card.id.to_string(),
        image,
        // decided from the agent's policy once it is loaded
        network: false,
    })
}

/// The agent's tool list has the shell and its policy does not rule it out.
fn may_use_shell(cfg: &AgentConfigRow) -> bool {
    ToolSet::from_names(&cfg.allowed_tools).is_ok_and(|t| t.allows(ToolKind::Shell))
        && cfg.permissions().offers(PermTool::Shell)
}

/// Manager slot key: one container per (agent, card).
pub fn slot_key(agent: &str, card_id: i64) -> String {
    format!("{agent}{SLOT_KEY_SEP}{card_id}")
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Ok,
    Failed,
    /// Stopped on a tool call its policy marks "ask"; the card waits in
    /// review until someone approves or denies it.
    NeedsApproval,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct RunRecord {
    pub agent: String,
    pub status: RunStatus,
    pub output: Option<String>,
    pub finished_at: String,
    /// The call waiting for approval (status `needs_approval` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    pub pending_approval: Option<PendingCall>,
    /// The follow-up message this run worked on; a resumed or retried run
    /// carries on with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// Registry of in-flight card runs: card id → cancel flag.
pub type CardCancels = Arc<RwLock<HashMap<i64, CancelFlag>>>;

static CARD_CANCELS: std::sync::OnceLock<CardCancels> = std::sync::OnceLock::new();

fn cancel_registry() -> CardCancels {
    CARD_CANCELS
        .get_or_init(|| Arc::new(RwLock::new(HashMap::new())))
        .clone()
}

/// Flag the in-flight run for `card_id` (if any). Returns true when a run
/// was live; the run notices at the next tool round and tears down.
pub fn cancel_run(card_id: i64) -> bool {
    let registry = cancel_registry();
    let flag = registry.read().ok().and_then(|r| r.get(&card_id).cloned());
    let ok = flag.is_some_and(|f| {
        f.cancel();
        true
    });
    if ok {
        crate::app::events::publish(crate::app::events::EventKind::Card);
    }
    ok
}

/// A card's claim on running: at most one run per card. A second run (a
/// double-clicked approve, run pressed while a run is live) would spawn the
/// same sandbox slot, tearing the live run's work tree down under it.
/// Dropping the claim (run end, error, panic unwind) frees the card.
pub struct RunClaim {
    card_id: i64,
    cancel: CancelFlag,
}

impl RunClaim {
    /// `None` when the card already has a run in flight.
    pub fn take(card_id: i64) -> Option<Self> {
        let registry = cancel_registry();
        let mut runs = registry.write().ok()?;
        if runs.contains_key(&card_id) {
            return None;
        }
        let cancel = CancelFlag::new();
        runs.insert(card_id, cancel.clone());
        Some(Self { card_id, cancel })
    }
}

impl Drop for RunClaim {
    fn drop(&mut self) {
        if let Ok(mut runs) = cancel_registry().write() {
            runs.remove(&self.card_id);
        }
    }
}

/// What a run starts with besides the card itself.
#[derive(Debug, Default, Clone)]
pub struct RunInput {
    /// Earlier events of the card (see [`prior_context`]).
    pub context: Option<String>,
    /// A follow-up message: the task of this run.
    pub message: Option<String>,
}

/// What an agent is in the card's sandbox for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Work,
    /// Score the work: changes nothing, keeps nothing of its own and is
    /// never parked on an approval.
    Judge,
}

pub const JUDGE_READ_ONLY: &str =
    "not done: you only judge this work, you do not change files or save notes";

/// Per-run controls threaded through execution: the cancel flag and the
/// optional prior-attempt context a retry run is primed with.
pub(super) struct RunCtx<'a> {
    purpose: Purpose,
    cancel: &'a CancelFlag,
    context: Option<&'a str>,
    /// What the run adds to its record; a work run fills it in.
    facts: std::sync::Mutex<RunFacts>,
}

const FACTS_LOCK: &str = "run facts lock";

impl<'a> RunCtx<'a> {
    pub(super) fn judge(cancel: &'a CancelFlag) -> Self {
        Self {
            purpose: Purpose::Judge,
            cancel,
            context: None,
            facts: std::sync::Mutex::default(),
        }
    }

    fn ended(&self, end: RunEnd, rounds: usize) {
        let mut facts = self.facts.lock().expect(FACTS_LOCK);
        facts.end = end;
        facts.rounds = i32::try_from(rounds).unwrap_or(i32::MAX);
    }

    /// The facts of the finished run. A run that never reached the work
    /// loop says how it ended only in its record.
    fn facts(self, record: &RunRecord) -> RunFacts {
        let mut facts = self.facts.into_inner().expect(FACTS_LOCK);
        let note = record.output.as_deref().unwrap_or_default();
        facts.end = match (&record.status, facts.end) {
            (RunStatus::Ok, _) => RunEnd::Final,
            (RunStatus::NeedsApproval, _) => RunEnd::Approval,
            (RunStatus::Failed, _) if note == NOTE_RUN_CANCELLED => RunEnd::Cancelled,
            (RunStatus::Failed, RunEnd::Setup) if note.starts_with(NOTE_INFER_ERR) => RunEnd::Infer,
            (RunStatus::Failed, end) => end,
        };
        facts
    }
}

/// Summary of the failed run recorded when a run's task dies mid-way.
pub const NOTE_RUN_ABORTED: &str = "run stopped unexpectedly: ";

/// [`run_card`] in a task of its own, for callers that may go away mid-run:
/// an HTTP request the browser or proxy drops, or a chat turn that ends.
/// Awaited inline, a dropped caller dropped the run with it, and the card
/// stayed `running` with no run ever recorded (card 36 sat at "running ·
/// boss" with no progress for an hour). The caller still gets the record
/// when it is there to wait; a run whose task dies (panic) is recorded as
/// failed so the card never sticks.
pub async fn run_card_detached(
    store: Arc<crate::infra::postgres::Store>,
    engine: Option<Arc<dyn Inference>>,
    engines: Option<Arc<dyn ModelEngines>>,
    card_id: i64,
    trigger: &'static str,
    wt: Option<Arc<WorkTree>>,
    context: Option<String>,
) -> Result<RunRecord, StoreError> {
    let claim = RunClaim::take(card_id).ok_or(StoreError::RunInProgress)?;
    let input = RunInput {
        context,
        message: None,
    };
    run_claimed_detached(store, engine, engines, claim, trigger, wt, input).await
}

/// [`run_card_detached`] for a caller that already holds the card's claim.
pub async fn run_claimed_detached(
    store: Arc<crate::infra::postgres::Store>,
    engine: Option<Arc<dyn Inference>>,
    engines: Option<Arc<dyn ModelEngines>>,
    claim: RunClaim,
    trigger: &'static str,
    wt: Option<Arc<WorkTree>>,
    input: RunInput,
) -> Result<RunRecord, StoreError> {
    let card_id = claim.card_id;
    let task_store = store.clone();
    let joined = tokio::spawn(async move {
        let app = super::task::build(task_store);
        run_claimed(
            &app,
            engine,
            engines.as_deref(),
            claim,
            trigger,
            wt.as_deref(),
            input,
        )
        .await
    })
    .await;
    match joined {
        Ok(result) => result,
        Err(e) => {
            // the run's claim was dropped with its task: the card is free
            let summary = format!("{NOTE_RUN_ABORTED}{e}");
            let card = store.get(card_id).await.ok().flatten();
            let (title, agent) = card.map(|c| (c.title, c.last_agent)).unwrap_or_default();
            let agent = agent.unwrap_or_default();
            store
                .record_run(RunRecordNew {
                    card_id,
                    trigger: trigger.to_owned(),
                    agent,
                    ok: false,
                    summary: summary.clone(),
                    facts: RunFacts {
                        end: RunEnd::Aborted,
                        ..RunFacts::default()
                    },
                    started_at: None,
                })
                .await?;
            super::dot::tell(super::dot::CardEnd {
                card_id,
                title,
                outcome: super::dot::CardOutcome::Stopped,
                output: summary.clone(),
            });
            crate::app::events::publish(crate::app::events::EventKind::Card);
            Err(StoreError::RunAborted(summary))
        }
    }
}

/// Run the card's assigned agent once. A card without an agent still records
/// a failed run so the card moves on instead of silently staying put.
/// The agent's configured model is routed through `engines` first (cloud
/// models); models it does not know fall back to the shared `engine`.
pub async fn run_card(
    app: &TaskApp,
    engine: Option<Arc<dyn Inference>>,
    engines: Option<&dyn ModelEngines>,
    card_id: i64,
    trigger: &'static str,
    wt: Option<&WorkTree>,
    context: Option<&str>,
) -> Result<RunRecord, StoreError> {
    let claim = RunClaim::take(card_id)
        .ok_or(StoreError::RunInProgress)?;
    let input = RunInput {
        context: context.map(str::to_owned),
        message: None,
    };
    run_claimed(app, engine, engines, claim, trigger, wt, input).await
}

/// [`run_card`] for a caller that already holds the card's claim. A scored
/// card (`score_loop`) runs again under the same claim until its loop ends;
/// the record is the last round's.
pub async fn run_claimed(
    app: &TaskApp,
    engine: Option<Arc<dyn Inference>>,
    engines: Option<&dyn ModelEngines>,
    claim: RunClaim,
    trigger: &'static str,
    wt: Option<&WorkTree>,
    input: RunInput,
) -> Result<RunRecord, StoreError> {
    let engine = engine.as_ref();
    let mut round = run_round(app, engine, engines, &claim, trigger, wt, &input).await?;
    while round.again {
        let next = RunInput {
            context: prior_context(app, claim.card_id).await,
            message: input.message.clone(),
        };
        let trigger = task_rs::TRIGGER_LOOP;
        round = run_round(app, engine, engines, &claim, trigger, wt, &next).await?;
    }
    // The card is free again before the agent is asked what it learned.
    drop(claim);
    if let (true, Some(cfg), Some(engine)) = (round.own_fault, round.cfg.as_ref(), engine) {
        super::lesson::propose(app, engine, engines, cfg, &round.card).await;
    }
    Ok(round.record)
}

/// One finished run of a card.
struct Round {
    record: RunRecord,
    card: CardRow,
    cfg: Option<AgentConfigRow>,
    own_fault: bool,
    /// Scored too low with rounds left.
    again: bool,
}

async fn run_round(
    app: &TaskApp,
    engine: Option<&Arc<dyn Inference>>,
    engines: Option<&dyn ModelEngines>,
    claim: &RunClaim,
    trigger: &'static str,
    wt: Option<&WorkTree>,
    input: &RunInput,
) -> Result<Round, StoreError> {
    let card_id = claim.card_id;
    let began = chrono::Utc::now();
    let mut card = app
        .cards
        .get(card_id)
        .await?
        .ok_or(StoreError::NoSuchCard)?;
    // No agent pinned → the saved default agent runs it (the card itself
    // keeps no agent; only this run uses the default).
    card.agent_name = crate::infra::settings::default_agent::or_default(card.agent_name.as_deref());
    let agent = card.agent_name.clone().unwrap_or_default();
    if app.cards.set_run_start(card_id, &agent).await.is_ok() {
        // a new run starts with no progress: an earlier run's "retry 5/5"
        // must not show under it (card 39 showed one from three days before)
        if has_progress(&card) {
            write_progress(app, card_id, serde_json::Value::Null).await;
        }
        crate::app::events::publish(crate::app::events::EventKind::Card);
        log_event(app, card_id, RUN_EVENT_RUN, &agent).await;
    }
    move_to_column(app, card_id, &card.column_id, TaskStatus::InProgress).await?;
    close_unanswered(app, card_id).await;
    let cfg = if agent.is_empty() {
        None
    } else {
        app.agents.by_name(&agent).await.ok().flatten()
    };
    let plan = Plan::load(app, card_id).await;
    let ctx = RunCtx {
        purpose: Purpose::Work,
        cancel: &claim.cancel,
        context: input.context.as_deref(),
        facts: std::sync::Mutex::new(RunFacts {
            model: cfg.as_ref().map(|c| c.model.trim().to_owned()).unwrap_or_default(),
            ..RunFacts::default()
        }),
    };
    // Only this run's copy of the card: the message is part of the task, so
    // it is never pruned from the prompt like old tool output is.
    let mut asked = card.clone();
    if let Some(message) = &input.message {
        asked.description = with_message(&card.description, message);
    }
    let brief = plan.as_ref().map(Plan::brief).unwrap_or_default();
    let task = asked.clone();
    asked.description.push_str(&brief);
    let mut record = match (select_mode(wt.is_some(), &card, cfg.as_ref()), wt) {
        (RunMode::Work(run), Some(wt)) => {
            execute_work(app, engine, engines, &asked, wt, run, &ctx).await
        }
        _ => execute(app, engine, engines, &asked, &ctx).await,
    };
    record.message = input.message.clone();
    let facts = ctx.facts(&record);
    let end = facts.end;
    let ran = RunTimes {
        began,
        trigger,
        facts,
    };
    let landing = match &plan {
        Some(plan) => {
            let tools = JudgeTools {
                app,
                engine,
                engines,
                wt,
                cancel: &claim.cancel,
            };
            plan.land(&tools, &task, &record).await
        }
        None => Landing::Plain,
    };
    let live = TaskStatus::InProgress.column();
    let record = persist(app, card_id, &card, live, record, ran, &landing).await?;
    log_event(
        app,
        card_id,
        end_event(&record.status),
        &record.output.clone().unwrap_or_default(),
    )
    .await;
    Ok(Round {
        record,
        card,
        cfg,
        own_fault: end.own_fault(),
        again: matches!(landing, Landing::Again),
    })
}

/// When and why a run ran, and what it adds to its record.
struct RunTimes {
    began: chrono::DateTime<chrono::Utc>,
    trigger: &'static str,
    facts: RunFacts,
}

/// The event kind a run with this result ends on.
pub fn end_event(status: &RunStatus) -> &'static str {
    match status {
        RunStatus::Ok => RUN_EVENT_DONE,
        RunStatus::Failed => RUN_EVENT_FAILED,
        RunStatus::NeedsApproval => RUN_EVENT_WAITING,
    }
}

/// The card's description with a follow-up message after it.
pub fn with_message(description: &str, message: &str) -> String {
    let sep = if description.is_empty() { "" } else { TEXT_SEP };
    format!("{description}{sep}{FOLLOW_UP_HEADING}{message}")
}

/// The follow-up message the card's last run worked on, if any.
pub fn last_message(card: &CardRow) -> Option<String> {
    let run: RunRecord = serde_json::from_value(card_state(card).get(RUN_KEY)?.clone()).ok()?;
    run.message
}

/// Show in the card's history what a person did to start the next run.
pub async fn log_person(app: &TaskApp, card_id: i64, kind: &'static str, text: &str) {
    log_event(app, card_id, kind, text).await;
}

pub(super) async fn execute(
    app: &TaskApp,
    engine: Option<&Arc<dyn Inference>>,
    engines: Option<&dyn ModelEngines>,
    card: &CardRow,
    ctx: &RunCtx<'_>,
) -> RunRecord {
    let agent = card.agent_name.clone().unwrap_or_default();
    match (engine, card.agent_name.as_deref()) {
        (_, None) => fail(&agent, NOTE_NO_AGENT),
        (None, Some(_)) => fail(&agent, NOTE_NO_ENGINE),
        (Some(engine), Some(name)) => match app.agents.by_name(name).await.ok().flatten() {
            None => fail(&agent, NOTE_NO_AGENT),
            Some(cfg) => {
                if ctx.cancel.is_cancelled() {
                    return fail(&agent, NOTE_RUN_CANCELLED);
                }
                let model = cfg.model.trim();
                let routed = engines
                    .and_then(|e| e.engine_for(model))
                    .filter(|_| !model.is_empty());
                let target = routed.as_ref().unwrap_or(engine);
                let skills = agent_skills(app, &cfg).await;
                infer(app, target, &cfg, card, &agent, &skills, ctx.context).await
            }
        },
    }
}

fn fail(agent: &str, note: &str) -> RunRecord {
    RunRecord {
        agent: agent.to_owned(),
        status: RunStatus::Failed,
        output: Some(note.to_owned()),
        finished_at: now_iso(),
        pending_approval: None,
        message: None,
    }
}

async fn infer(
    app: &TaskApp,
    engine: &Arc<dyn Inference>,
    cfg: &AgentConfigRow,
    card: &CardRow,
    agent: &str,
    skills: &[SkillRow],
    context: Option<&str>,
) -> RunRecord {
    let offer = mcp_offer(cfg);
    if !offer.is_empty() {
        let base = with_context(task_prompt(cfg, card, skills), context);
        return infer_with_mcp(app, engine, cfg, card, agent, base, offer).await;
    }
    let lessons = super::lesson::block(app, agent).await;
    let task = format!("{lessons}{}", task_prompt(cfg, card, skills));
    let prompt = with_context(task, context);
    match submit_retry(app, card.id, engine, None, cfg, prompt, INFER_MAX_TOKENS).await {
        Ok(reply) => RunRecord {
            agent: agent.to_owned(),
            status: RunStatus::Ok,
            output: Some(reply.text),
            finished_at: now_iso(),
            pending_approval: None,
            message: None,
        },
        Err(e) => fail(agent, &format!("{NOTE_INFER_ERR}{e}")),
    }
}

fn prompt_head(cfg: &AgentConfigRow, skills: &[SkillRow]) -> String {
    let mut prompt = String::new();
    for (header, body) in [
        (PROMPT_PERSONA, cfg.persona.as_str()),
        (PROMPT_INSTRUCTION, cfg.prompt.as_str()),
        (PROMPT_OUTPUT, cfg.output.as_str()),
    ] {
        if !body.is_empty() {
            prompt.push_str(header);
            prompt.push_str(body);
            prompt.push('\n');
        }
    }
    if !skills.is_empty() {
        prompt.push_str(PROMPT_SKILLS);
        for skill in skills {
            prompt.push_str("## ");
            prompt.push_str(&skill.name);
            prompt.push('\n');
            let body = skill.body.trim();
            let end = body
                .char_indices()
                .nth(MAX_SKILL_CHARS)
                .map(|(i, _)| i)
                .unwrap_or(body.len());
            prompt.push_str(body.get(..end).unwrap_or(body));
            prompt.push('\n');
        }
    }
    prompt
}

pub(super) fn task_body(card: &CardRow) -> String {
    let mut task = card.title.clone();
    if !card.description.is_empty() {
        task.push_str(TEXT_SEP);
        task.push_str(&card.description);
    }
    task
}

pub fn task_prompt(cfg: &AgentConfigRow, card: &CardRow, skills: &[SkillRow]) -> String {
    let mut prompt = prompt_head(cfg, skills);
    prompt.push_str(PROMPT_TASK);
    prompt.push_str(&task_body(card));
    prompt
}

/// Append the prior-attempt context block to a base prompt.
fn with_context(base: String, context: Option<&str>) -> String {
    match context {
        Some(c) if !c.trim().is_empty() => {
            let mut prompt = base;
            prompt.push_str(TEXT_SEP);
            prompt.push_str(CONTEXT_HEADING);
            prompt.push_str(c);
            prompt
        }
        _ => base,
    }
}

/// The archived `context.md` of the last finished session of this card's
/// slot (same agent + card), tail-capped — a fresh run picks up where the
/// last one left off.
pub async fn previous_session_context(app: &TaskApp, slot: &str) -> Option<String> {
    let path = app
        .store
        .latest_session_context(slot)
        .await
        .ok()
        .flatten()?;
    let text = tokio::fs::read_to_string(&path).await.ok()?;
    let total = text.chars().count();
    let tail: String = text
        .chars()
        .skip(total.saturating_sub(SESSION_CONTEXT_MAX_CHARS))
        .collect();
    (!tail.trim().is_empty()).then_some(tail)
}

/// Tail of the card's prior run events, trimmed per event — the context a
/// "retry" run is primed with.
pub async fn prior_context(app: &TaskApp, card_id: i64) -> Option<String> {
    let rows = app
        .store
        .latest_run_events(card_id, RETRY_CONTEXT_EVENTS)
        .await
        .ok()?;
    let mut out = String::new();
    for row in rows {
        let text: String = row.text.chars().take(CONTEXT_EVENT_MAX).collect();
        if text.trim().is_empty() {
            continue;
        }
        out.push('[');
        out.push_str(&row.kind);
        out.push_str("] ");
        out.push_str(&text);
        out.push('\n');
    }
    (!out.is_empty()).then_some(out)
}

/// Tells the model which env vars its sandbox has — names only, never
/// values (secrets stay out of the prompt). Empty without variables.
pub fn env_hint(env: &task_rs::AgentEnv) -> String {
    if env.is_empty() {
        return String::new();
    }
    format!(
        "{ENV_HINT_PREFIX}{}{ENV_HINT_SUFFIX}",
        env.names().join(", ")
    )
}

pub fn work_prompt(
    cfg: &AgentConfigRow,
    card: &CardRow,
    transcript: &str,
    skills: &[SkillRow],
    network: bool,
    memory: &str,
    repo: Option<&RepoUrl>,
) -> String {
    let mut prompt = task_prompt(cfg, card, skills);
    prompt.push_str(TEXT_SEP);
    prompt.push_str(TOOL_HINT);
    prompt.push_str(RUST_FIRST_HINT);
    prompt.push_str(CONTEXT_FILE_HINT);
    prompt.push_str(CARD_MEMORY_HINT);
    prompt.push_str(OUTPUT_FILES_HINT);
    prompt.push_str(memory);
    prompt.push_str(&mcp_offer(cfg));
    prompt.push_str(if network { NETWORK_ON } else { NETWORK_OFF });
    prompt.push_str(GitAccess::of(cfg, network).hint());
    if let Some(repo) = repo {
        prompt.push_str(&repo_hint(repo));
    }
    prompt.push_str(&env_hint(&cfg.env()));
    prompt.push_str(transcript);
    prompt
}

/// Attached skill sheets (the seeded `susutaku-project` skill among them) —
/// without these the worktree agent has no idea how this project builds,
/// tests or where its rules live.
async fn agent_skills(app: &TaskApp, cfg: &AgentConfigRow) -> Vec<SkillRow> {
    app.store
        .list_agent_skills(cfg.id)
        .await
        .unwrap_or_default()
}

/// One inference turn routed through the per-model cloud engine when known.
pub(crate) async fn submit(
    engine: &Arc<dyn Inference>,
    engines: Option<&dyn ModelEngines>,
    cfg: &AgentConfigRow,
    prompt: String,
    max_tokens: usize,
) -> Result<ModelReply, String> {
    let model = cfg.model.trim();
    let routed = engines
        .and_then(|e| e.engine_for(model))
        .filter(|_| !model.is_empty());
    let target = routed.as_ref().unwrap_or(engine);
    let limit = target.reply_limit(max_tokens);
    let rx = target
        .submit(prompt, max_tokens, false)
        .map_err(|e| e.to_string())?;
    match tokio::time::timeout(std::time::Duration::from_secs(INFER_TURN_TIMEOUT_SECS), rx).await {
        Ok(Ok(Ok(reply))) => Ok(ModelReply {
            cut: reply.stats.decode_tokens.abs_diff(limit) <= CUT_MARGIN_TOKENS,
            text: reply.text,
        }),
        // Surface the engine's own error — collapsing it into the generic
        // drop note hides the root cause (http failure, bad reply, …).
        Ok(Ok(Err(e))) => Err(e),
        Ok(Err(_)) | Err(_) => Err(NOTE_INFER_DROP.to_owned()),
    }
}

pub const NOTE_INFER_ERR: &str = "inference failed: ";
pub const NOTE_INFER_DROP: &str = "inference: engine dropped or rejected the job";
pub const INFER_RETRY_MAX: usize = 5;
pub const INFER_RETRY_DELAY_MS: u64 = 2000;
pub const MS_PER_S: u64 = 1000;
/// Hard bound on one inference turn: a stalled cloud stream (SSE reader
/// blocked with no data) must fail the turn and trigger a retry instead of
/// parking the run in "running" forever.
pub const INFER_TURN_TIMEOUT_SECS: u64 = 600;
pub const PROGRESS_TOOL_INFER: &str = "inference";
pub const RETRY_LABEL: &str = "retry";
pub const RETRY_NEXT_IN: &str = "next in";
pub const RETRY_ATTEMPTS_NOTE: &str = "attempts";

pub const NOTE_RATE_LIMITED: &str = "rate limit: ";
/// How often a rate-limit wait checks the card's cancel flag.
pub const RATE_LIMIT_CANCEL_POLL_MS: u64 = 1000;

/// One inference turn with bounded retries. Every failed attempt is written
/// to the card progress so the UI can show the retry count and next retry.
/// A rate limit is not an ordinary failure: it waits for the provider
/// (backoff, or until a near reset) within `RATE_LIMIT_WAIT_BUDGET_SECS`,
/// and stops at once with the reset time when the quota is used up.
async fn submit_retry(
    app: &TaskApp,
    card_id: i64,
    engine: &Arc<dyn Inference>,
    engines: Option<&dyn ModelEngines>,
    cfg: &AgentConfigRow,
    prompt: String,
    max_tokens: usize,
) -> Result<ModelReply, String> {
    let mut failures = 0usize;
    let mut throttles = 0u32;
    let mut waited = std::time::Duration::ZERO;
    let budget = std::time::Duration::from_secs(RATE_LIMIT_WAIT_BUDGET_SECS);
    loop {
        let e = match submit(engine, engines, cfg, prompt.clone(), max_tokens).await {
            Ok(reply) => {
                log_event(app, card_id, RUN_EVENT_GEN, &reply.text).await;
                return Ok(reply);
            }
            Err(e) => e,
        };
        if let Some(limit) = RateLimit::detect(&e) {
            let left = budget.saturating_sub(waited);
            let Some(wait) = limit.wait(throttles, unix_now(), left) else {
                return Err(format!("{NOTE_RATE_LIMITED}{} — {e}", limit.describe()));
            };
            tracing::warn!(card_id, wait_s = wait.as_secs(), error = %e, "rate limited, waiting");
            throttles += 1;
            waited += wait;
            report_rate_limit(app, card_id, &limit, wait).await;
            if !wait_unless_cancelled(card_id, wait).await {
                return Err(NOTE_RUN_CANCELLED.to_owned());
            }
            continue;
        }
        failures += 1;
        if failures >= INFER_RETRY_MAX {
            return Err(format!("{e} after {INFER_RETRY_MAX} {RETRY_ATTEMPTS_NOTE}"));
        }
        tracing::warn!(attempt = failures, error = %e, "inference retry scheduled");
        report_retry(app, card_id, failures).await;
        tokio::time::sleep(std::time::Duration::from_millis(INFER_RETRY_DELAY_MS)).await;
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Sleep `wait`, waking early when the card's run is cancelled.
/// False = cancelled.
async fn wait_unless_cancelled(card_id: i64, wait: std::time::Duration) -> bool {
    let poll = std::time::Duration::from_millis(RATE_LIMIT_CANCEL_POLL_MS);
    let until = tokio::time::Instant::now() + wait;
    loop {
        if run_cancelled(card_id) {
            return false;
        }
        let now = tokio::time::Instant::now();
        if now >= until {
            return true;
        }
        tokio::time::sleep(poll.min(until - now)).await;
    }
}

fn run_cancelled(card_id: i64) -> bool {
    cancel_registry()
        .read()
        .ok()
        .and_then(|r| r.get(&card_id).map(CancelFlag::is_cancelled))
        .unwrap_or(false)
}

/// Show the rate-limit wait on the card so a long pause never looks stuck.
async fn report_rate_limit(
    app: &TaskApp,
    card_id: i64,
    limit: &RateLimit,
    wait: std::time::Duration,
) {
    let line = format!("{} — {RETRY_NEXT_IN} {}s", limit.describe(), wait.as_secs());
    let progress = serde_json::json!({
        "last_tool": PROGRESS_TOOL_INFER,
        "last_output": line,
        "retry": true,
        "rate_limited": true,
        "updated_at": now_iso(),
    });
    write_progress(app, card_id, progress).await;
    log_event(app, card_id, RUN_EVENT_RETRY, &line).await;
}

async fn report_retry(app: &TaskApp, card_id: i64, failed_attempt: usize) {
    let delay_s = INFER_RETRY_DELAY_MS / MS_PER_S;
    let progress = serde_json::json!({
        "round": failed_attempt + 1,
        "rounds": INFER_RETRY_MAX,
        "last_tool": PROGRESS_TOOL_INFER,
        "last_output": format!(
            "{RETRY_LABEL} {}/{} — {RETRY_NEXT_IN} {delay_s}s",
            failed_attempt + 1,
            INFER_RETRY_MAX
        ),
        "retry": true,
        "updated_at": now_iso(),
    });
    write_progress(app, card_id, progress).await;
    log_event(
        app,
        card_id,
        RUN_EVENT_RETRY,
        &format!(
            "{RETRY_LABEL} {}/{} — {RETRY_NEXT_IN} {delay_s}s",
            failed_attempt + 1,
            INFER_RETRY_MAX
        ),
    )
    .await;
}

/// Move a task unless it already sits in the target column.
async fn move_to_column(
    app: &TaskApp,
    card_id: i64,
    current: &str,
    target: TaskStatus,
) -> Result<(), StoreError> {
    if current == target.column() {
        return Ok(());
    }
    app.cards
        .move_card(CardMove {
            id: card_id,
            column_id: target.column().to_owned(),
            position: MOVE_POSITION_TOP,
        })
        .await
}

/// Store a finished run. `current` is the column the card sits in now —
/// `card` itself was read before the run moved it to in-progress; `landing`
/// says where a scored card goes.
async fn persist(
    app: &TaskApp,
    card_id: i64,
    card: &CardRow,
    current: &str,
    record: RunRecord,
    ran: RunTimes,
    landing: &Landing,
) -> Result<RunRecord, StoreError> {
    // A null/array/scalar agent_state (e.g. a set_agent write with state:
    // null) is as good as no state: only an object can carry the run ledger.
    let mut state = card
        .agent_state
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    // The live-progress snapshot is superseded by the finished run record.
    state.remove(RUN_PROGRESS_KEY);
    // One-time grants are consumed by the run that just finished.
    state.remove(APPROVED_CALLS_KEY);
    state.insert(
        RUN_KEY.to_owned(),
        serde_json::to_value(&record).map_err(|e| StoreError::BadSpec(e.to_string()))?,
    );
    // Preference (`agent_name`) is never mutated by a run: the state write
    // touches only the ledger.
    app.cards
        .set_agent_state(
            card_id,
            &serde_json::to_string(&state).map_err(|e| StoreError::BadSpec(e.to_string()))?,
        )
        .await?;
    let ok = record.status == RunStatus::Ok;
    let end = ran.facts.end;
    let summary = record.output.clone().unwrap_or_default();
    let summary: String = summary.chars().take(OUTPUT_PREVIEW_MAX).collect();
    app.cards
        .record_run(RunRecordNew {
            card_id,
            trigger: ran.trigger.to_owned(),
            agent: record.agent.clone(),
            ok,
            summary,
            facts: ran.facts,
            started_at: Some(ran.began),
        })
        .await?;
    let target = match (&record.status, landing) {
        (RunStatus::Ok, Landing::Again) => TaskStatus::InProgress,
        (RunStatus::Ok, Landing::Review { .. }) => TaskStatus::Review,
        (RunStatus::Ok, Landing::Plain) => TaskStatus::Done,
        (RunStatus::Failed, _) => TaskStatus::Failed,
        (RunStatus::NeedsApproval, _) => TaskStatus::Review,
    };
    move_to_column(app, card_id, current, target).await?;
    notify_finished(app, card_id, card, &record, landing).await;
    record_approval(app, card_id, card, &record).await;
    // a scored card that goes on is not over yet
    if !matches!(landing, Landing::Again) {
        super::dot::tell(super::dot::CardEnd::new(card_id, &card.title, &record, end));
    }
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok(record)
}

/// A new run replaces one that was still waiting for an answer: its question
/// is void, so it leaves the approvals list. Best effort.
async fn close_unanswered(app: &TaskApp, card_id: i64) {
    if let Ok(Some(row)) = app.store.card_waiting_approval(card_id).await {
        let closed = task_rs::ApprovalStatus::TimedOut;
        if let Err(e) = app.store.answer_approval(row.id, closed).await {
            tracing::warn!("card {card_id}: old approval request not closed: {e}");
        }
    }
}

/// Keep a card run parked on approval in the approvals list (one row per
/// park). Best effort: a failed write never fails the run.
async fn record_approval(app: &TaskApp, card_id: i64, card: &CardRow, record: &RunRecord) {
    let Some(call) = record
        .status
        .eq(&RunStatus::NeedsApproval)
        .then_some(record.pending_approval.as_ref())
        .flatten()
    else {
        return;
    };
    let already = app
        .store
        .card_waiting_approval(card_id)
        .await
        .unwrap_or(None)
        .is_some();
    if already {
        return;
    }
    let borrowed = task_rs::ApprovalCall {
        tool: &call.tool,
        subject: &call.subject,
        why: &call.why,
        reason: &call.reason,
        suggested_rule: call.suggested_rule.as_deref(),
    };
    let new = task_rs::ApprovalNew::card(card_id, card.agent_name.as_deref(), &borrowed);
    if let Err(e) = app.store.add_approval(&new, None).await {
        tracing::warn!("card {card_id}: approval request not stored: {e}");
    }
}

/// Inbox finish alert for a finished run. A run parked on approval is
/// already in the inbox as an approval, so it gets no notification.
/// Best effort: a failed write never fails the run.
async fn notify_finished(
    app: &TaskApp,
    card_id: i64,
    card: &CardRow,
    record: &RunRecord,
    landing: &Landing,
) {
    let output = record.output.as_deref().unwrap_or_default();
    let (ok, summary) = match (&record.status, landing) {
        (RunStatus::NeedsApproval, _) | (_, Landing::Again) => return,
        (_, Landing::Review { passed, note }) => (*passed, note.as_str()),
        (RunStatus::Ok, Landing::Plain) => (true, output),
        (RunStatus::Failed, Landing::Plain) => (false, output),
    };
    let note = task_rs::NotificationNew::card_run(card_id, &card.title, ok, summary);
    if let Err(e) = app.store.add_notification(&note).await {
        tracing::warn!("card {card_id}: finish notification not stored: {e}");
    }
    crate::app::events::publish(crate::app::events::EventKind::Notification);
}

/// Clone the project's repository into the fresh work tree. A run that is
/// meant to work on a repository never goes on without it.
async fn clone_repo(
    wt: &WorkTree,
    run: &SandboxRun,
    work_tree: &Path,
    repo: &RepoUrl,
) -> Result<(), String> {
    if !run.network {
        return Err(NOTE_CLONE_OFFLINE.to_owned());
    }
    let (url, dir) = (repo.as_str(), repo.dir());
    let out = wt
        .run(&run.slot, &format!("{CLONE_CMD} {url} {dir} 2>&1"), true)
        .await;
    if out.is_ok() && work_tree.join(dir).join(GIT_DIR).exists() {
        return Ok(());
    }
    let why = tail(tool_out(out).trim(), OUTPUT_PREVIEW_MAX);
    Err(format!("{NOTE_CLONE_ERR}{url}\n{why}"))
}

pub(super) async fn execute_work(
    app: &TaskApp,
    engine: Option<&Arc<dyn Inference>>,
    engines: Option<&dyn ModelEngines>,
    card: &CardRow,
    wt: &WorkTree,
    run: SandboxRun,
    ctx: &RunCtx<'_>,
) -> RunRecord {
    let agent = card.agent_name.clone().unwrap_or_default();
    let Some(engine) = engine else {
        return fail(&agent, NOTE_NO_ENGINE);
    };
    let Some(cfg) = app.agents.by_name(&agent).await.ok().flatten() else {
        return fail(&agent, NOTE_NO_AGENT);
    };
    let skills = agent_skills(app, &cfg).await;
    let lessons = super::lesson::block(app, &agent).await;
    let policy = cfg.permissions();
    let grants = approved_calls(card);
    let run = SandboxRun {
        network: policy.network_allowed(),
        ..run
    };
    // Read before spawning: the spawn tears down any leftover slot.
    let judging = ctx.purpose == Purpose::Judge;
    let previous = match ctx.context.filter(|c| !c.trim().is_empty()) {
        Some(_) => None,
        // a judge does not start from what the worker thought
        None if judging => None,
        None => previous_session_context(app, &run.slot).await,
    };
    // A run cut off by a restart left its files in the slot's old folder.
    rescue_files(card.id, &run.slot).await;
    let work_tree = match wt
        .spawn_task(&run.agent, &run.slot, &run.task, run.image.clone())
        .await
    {
        Ok(tree) => tree,
        Err(e) => return fail(&agent, &format!("{NOTE_SPAWN_ERR}{e}")),
    };
    // The agent's env vars reach every command of this slot.
    if let Err(e) = wt.set_env(&run.slot, cfg.env().pairs()) {
        return fail(&agent, &format!("{NOTE_SPAWN_ERR}{e}"));
    }
    // The card's own files first, then (first run only) the chat's: a
    // repository that is already there stays, with its unpushed work.
    let kept = match restore_files(card.id, &work_tree).await {
        Ok(kept) => kept,
        Err(e) => {
            // they stay kept for the next try
            let _ = wt.finish(&run.slot).await;
            return fail(&agent, &format!("{NOTE_RESTORE_ERR}{e}"));
        }
    };
    let seeded = match kept {
        true => None,
        false if judging => None,
        false => seed_from_chat(app, card.id, &agent, &work_tree).await,
    };
    let repo = match card.project_id {
        Some(id) => app.projects.repo(id).await.ok().flatten(),
        None => None,
    };
    if let Some(repo) = repo
        .as_ref()
        .filter(|r| !judging && !work_tree.join(r.dir()).join(GIT_DIR).exists())
    {
        if let Err(note) = clone_repo(wt, &run, &work_tree, repo).await {
            let now = std::time::SystemTime::now();
            teardown(app, card, wt, &run.slot, &agent, (&work_tree, now), ctx.purpose).await;
            return fail(&agent, &note);
        }
        let note = format!("{CLONED_EVENT}{}", repo.as_str());
        log_event(app, card.id, RUN_EVENT_NOTE, &note).await;
    }
    // Files touched from here on are this run's outputs (artifact scan) —
    // set after the copy and the clone, so those files are not.
    let started = std::time::SystemTime::now();
    let mut work = WorkLoop::new(cfg.ctx_limit);
    // What the transcript starts with goes on the run's tape as well.
    let mut setup = Setup::default();
    if let Some(c) = ctx.context.filter(|c| !c.trim().is_empty()) {
        setup.note(&mut work, CONTEXT_LABEL, c);
    }
    if let Some(prev) = previous.as_deref() {
        setup.note(&mut work, SESSION_CONTEXT_LABEL, prev);
    }
    if kept {
        let note = if judging { KEPT_JUDGE_NOTE } else { KEPT_NOTE };
        setup.note(&mut work, KEPT_LABEL, note);
    }
    if let Some(note) = seeded.as_deref() {
        setup.note(&mut work, SEED_LABEL, note);
    }
    // An approved command is run here, as approved: a model asked to repeat
    // it words it a little differently and stops for approval again.
    let (approved, grants): (Vec<_>, Vec<_>) = grants.into_iter().partition(is_shell);
    if !approved.is_empty() {
        // used up before it runs: a crash must not run it a second time
        if let Err(e) = drop_approved(app, card.id).await {
            teardown(app, card, wt, &run.slot, &agent, (&work_tree, started), ctx.purpose).await;
            return fail(&agent, &format!("{NOTE_APPROVED_ERR}{e}"));
        }
        for call in &approved {
            let shell = ToolCall::Shell(call.subject.clone());
            let label = call_label(&shell);
            let step = exec_tool(
                wt,
                &run,
                &work_tree,
                card.project_id,
                &policy,
                std::slice::from_ref(call),
                shell,
            )
            .await;
            if let ToolStep::Output(out) = step {
                setup.ran(&mut work, &label, &out);
                log_event(app, card.id, RUN_EVENT_TOOL, &label).await;
                log_event(app, card.id, RUN_EVENT_OUT, &out).await;
            }
        }
    }
    let host = CardHost {
        app,
        card,
        cfg: &cfg,
        engine,
        engines,
        wt,
        run: &run,
        work_tree: &work_tree,
        policy: &policy,
        grants: &grants,
        skills: &skills,
        repo: repo.as_ref(),
        cancel: ctx.cancel,
        lessons: &lessons,
        purpose: ctx.purpose,
    };
    let recorder = Recorder::new(&host);
    let end = work.drive(&recorder).await;
    ctx.ended(end.kind(), recorder.turns());
    // the card's newest tape stays the worker's
    if !judging {
        keep_tape(card.id, recorder.tape(cfg.ctx_limit, setup, end.kind())).await;
    }
    if let LoopEnd::Approval(pending) = &end {
        log_event(app, card.id, RUN_EVENT_NOTE, &waiting_note(pending)).await;
    }
    let cancelled = ctx.cancel.is_cancelled();
    teardown(app, card, wt, &run.slot, &agent, (&work_tree, started), ctx.purpose).await;
    if cancelled {
        return fail(&agent, NOTE_RUN_CANCELLED);
    }
    // Out of rounds (every leg used) or looping on one call: the agent never
    // declared itself done — a failed run, with the transcript tail as
    // evidence of where it got stuck.
    let mut gave_up = |why: &str| {
        let steps = tail(&work.seen(), TRANSCRIPT_TAIL_MAX);
        fail(&agent, &format!("{why}{NOTE_TRANSCRIPT}{steps}"))
    };
    match end {
        LoopEnd::Final(text) => RunRecord {
            agent,
            status: RunStatus::Ok,
            output: Some(text),
            finished_at: now_iso(),
            pending_approval: None,
            message: None,
        },
        // Nobody is watching: park the run in review with the exact call,
        // and resume it once a human answers.
        LoopEnd::Approval(pending) => RunRecord {
            agent,
            status: RunStatus::NeedsApproval,
            output: Some(waiting_note(&pending)),
            finished_at: now_iso(),
            pending_approval: Some(pending),
            message: None,
        },
        LoopEnd::Cancelled => fail(&agent, NOTE_RUN_CANCELLED),
        LoopEnd::Infer(e) => fail(&agent, &format!("{NOTE_INFER_ERR}{e}")),
        LoopEnd::RoundsOut => gave_up(NOTE_ROUNDS_OUT),
        LoopEnd::Stuck => gave_up(NOTE_STUCK),
        LoopEnd::Malformed => gave_up(NOTE_MALFORMED_OUT),
        LoopEnd::NoAnswer => gave_up(NOTE_NO_ANSWER),
    }
}

fn waiting_note(pending: &PendingCall) -> String {
    format!("{NOTE_WAITING_APPROVAL}{} {}", pending.tool, pending.subject)
}

/// The work loop's outside for a card: its model, sandbox slot and events.
struct CardHost<'a> {
    app: &'a TaskApp,
    card: &'a CardRow,
    cfg: &'a AgentConfigRow,
    engine: &'a Arc<dyn Inference>,
    engines: Option<&'a dyn ModelEngines>,
    wt: &'a WorkTree,
    run: &'a SandboxRun,
    work_tree: &'a Path,
    policy: &'a Permissions,
    grants: &'a [PendingCall],
    skills: &'a [SkillRow],
    repo: Option<&'a RepoUrl>,
    cancel: &'a CancelFlag,
    /// The agent's accepted lessons, as a prompt block.
    lessons: &'a str,
    purpose: Purpose,
}

#[async_trait::async_trait]
impl LoopHost for CardHost<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    async fn prompt(&self, seen: &str) -> String {
        let notes = card_memory(self.card.project_id, self.work_tree).await;
        let memory = format!("{}{notes}", self.lessons);
        work_prompt(
            self.cfg,
            self.card,
            seen,
            self.skills,
            self.run.network,
            &memory,
            self.repo,
        )
    }

    async fn infer(&self, prompt: String) -> Result<ModelReply, String> {
        submit_retry(
            self.app,
            self.card.id,
            self.engine,
            self.engines,
            self.cfg,
            prompt,
            WORK_MAX_TOKENS,
        )
        .await
    }

    async fn exec(&self, call: ToolCall) -> ToolStep {
        let judging = self.purpose == Purpose::Judge;
        if judging && matches!(call, ToolCall::Coding { .. } | ToolCall::Memory { .. }) {
            return ToolStep::Output(JUDGE_READ_ONLY.to_owned());
        }
        let step = exec_tool(
            self.wt,
            self.run,
            self.work_tree,
            self.card.project_id,
            self.policy,
            self.grants,
            call,
        )
        .await;
        match step {
            ToolStep::NeedsApproval(_) if judging => {
                ToolStep::Output(crate::domain::service::permission::NOTE_SKIPPED.to_owned())
            }
            step => step,
        }
    }

    async fn event(&self, kind: &str, text: &str) {
        log_event(self.app, self.card.id, kind, text).await;
    }

    async fn progress(&self, round: usize, label: &str, out: &str) {
        report_progress(self.app, self.card.id, round, label, out).await;
    }
}

/// Whether a reply without a tool call ends the run: the agent did something
/// before and is not announcing its next step ("Now I will add the file:").
pub fn is_final_answer(reply: &str, acted: bool) -> bool {
    let text = reply.trim();
    acted && !text.is_empty() && !ANNOUNCES.iter().any(|end| text.ends_with(end))
}

pub const NOTE_RESTORE_ERR: &str = "the files of this card's earlier run could not be restored: ";
/// Transcript label and note when the card's earlier files are back.
pub const KEPT_LABEL: &str = "files of this card";
pub const KEPT_NOTE: &str = "the files and commits of this card's earlier runs are still in /workspace. Look with `ls -la`, `git status` and `git branch` and go on from there; do not clone the repository again. `git fetch` shows newer commits.";

const KEPT_JUDGE_NOTE: &str = "the work to judge is in /workspace. Look with `ls -la`, `git status`, `git log` and `git diff`.";

async fn restore_files(card_id: i64, work_tree: &Path) -> Result<bool, String> {
    let workspace = work_tree.to_path_buf();
    tokio::task::spawn_blocking(move || {
        card_workspace::restore(Path::new(card_workspace::CARDS_ROOT), card_id, &workspace)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| NOTE_JOIN.to_owned())?
}

/// Move the run's files aside for the card's next run (best effort).
async fn keep_files(card_id: i64, work_tree: &Path) {
    let workspace = work_tree.to_path_buf();
    let kept = tokio::task::spawn_blocking(move || {
        let root = Path::new(card_workspace::CARDS_ROOT);
        card_workspace::sweep(root, card_workspace::keep_for());
        card_workspace::keep(root, card_id, &workspace)
    })
    .await;
    if let Ok(Err(e)) = kept {
        tracing::warn!(card_id, error = %e, "card files not kept for the next run");
    }
}

/// Save the run's tape for a replay (best effort; the run never fails on it).
async fn keep_tape(card_id: i64, tape: Tape) {
    let saved = tokio::task::spawn_blocking(move || {
        let json = serde_json::to_string(&tape).map_err(std::io::Error::other)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        run_tapes::save(Path::new(run_tapes::TAPES_ROOT), card_id, stamp, &json)
    })
    .await;
    if let Ok(Err(e)) = saved {
        tracing::warn!(card_id, error = %e, "run tape not saved");
    }
}

/// Keep what a run that never reached its teardown left in its slot folder.
async fn rescue_files(card_id: i64, slot: &str) {
    let left = core_agent::podman::workspace_in(&manager_rs::manager::slot_work_tree(slot));
    let has_files = std::fs::read_dir(&left).is_ok_and(|mut d| d.next().is_some());
    if has_files && !card_workspace::has(Path::new(card_workspace::CARDS_ROOT), card_id) {
        keep_files(card_id, &left).await;
    }
}

/// Copy the files of the chat this card came from into its workspace, so the
/// agent sees the code that chat wrote. `Some(note)` for the transcript when
/// anything was copied; a missing link, empty chat or copy error is `None`.
async fn seed_from_chat(
    app: &TaskApp,
    card_id: i64,
    agent: &str,
    work_tree: &Path,
) -> Option<String> {
    let thread_id = match app.store.card_thread(card_id).await {
        Ok(Some(t)) => t,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!(card_id, error = %e, "card thread lookup failed");
            return None;
        }
    };
    let (agent, dst) = (agent.to_owned(), work_tree.to_path_buf());
    let report = tokio::task::spawn_blocking(move || {
        let sources = workspace_seed::chat_workspaces(thread_id, &agent);
        workspace_seed::seed(&sources, &dst)
    })
    .await;
    let report = match report {
        Ok(Ok(r)) if r.files > 0 => r,
        Ok(Ok(_)) => return None,
        Ok(Err(e)) => {
            tracing::warn!(card_id, thread_id, error = %e, "chat files not copied");
            return None;
        }
        Err(_) => return None,
    };
    let mut note = format!(
        "{SEED_NOTE_OPEN}{thread_id}{SEED_NOTE_MID}{} files{SEED_NOTE_CLOSE}",
        report.files
    );
    if report.capped {
        note.push_str(SEED_NOTE_CAPPED);
    }
    log_event(app, card_id, RUN_EVENT_NOTE, &note).await;
    Some(note)
}

pub const SEED_NOTE_OPEN: &str = "this card came from chat thread ";
pub const SEED_NOTE_MID: &str = ": ";
pub const SEED_NOTE_CLOSE: &str = " that chat wrote are already in /workspace (your shell's working directory) — look with `ls -la` and `git status` before writing anything new; build target/ and node_modules/ were left out.";
pub const SEED_NOTE_CAPPED: &str = " Some files were left out (size cap).";

/// Snapshot run progress into the card state so the UI can show what the
/// agent is doing mid-run (the board refreshes via the published event).
async fn report_progress(
    app: &TaskApp,
    card_id: i64,
    round: usize,
    last_tool: &str,
    last_output: &str,
) {
    let progress = serde_json::json!({
        "round": round + 1,
        "rounds": CARD_ROUNDS_TOTAL,
        "last_tool": last_tool,
        "last_output": truncate(last_output, OUTPUT_PREVIEW_MAX),
        "updated_at": now_iso(),
    });
    write_progress(app, card_id, progress).await;
}

/// Persist a progress snapshot into the card state and publish the event.
/// The card's state still holds a run's progress.
fn has_progress(card: &CardRow) -> bool {
    card.agent_state
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .is_some_and(|v| v.get(RUN_PROGRESS_KEY).is_some_and(|p| !p.is_null()))
}

async fn write_progress(app: &TaskApp, card_id: i64, progress: serde_json::Value) {
    let Ok(Some(card)) = app.cards.get(card_id).await else {
        return;
    };
    let mut state = card
        .agent_state
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    state.insert(RUN_PROGRESS_KEY.to_owned(), progress);
    let Ok(state) = serde_json::to_string(&state) else {
        return;
    };
    if app.cards.set_agent_state(card_id, &state).await.is_ok() {
        crate::app::events::publish(crate::app::events::EventKind::Card);
    }
}

/// Posts the run's terminal output (result + transcript tail) to the card as
/// a comment, keeps the files for the card's next run, then tears the slot
/// down. Runs on every sandbox exit path.
async fn teardown(
    app: &TaskApp,
    card: &CardRow,
    wt: &WorkTree,
    slot: &str,
    agent: &str,
    (work_tree, started): (&Path, std::time::SystemTime),
    purpose: Purpose,
) {
    let card_id = card.id;
    if purpose == Purpose::Work {
        keep_artifacts(app, card, agent, work_tree, started).await;
    }
    keep_files(card_id, work_tree).await;
    match wt.finish(slot).await {
        // a judge's terminal is in the card's history already
        Ok(_) if purpose == Purpose::Judge => {}
        Ok(out) => {
            let transcript = transcript_of(&out);
            if let Err(e) = app
                .store
                .add_comment(
                    card_id,
                    agent,
                    &output_comment(out.result.as_deref(), &transcript),
                )
                .await
            {
                tracing::warn!(error = %e, "agent output comment failed");
            }
        }
        Err(e) => tracing::warn!(error = %e, "work tree teardown failed"),
    }
}

fn output_comment(result: Option<&str>, transcript: &str) -> String {
    let mut body = result.unwrap_or_default().to_owned();
    if !transcript.is_empty() {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str("terminal:\n");
        body.push_str(&tail(transcript, OUTPUT_COMMENT_MAX));
    }
    body
}

fn transcript_of(outcome: &TaskOutcome) -> String {
    outcome
        .state
        .history
        .iter()
        .map(|e| format!("{:?}: {}", e.role, e.content))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Saved notes for a card run's prompt: the project's shared notes, then
/// this card's own (work tree) notes.
async fn card_memory(project: Option<i64>, work_tree: &Path) -> String {
    let work_tree = work_tree.to_path_buf();
    tokio::task::spawn_blocking(move || MemNotes::new().prompt_context(project, Some(&work_tree)))
        .await
        .unwrap_or_default()
}

/// MEMORY in a card run: share → `mem_share/<project>`, own → this card's
/// work tree.
async fn save_card_memory(
    project: Option<i64>,
    work_tree: &Path,
    scope: MemScope,
    name: MemName,
    text: String,
) -> Result<String, String> {
    let work_tree = work_tree.to_path_buf();
    tokio::task::spawn_blocking(move || {
        MemNotes::new()
            .save(scope, project, Some(&work_tree), &name, &text)
            .map(|_| format!("saved {} memory note {}", scope.as_str(), name.file_name()))
    })
    .await
    .map_err(|_| "memory task panicked".to_string())?
}

pub(crate) fn call_label(call: &ToolCall) -> String {
    match call {
        ToolCall::Shell(cmd) => format!("SHELL {cmd}"),
        ToolCall::AgentRun { cmd, .. } => format!("AGENT_RUN {cmd}"),
        ToolCall::Coding { path, .. } => format!("CODING {path}"),
        ToolCall::Mcp { server, tool, args } => format!("MCP {server}.{tool} {args}"),
        ToolCall::Memory { scope, name, .. } => {
            format!("MEMORY {} {}", scope.as_str(), name.file_name())
        }
        other => format!("{other:?}"),
    }
}

/// Corrective feedback for a malformed tool offer: a stuck/invalid JSON call
/// gets the specific kat repair prompt, anything else the generic reminder.
pub(crate) fn retry_note(reply: &str) -> String {
    match check_json(reply) {
        Ok(value) => {
            let bad = latenspace::kat_tool_call::global_policy().violations(&value);
            if bad.is_empty() {
                CARD_TOOL_MALFORMED.to_owned()
            } else {
                latenspace::kat_tool_call::policy_prompt(&bad)
            }
        }
        Err(
            stuck
            @ (JsonStuck::Truncated { .. } | JsonStuck::Invalid { .. } | JsonStuck::NotObject),
        ) => repair_prompt(&stuck),
        _ => CARD_TOOL_MALFORMED.to_owned(),
    }
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Last `max` chars — evidence keeps the END of a log, where the reason
/// lives, not the start.
pub fn tail(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_owned();
    }
    chars[chars.len() - max..].iter().collect()
}

/// Recovery for models that drop the `TOOL: ` prefix: a line that starts
/// with a bare work verb, a shell code block, or a `$ ` prompt line becomes
/// the call. AGENT_RUN becomes SHELL — in a card work run it is documented
/// as an alias of the in-tree shell, not a remote agent run. Returns None
/// when the strict parser would find the call itself or nothing looks like
/// a tool line.
pub fn lenient_tool(reply: &str) -> Option<ToolCall> {
    if ToolCall::offers(reply) {
        return None;
    }
    let reply = ToolCall::visible(reply);
    if let Some(line) = bare_verb_line(reply) {
        return ToolCall::parse(&format!("{LENIENT_PREFIX}{line}"));
    }
    fenced_shell(reply)
        .or_else(|| prompt_dollar_line(reply))
        .map(ToolCall::Shell)
}

/// Whether a reply without a real tool line is an answer that only SHOWS
/// commands ("run it with: …"): text follows the block, or a lot came
/// before it. Only asked once the agent has done something.
pub fn shows_commands(reply: &str) -> bool {
    let text = ToolCall::visible(reply).trim();
    bare_verb_line(text).is_none()
        && (!text.ends_with(FENCE_MARK)
            || text.find(FENCE_MARK).unwrap_or_default() > ANNOUNCE_MAX_CHARS)
}

fn bare_verb_line(reply: &str) -> Option<String> {
    let line = reply.lines().find_map(|l| {
        let t = l.trim_start();
        let (verb, _) = t.split_once(' ')?;
        LENIENT_TOOLS
            .iter()
            .any(|k| verb.eq_ignore_ascii_case(k))
            .then_some(t)
    })?;
    let (verb, rest) = line.split_once(' ')?;
    if verb.eq_ignore_ascii_case("AGENT_RUN") {
        Some(format!("SHELL {rest}"))
    } else {
        Some(line.to_owned())
    }
}

fn prompt_dollar_line(reply: &str) -> Option<String> {
    reply.lines().map(str::trim).find_map(|l| {
        l.strip_prefix(PROMPT_SIGN)
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
            .map(str::to_owned)
    })
}

const SHELL_FENCE_TAGS: [&str; 3] = ["sh", "bash", "shell"];
const FENCE_MARK: &str = "```";
const PROMPT_SIGN: &str = "$ ";
/// Text before a code block up to this long announces the command in it.
const ANNOUNCE_MAX_CHARS: usize = 200;

/// The first shell code block as one command. In a block that shows a
/// terminal (`$ cmd` + output) only its first `$ ` line is a command.
fn fenced_shell(reply: &str) -> Option<String> {
    let mut lines = reply.lines();
    lines.find(|l| {
        l.trim()
            .strip_prefix(FENCE_MARK)
            .is_some_and(|tag| SHELL_FENCE_TAGS.contains(&tag.trim()))
    })?;
    let body: Vec<&str> = lines
        .take_while(|l| !l.trim().starts_with(FENCE_MARK))
        .collect();
    let script = body.join("\n");
    prompt_dollar_line(&script)
        .or_else(|| (!script.trim().is_empty()).then(|| script.trim().to_owned()))
}

/// Runs one model tool call in the slot — after the permission gate. Card
/// runs are unattended: bypass mode never applies and an "ask" verdict
/// means the call is not run.
async fn exec_tool(
    wt: &WorkTree,
    run: &SandboxRun,
    work_tree: &Path,
    project: Option<i64>,
    policy: &Permissions,
    grants: &[PendingCall],
    call: ToolCall,
) -> ToolStep {
    // AGENT_RUN in a card run is an alias of the in-tree shell: judge it as
    // the shell command it actually runs.
    let call = match call {
        ToolCall::AgentRun { cmd, .. } => ToolCall::Shell(cmd),
        other => other,
    };
    if let Some(stop) = gate_unattended(policy, grants, &call, &run.agent) {
        return stop;
    }
    ToolStep::Output(match call {
        ToolCall::Shell(cmd) => tool_out(wt.run(&run.slot, &cmd, run.network).await),
        // `work_tree` is the workspace the shell sees (`/workspace`).
        ToolCall::Coding { path, code } => {
            let root = work_tree.to_path_buf();
            let written = tokio::task::spawn_blocking(move || {
                core_agent::podman::write_inside(&root, &path, &code)
            })
            .await;
            match written {
                Ok(Ok(())) => "file written".to_owned(),
                Ok(Err(e)) => format!("{NOTE_WRITE_ERR}{e}"),
                Err(_) => NOTE_JOIN.to_owned(),
            }
        }
        ToolCall::Mcp { server, tool, args } => {
            tool_out(crate::app::chat::mcp_call_blocking(server, tool, args).await)
        }
        ToolCall::Memory { scope, name, text } => {
            tool_out(save_card_memory(project, work_tree, scope, name, text).await)
        }
        _ => DENIED_NOTE.to_owned(),
    })
}

/// The permission gate for an unattended run: `None` = run it; otherwise
/// the refusal note, or the call to park for a human (unless they already
/// approved this exact call once).
fn gate_unattended(
    policy: &Permissions,
    grants: &[PendingCall],
    call: &ToolCall,
    agent: &str,
) -> Option<ToolStep> {
    let verdict = PermissionGate::check(policy, call, true);
    match verdict.decision {
        Decision::Allow => None,
        Decision::Deny => Some(ToolStep::Output(PermissionGate::note(&verdict))),
        Decision::Ask => {
            let pending = PermissionGate::pending(call, &verdict, Some(agent));
            let granted = grants
                .iter()
                .any(|g| g.tool == pending.tool && g.subject == pending.subject);
            (!granted).then_some(ToolStep::NeedsApproval(pending))
        }
    }
}

fn card_state(card: &CardRow) -> serde_json::Map<String, serde_json::Value> {
    card.agent_state
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Calls a human approved once for this card's next run.
pub fn approved_calls(card: &CardRow) -> Vec<PendingCall> {
    card_state(card)
        .get(APPROVED_CALLS_KEY)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The call this card's last run is waiting on, if it is waiting.
pub fn pending_approval(card: &CardRow) -> Option<PendingCall> {
    let run: RunRecord = serde_json::from_value(card_state(card).get(RUN_KEY)?.clone()).ok()?;
    (run.status == RunStatus::NeedsApproval)
        .then_some(run.pending_approval)
        .flatten()
}

/// Told to the resumed run. A shell command is run for it (`execute_work`);
/// any other call it has to make itself, without varying it.
pub fn approved_note(call: &PendingCall) -> String {
    let next = match is_shell(call) {
        true => APPROVED_WAS_RUN,
        false => APPROVED_MAKE_IT,
    };
    format!(
        "\n[note] a person ALLOWED this exact call once: {} {} — {next}\n",
        call.tool, call.subject
    )
}

const APPROVED_WAS_RUN: &str =
    "it was run for you, its output is the last tool output. Do not repeat it; go on with the task.";
const APPROVED_MAKE_IT: &str = "make it now, unchanged.";
pub const NOTE_APPROVED_ERR: &str = "the approved command was not run: ";

fn is_shell(call: &PendingCall) -> bool {
    call.tool == PermTool::Shell.as_str()
}

/// Take the one-time approvals off the card.
async fn drop_approved(app: &TaskApp, card_id: i64) -> Result<(), StoreError> {
    let Some(card) = app.cards.get(card_id).await? else {
        return Ok(());
    };
    let mut state = card_state(&card);
    state.remove(APPROVED_CALLS_KEY);
    let state = serde_json::Value::Object(state).to_string();
    app.cards.set_agent_state(card_id, &state).await
}

/// Approve the waiting call once: the next run may make exactly that call.
/// The parked run record goes in the same write, so the card leaves the
/// approval inbox at once and a second click cannot start a second run.
pub async fn grant_pending(
    app: &TaskApp,
    card: &CardRow,
    call: PendingCall,
) -> Result<(), StoreError> {
    let mut state = card_state(card);
    state.remove(RUN_KEY);
    state.insert(
        APPROVED_CALLS_KEY.to_owned(),
        serde_json::to_value(vec![call]).map_err(|e| StoreError::BadSpec(e.to_string()))?,
    );
    app.cards
        .set_agent_state(
            card.id,
            &serde_json::to_string(&state).map_err(|e| StoreError::BadSpec(e.to_string()))?,
        )
        .await
}

/// Deny the waiting call: the run is recorded as failed and the card leaves
/// review for the failed column.
pub async fn deny_pending(
    app: &TaskApp,
    card: &CardRow,
    call: &PendingCall,
) -> Result<RunRecord, StoreError> {
    let agent = card.agent_name.clone().unwrap_or_default();
    let record = fail(
        &agent,
        &format!("{NOTE_APPROVAL_DENIED}{} {}", call.tool, call.subject),
    );
    let record = persist(
        app,
        card.id,
        card,
        &card.column_id,
        record,
        RunTimes {
            began: chrono::Utc::now(),
            trigger: task_rs::TRIGGER_MANUAL,
            facts: RunFacts {
                end: RunEnd::Denied,
                ..RunFacts::default()
            },
        },
        &Landing::Plain,
    )
    .await?;
    let note = record.output.clone().unwrap_or_default();
    log_event(app, card.id, end_event(&record.status), &note).await;
    Ok(record)
}

fn tool_out(result: Result<String, String>) -> String {
    result.unwrap_or_else(|e| e)
}

/// Resolves a model-supplied path inside the slot work tree; only normal
/// relative components pass (mirrors the podman Runner write_file contract).
pub fn resolve_in_tree(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel_path = Path::new(rel);
    let mut target = root.to_path_buf();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => target.push(part),
            _ => return Err(format!("{PATH_ESCAPE}{rel}")),
        }
    }
    Ok(target)
}

/// MCP tools this agent may call (empty when none are connected or its
/// tool list leaves `mcp` out).
fn mcp_offer(cfg: &AgentConfigRow) -> String {
    let tools = ToolSet::from_names(&cfg.allowed_tools).unwrap_or_else(|_| ToolSet::all());
    crate::domain::service::prompt::Prompt::mcp_offer(&tools)
}

/// Fed to a text-mode run that has MCP tools: one call per reply, then a
/// plain final answer.
pub const MCP_TEXT_HINT: &str = "Call at most one MCP tool per reply (a single TOOL: MCP line). Tool results are appended below. When you have what you need, reply with the final answer only (no tool line).\n";
pub const MCP_RESULT_LABEL: &str = "\n\nTool result for ";

/// Text-mode run with MCP tools: a short tool loop (no sandbox). Every call
/// passes the unattended gate — an `ask` parks the card for approval
/// exactly like a sandbox run.
async fn infer_with_mcp(
    app: &TaskApp,
    engine: &Arc<dyn Inference>,
    cfg: &AgentConfigRow,
    card: &CardRow,
    agent: &str,
    base: String,
    offer: String,
) -> RunRecord {
    let policy = cfg.permissions();
    let grants = approved_calls(card);
    let mut transcript = String::new();
    for _ in 0..crate::domain::service::prompt::TOOL_ROUNDS_MAX {
        let prompt = format!("{base}{TEXT_SEP}{offer}{MCP_TEXT_HINT}{transcript}");
        let reply =
            match submit_retry(app, card.id, engine, None, cfg, prompt, INFER_MAX_TOKENS).await {
                Ok(reply) => reply.text,
                Err(e) => return fail(agent, &format!("{NOTE_INFER_ERR}{e}")),
            };
        let call = match ToolCall::parse(&reply) {
            Some(call @ ToolCall::Mcp { .. }) => call,
            // any other reply (or a non-MCP tool, which text mode cannot
            // run) is the final answer
            _ => {
                return RunRecord {
                    agent: agent.to_owned(),
                    status: RunStatus::Ok,
                    output: Some(reply),
                    finished_at: now_iso(),
                    pending_approval: None,
                    message: None,
                };
            }
        };
        let label = call_label(&call);
        let out = match gate_unattended(&policy, &grants, &call, agent) {
            Some(ToolStep::Output(note)) => note,
            Some(ToolStep::NeedsApproval(pending)) => {
                let note = format!(
                    "{NOTE_WAITING_APPROVAL}{} {}",
                    pending.tool, pending.subject
                );
                log_event(app, card.id, RUN_EVENT_NOTE, &note).await;
                return RunRecord {
                    agent: agent.to_owned(),
                    status: RunStatus::NeedsApproval,
                    output: Some(note),
                    finished_at: now_iso(),
                    pending_approval: Some(pending),
                    message: None,
                };
            }
            None => match call {
                ToolCall::Mcp { server, tool, args } => {
                    tool_out(crate::app::chat::mcp_call_blocking(server, tool, args).await)
                }
                _ => DENIED_NOTE.to_owned(),
            },
        };
        log_event(app, card.id, RUN_EVENT_TOOL, &label).await;
        log_event(app, card.id, RUN_EVENT_OUT, &out).await;
        transcript.push_str(MCP_RESULT_LABEL);
        transcript.push_str(&label);
        transcript.push_str(":\n");
        transcript.push_str(&truncate(&out, TOOL_OUTPUT_MAX));
    }
    fail(
        agent,
        &format!(
            "{NOTE_ROUNDS_OUT}{NOTE_TRANSCRIPT}{}",
            tail(&transcript, TRANSCRIPT_TAIL_MAX)
        ),
    )
}

/// Keep image/HTML files the run wrote, before the work tree is deleted.
/// Best effort: a failure is logged and never fails the run.
async fn keep_artifacts(
    app: &TaskApp,
    card: &CardRow,
    agent: &str,
    work_tree: &Path,
    started: std::time::SystemTime,
) {
    let origin = crate::app::artifact::ArtifactOrigin {
        agent: agent.to_owned(),
        thread_id: None,
        card_id: Some(card.id),
        project_id: card.project_id,
    };
    let root = work_tree.to_path_buf();
    let found = tokio::task::spawn_blocking(move || {
        crate::app::artifact::scan_tree(&root, started)
            .into_iter()
            .filter_map(|rel| {
                crate::app::artifact::read_artifact(
                    &root,
                    &rel,
                    task_rs::ArtifactSource::CardRun,
                    &origin,
                )
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    let mut kept = 0usize;
    for a in found {
        let path = a.path.clone();
        match app.store.add_artifact(&a).await {
            Ok(_) => kept += 1,
            Err(e) => tracing::warn!("card {}: artifact {path} not kept: {e}", card.id),
        }
    }
    if kept > 0 {
        crate::app::events::publish(crate::app::events::EventKind::Artifact);
    }
}
