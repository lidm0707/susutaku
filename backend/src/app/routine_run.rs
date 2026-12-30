//! Runs a routine and records a `RoutineRun`. By [`task_rs::RoutineKind`]:
//! `agent` submits its instruction to the model (through the named agent's
//! config when set); `script` runs its script (Rust by default) in a podman sandbox slot
//! (same manager + limits as card runs); `script_agent` runs the script, then
//! hands its output to the agent with the instruction. Routines never touch
//! the task board — recurring automation is a separate entity from tasks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use task_rs::{
    APPROVAL_TTL_HOURS, ROUTINE_TRIGGER_MANUAL, ROUTINE_TRIGGER_REPLY, ROUTINE_TRIGGER_RESUME,
    RoutineKind, RoutineRow, RoutineRunRow, StoreError,
};

use task_rs::{ApprovalCall, ApprovalNew, ApprovalRow, Decision, Permissions};

use crate::domain::valueobject::{MemName, MemScope};
use crate::domain::{
    PendingCall, PermissionGate, Prompt, TOOL_RESULT_HEADER, TOOL_WEB_INSTRUCTION, ToolCall,
    ToolKind, ToolSet,
};
use crate::infra::mem_notes::{MemNotes, OWN_MEM_DIR};
use crate::infra::postgres::Store;
use crate::port::outbound::{Fetcher, Inference, MemNoteStore, ModelEngines, Searcher};

use super::card_run::{SLOT_KEY_SEP, WorkTree};

use super::task::TaskApp;

/// Reply budget of one routine run; routines write reports, so keep room.
pub const INFER_MAX_TOKENS: usize = 4096;
pub const NOTE_NO_ENGINE: &str = "no inference engine configured";
pub const NOTE_NO_SANDBOX: &str = "no sandbox (work tree manager) available to run the script";

/// Tool calls one routine run may make before it must answer.
pub const ROUTINE_TOOL_ROUNDS: usize = 12;

/// Every routine keeps one folder here (`<root>/<routine id>`): the files
/// its agent writes and its own memory notes. Kept between runs, removed
/// with the routine.
pub const ROUTINES_ROOT: &str = "work/routines";
/// Files one routine folder may hold (a runaway routine cannot fill the disk
/// with entries; each file is at most one model reply).
pub const FOLDER_FILES_MAX: usize = 200;
/// File names of the folder listed in the prompt.
pub const FOLDER_LIST_MAX: usize = 60;
/// Earlier runs shown to a new run, and how much of each (chars).
pub const EARLIER_RUNS_MAX: i64 = 3;
pub const EARLIER_RUN_CHARS: usize = 1500;
/// Times a reply cut at the length limit is asked to continue.
pub const CONTINUE_MAX: usize = 3;
/// A reply this close to [`INFER_MAX_TOKENS`] counts as cut off.
pub const CUT_MARGIN_TOKENS: usize = 8;
/// A whole HTML page ends with this tag: once it is there, a reply that hit
/// the length limit is complete, not cut.
const HTML_END_TAG: &str = "</html>";
/// A tool block ends with this tag: a cut reply that reached it is whole.
const INVOKE_END_TAG: &str = "</invoke>";

pub const NOTE_FILE_WRITTEN: &str = "file written";
pub const NOTE_NO_FOLDER: &str = "this run has no folder to write to";
pub const NOTE_FOLDER_FULL: &str = "the routine folder is full: overwrite an existing file instead";
pub const NOTE_SYMLINK: &str = "refused: that path is a symlink";
pub const NOTE_NO_BOARD: &str = "the board cannot be read in this run";
/// Fed back when a reply holding a tool call was cut at the length limit.
pub const NOTE_CALL_CUT: &str = "your reply was cut off at the length limit before the tool call was complete, even after being continued: nothing was run. Send a smaller call (split a long file into several files).";
/// Appended when a final answer is still cut after [`CONTINUE_MAX`] tries.
pub const NOTE_CUT: &str = "\n\n[output cut off at the length limit]";
pub(crate) const CONTINUE_HEAD: &str = "\n\n--- your answer so far (it was cut off at the length limit) ---\n";
pub(crate) const CONTINUE_TAIL: &str = "\n\n--- continue exactly where it stopped: write only the rest, repeat nothing, no TOOL line ---\n";
pub const FILES_WRITTEN_HEAD: &str = "\n\n---\nfiles written this run (kept in the routine folder ";
pub const EARLIER_RUNS_HEAD: &str = "--- your earlier runs of this routine, newest first (continue from them; do not start over) ---\n";
pub const EARLIER_RUNS_TAIL: &str = "--- end of earlier runs ---\n\n";
pub const FOLDER_LIST_HEAD: &str = "--- files already in this routine's folder ---\n";
pub const FOLDER_LIST_MORE: &str = "… more files not listed\n";
/// Cap on one tool result fed back into the prompt (chars).
pub const TOOL_RESULT_MAX: usize = 6000;
pub const NOTE_ROUNDS_OUT: &str =
    "routine ended: out of tool rounds before the agent wrote its answer";
pub const NOTE_INFER_ERR: &str = "inference failed: ";
pub const NOTE_INFER_DROPPED: &str = "inference: engine dropped or rejected the job";
const NOTE_TOOL_ERROR: &str = "tool failed: ";
const NOTE_NO_RESULTS: &str = "no results";
const NOTE_TASK_PANIC: &str = "tool task panicked";
/// Fed back when the model calls anything but the offered tools.
/// Fed back when the reply tries a tool call that does not parse (a broken
/// `<invoke>` block, a bad `TOOL:` line): nothing ran, here is the format.
pub const NOTE_TOOL_MALFORMED: &str = "malformed tool call: nothing was run. A file is written with exactly <invoke name=\"coding\"><parameter name=\"path\">relative/path</parameter><parameter name=\"code\">complete file content</parameter></invoke>; other tools are one `TOOL:` line (like `TOOL: SEARCH <query>`). Repeat the call well-formed, or write the final answer.";
pub const NOTE_TOOL_UNAVAILABLE: &str = "that tool is not available in a routine run: nothing was run. Only the tools listed above exist here. Write the final answer, or call an offered tool as one `TOOL:` line (like `TOOL: SEARCH <query>` / `TOOL: FETCH <url>`).";
pub(crate) const CALLED_HEAD: &str = "\n\nYou called: ";
/// Appended once the tool rounds are used up: one last, tool-free reply.
pub const FINAL_NOW: &str = "\n\nNo more tool calls are allowed. Write the final answer now from what you have — no TOOL line.";

/// Tells the model what a routine run is, so it writes the deliverable
/// instead of answering like a chat ("I cannot send this to your inbox").
pub const CONTEXT_HEAD: &str = "ROUTINE RUN: you are running unattended as the scheduled routine ";
pub const CONTEXT_RULES: &str = "Nobody is chatting with you: do not ask questions, offer options, or suggest the user come back later. Your final reply IS the deliverable — write the content itself, in the language of the instruction.\n";
/// Stops "ask the owner to enable the browser/shell permission" replies.
pub const CONTEXT_TOOLS: &str = "TOOLS: only the tools listed in this prompt exist in a routine run. There is no browser and no shell here, and no permission turns one on — never tell the owner to enable them. If a step needs a tool you do not have, say in one line that it was not done and why. Report only what really happened: a file exists only after its write call answered `file written`, and you cannot run code here.\n";
pub const CONTEXT_DELIVERY: &str = "DELIVERY (done by the system, not by you): your final reply is saved to this routine's run history and a finish notification goes to the inbox";
pub const CONTEXT_DISCORD_ON: &str = ", and it is posted to Discord";
pub const CONTEXT_DELIVERY_TAIL: &str = ". Never say you cannot schedule, send or deliver it.\n";
pub const CONTEXT_NO_WEB: &str = "WEB: you have NO web access in this run. If the task needs live data, name the missing data in one line and then give the best answer you can.\n";
pub const CONTEXT_WEB: &str = "WEB: you have live web access through the tools below. For anything current (prices, news, dates) call them first — never answer current facts from memory.\n";

/// Manager agent name of a routine's sandbox: one image cache per routine,
/// so packages a script installs are there on its next run.
pub const SCRIPT_AGENT_PREFIX: &str = "routine-";
/// Manager task string of a script run (slot key `routine-<id>#run`).
pub const SCRIPT_TASK: &str = "run";
/// Heads of the script output inside a `script_agent` prompt.
const SCRIPT_OUTPUT_HEAD: &str = "\n\n--- output of this routine's script ---\n";
const SCRIPT_FAILED_HEAD: &str = "\n\n--- this routine's script FAILED; its output ---\n";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoutineRunStatus {
    Ok,
    Failed,
    /// The run stopped on a call only the owner can allow; it continues once
    /// the request is answered.
    NeedsApproval,
}

/// A run parked on an approval request.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct Parked {
    pub request_id: i64,
    #[schema(value_type = Object)]
    pub call: PendingCall,
}

/// What opens the transcript of a resumed run.
const RESUME_NOTE: &str = "the owner ALLOWED this exact call — make it again now, unchanged, and it will run. Any other call that needs approval stops the run again.";
/// Failure note of a parked run whose request was denied.
pub const NOTE_PARKED_DENIED: &str =
    "approval denied: the owner denied the call this run waited on";
/// Failure note of a parked run nobody answered in time.
pub const NOTE_PARKED_TIMEOUT: &str =
    "approval timed out: nobody allowed the call this run waited on";
/// Failure note of a parked run that cannot continue (routine or resume text gone).
pub const NOTE_PARKED_LOST: &str =
    "approval lost: the run this request belonged to cannot be continued";

/// A reply sent from a run's HTML page: the routine runs again with its
/// previous output and what the user submitted.
#[derive(Debug, Clone)]
pub struct RoutineReply {
    pub previous_output: String,
    pub text: String,
}

const REPLY_PREVIOUS_HEAD: &str = "\n\n--- your previous output ---\n";
const REPLY_USER_HEAD: &str = "\n\n--- the user replied (from the page you made) ---\n";
const REPLY_TAIL: &str = "\n\nContinue from the reply.";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct RoutineRun {
    pub status: RoutineRunStatus,
    pub output: String,
    /// Set when the run is parked on an approval request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked: Option<Parked>,
}

/// Web tools a routine run may call (search + fetch).
#[derive(Clone)]
pub struct WebTools {
    pub searcher: Arc<dyn Searcher>,
    pub fetcher: Arc<dyn Fetcher>,
}

impl WebTools {
    pub fn new(searcher: Arc<dyn Searcher>, fetcher: Arc<dyn Fetcher>) -> Self {
        Self { searcher, fetcher }
    }
}

/// What a routine run can use: the shared model engine, the provider
/// registry (an agent's `provider:model`), the sandbox manager for script
/// kinds, and the web tools of the agent step (none = a text-only agent).
/// Any of them may be missing (tests, misconfigured hosts).
#[derive(Clone, Copy, Default)]
pub struct RoutineRunners<'a> {
    pub engine: Option<&'a Arc<dyn Inference>>,
    pub engines: Option<&'a dyn ModelEngines>,
    pub wt: Option<&'a WorkTree>,
    pub web: Option<&'a WebTools>,
}

/// Facts about one run the context block is rendered from.
#[derive(Debug, Clone, Copy)]
pub struct RunFacts<'a> {
    pub name: &'a str,
    pub trigger: &'a str,
    /// Current time, RFC 3339 UTC.
    pub now: &'a str,
    /// The run's output is posted to Discord.
    pub discord: bool,
    /// The run was offered at least one web tool.
    pub web: bool,
}

/// The folder a routine keeps between runs.
pub fn routine_folder(routine_id: i64) -> PathBuf {
    Path::new(ROUTINES_ROOT).join(routine_id.to_string())
}

/// Remove a deleted routine's folder; best effort.
pub fn forget_folder(routine_id: i64) {
    let folder = routine_folder(routine_id);
    if let Err(e) = std::fs::remove_dir_all(&folder)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("routine {routine_id}: folder not removed: {e}");
    }
}

/// Relative paths of the regular files in a routine folder, sorted; the
/// notes folder and symlinks are skipped.
pub fn folder_files(folder: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && entry.file_name() != OWN_MEM_DIR {
                walk(root, &path, out);
            } else if kind.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(folder, folder, &mut out);
    out.sort();
    out
}

/// The folder listing for the prompt; empty when the folder holds nothing.
pub fn folder_block(files: &[String]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let mut out = FOLDER_LIST_HEAD.to_owned();
    for name in files.iter().take(FOLDER_LIST_MAX) {
        out.push_str("- ");
        out.push_str(name);
        out.push('\n');
    }
    if files.len() > FOLDER_LIST_MAX {
        out.push_str(FOLDER_LIST_MORE);
    }
    out.push('\n');
    out
}

/// Earlier runs as prompt text so a run continues instead of starting over;
/// empty when there are none.
pub fn earlier_runs_block(runs: &[RoutineRunRow]) -> String {
    if runs.is_empty() {
        return String::new();
    }
    let mut out = EARLIER_RUNS_HEAD.to_owned();
    for run in runs {
        let status = match run.ok {
            true => "ok",
            false => "failed",
        };
        out.push_str(&format!(
            "[{} · {} · {status}]\n{}\n\n",
            run.started_at,
            run.trigger,
            clip(&run.output, EARLIER_RUN_CHARS)
        ));
    }
    out.push_str(EARLIER_RUNS_TAIL);
    out
}

/// The call a resumed run may make once without asking.
#[derive(Debug)]
pub struct ApprovedCall {
    pub call: PendingCall,
    used: AtomicBool,
}

impl ApprovedCall {
    pub fn new(call: PendingCall) -> Self {
        Self {
            call,
            used: AtomicBool::new(false),
        }
    }

    /// Take the grant for `call` if it is still unused and matches.
    fn take(&self, call: &ToolCall) -> bool {
        let (tool, subject) = PermissionGate::request(call);
        self.call.tool == tool.as_str()
            && self.call.subject == subject
            && !self.used.swap(true, Ordering::SeqCst)
    }
}

/// Where a parked run is recorded: the routine it belongs to.
#[derive(Debug, Clone, Copy)]
pub struct Park<'a> {
    pub routine_id: i64,
    pub agent: &'a str,
}

/// What the tool loop of one run works with.
#[derive(Clone, Copy)]
pub struct RunTools<'a> {
    pub web: Option<&'a WebTools>,
    pub offer: WebOffer,
    pub policy: &'a Permissions,
    /// The routine's kept folder: files and its own notes.
    pub folder: Option<&'a Path>,
    /// Board reads (`BOARD_LIST`, `ROUTINE_SHOW`).
    pub store: Option<&'a Store>,
    /// Set for a real routine run: a call that asks parks the run instead of
    /// being skipped. None (tests, text-only loops) keeps the old behaviour.
    pub park: Option<Park<'a>>,
    /// The one call a resumed run may make without asking.
    pub approved: Option<&'a ApprovedCall>,
}

/// The routine context block that opens every routine prompt.
pub fn routine_context(facts: &RunFacts<'_>) -> String {
    let discord = if facts.discord {
        CONTEXT_DISCORD_ON
    } else {
        ""
    };
    let web = if facts.web {
        CONTEXT_WEB
    } else {
        CONTEXT_NO_WEB
    };
    format!(
        "{CONTEXT_HEAD}\"{}\" (trigger: {}; current time: {} UTC).\n{CONTEXT_RULES}{CONTEXT_DELIVERY}{discord}{CONTEXT_DELIVERY_TAIL}{web}{CONTEXT_TOOLS}\n",
        facts.name, facts.trigger, facts.now
    )
}

/// Execute one routine run and store its record. Owner-driven: the API gate
/// keeps this behind the owner role; the scheduler passes the same path.
/// A run that parks on an approval stores no run record yet (it has not
/// ended) and makes the scheduler leave the routine alone until answered.
pub async fn run_routine(
    app: &TaskApp,
    store: &crate::infra::postgres::Store,
    runners: RoutineRunners<'_>,
    routine: &RoutineRow,
    trigger: &'static str,
    reply: Option<&RoutineReply>,
) -> Result<RoutineRun, StoreError> {
    if store.routine_waiting_approval(routine.id).await?.is_some() {
        return Err(StoreError::RoutineWaitingApproval);
    }
    let outcome = execute(app, runners, routine, trigger, reply).await;
    if outcome.status == RoutineRunStatus::NeedsApproval {
        crate::app::events::publish(crate::app::events::EventKind::Notification);
        return Ok(outcome);
    }
    finish_run(store, routine, trigger, &outcome).await?;
    Ok(outcome)
}

/// Record a run that really ended: run row, inbox alert, Discord.
async fn finish_run(
    store: &crate::infra::postgres::Store,
    routine: &RoutineRow,
    trigger: &str,
    outcome: &RoutineRun,
) -> Result<(), StoreError> {
    let ok = outcome.status == RoutineRunStatus::Ok;
    let summary = summarize(outcome);
    store
        .record_routine_run(routine.id, trigger, ok, &outcome.output)
        .await?;
    // Inbox finish alert; best effort, never fails the run.
    let note = task_rs::NotificationNew::routine_run(routine.id, &routine.name, ok, &summary);
    if let Err(e) = store.add_notification(&note).await {
        tracing::warn!(
            "routine {}: finish notification not stored: {e}",
            routine.id
        );
    }
    discord_alert(routine, ok, trigger, &outcome.output);
    crate::app::events::publish(crate::app::events::EventKind::Notification);
    Ok(())
}

/// The Discord webhook this routine posts to, when it opted in and one is set.
fn discord_target(routine: &RoutineRow) -> Option<String> {
    routine
        .discord_notify
        .then(crate::infra::alerts::read_webhook)
        .flatten()
}

/// Fire-and-forget Discord post when the routine opts in and a webhook is set.
fn discord_alert(routine: &RoutineRow, ok: bool, trigger: &str, output: &str) {
    let Some(url) = discord_target(routine) else {
        return;
    };
    // Stored mentions were validated on save; a bad row just pings nobody.
    let mentions = task_rs::parse_discord_mentions(&routine.discord_mention).unwrap_or_default();
    let post = crate::infra::alerts::RoutinePost {
        name: routine.name.clone(),
        agent: crate::infra::settings::default_agent::or_default(Some(&routine.agent))
            .unwrap_or_default(),
        trigger: trigger.to_owned(),
        ok,
        output: output.to_owned(),
        mentions,
    };
    tokio::task::spawn_blocking(move || crate::infra::alerts::notify_routine_finished(&url, &post));
}

/// Manual run from the API (a plain "run now", or a reply from the last
/// run's page); returns the run plus the freshly stored row.
pub async fn run_routine_manual(
    app: &TaskApp,
    store: &crate::infra::postgres::Store,
    runners: RoutineRunners<'_>,
    routine: &RoutineRow,
    reply: Option<&RoutineReply>,
) -> Result<(RoutineRun, Option<RoutineRunRow>), StoreError> {
    let trigger = if reply.is_some() {
        ROUTINE_TRIGGER_REPLY
    } else {
        ROUTINE_TRIGGER_MANUAL
    };
    let run = run_routine(app, store, runners, routine, trigger, reply).await?;
    if run.status == RoutineRunStatus::NeedsApproval {
        return Ok((run, None));
    }
    let row = store
        .latest_routine_run(routine.id)
        .await?
        .ok_or(StoreError::NoSuchRoutine)?;
    Ok((run, Some(row)))
}

/// Continue the routine run parked on `request`: the allowed call runs once,
/// the model continues from the saved transcript. The run record is written
/// when the continued run ends (or parks again on a new request).
pub async fn resume_routine(
    app: &TaskApp,
    store: &crate::infra::postgres::Store,
    runners: RoutineRunners<'_>,
    request: &ApprovalRow,
) -> Result<RoutineRun, StoreError> {
    let Some(routine_id) = request.routine_id else {
        return Err(StoreError::NoSuchApproval);
    };
    let Some(routine) = store.get_routine(routine_id).await? else {
        return Err(StoreError::NoSuchRoutine);
    };
    let Some(base) = request.resume.as_deref() else {
        return close_parked(store, request, NOTE_PARKED_LOST)
            .await
            .map(|()| fail(NOTE_PARKED_LOST));
    };
    let outcome = match continue_run(app, runners, &routine, request, base).await {
        Some(run) => run,
        // The approval stands; only the engine to continue with is missing.
        None => fail(NOTE_NO_ENGINE),
    };
    if outcome.status == RoutineRunStatus::NeedsApproval {
        crate::app::events::publish(crate::app::events::EventKind::Notification);
        return Ok(outcome);
    }
    finish_run(store, &routine, ROUTINE_TRIGGER_RESUME, &outcome).await?;
    Ok(outcome)
}

/// Close a parked run whose request ended without an allow.
async fn close_parked(
    store: &crate::infra::postgres::Store,
    request: &ApprovalRow,
    note: &str,
) -> Result<(), StoreError> {
    let routine = match request.routine_id {
        Some(id) => store.get_routine(id).await?,
        None => None,
    };
    let Some(routine) = routine else {
        return Ok(());
    };
    finish_run(store, &routine, ROUTINE_TRIGGER_RESUME, &fail(note)).await
}

/// Deny the call a routine run waits on: the run is recorded as failed.
pub async fn deny_routine_approval(
    store: &crate::infra::postgres::Store,
    request: &ApprovalRow,
) -> Result<(), StoreError> {
    close_parked(store, request, NOTE_PARKED_DENIED).await
}

/// Close every routine request nobody answered within
/// [`APPROVAL_TTL_HOURS`]; each parked run is recorded as failed.
pub async fn expire_routine_approvals(store: &crate::infra::postgres::Store) -> usize {
    let Ok(ids) = store.expire_approvals(APPROVAL_TTL_HOURS).await else {
        return 0;
    };
    for id in &ids {
        let request = store.approval(*id).await.ok().flatten();
        if let Some(request) = request
            && let Err(e) = close_parked(store, &request, NOTE_PARKED_TIMEOUT).await
        {
            tracing::warn!("approval {id}: expired run not recorded: {e}");
        }
    }
    ids.len()
}

async fn execute(
    app: &TaskApp,
    runners: RoutineRunners<'_>,
    routine: &RoutineRow,
    trigger: &str,
    reply: Option<&RoutineReply>,
) -> RoutineRun {
    let ask = Ask {
        routine,
        trigger,
        reply,
    };
    match routine.kind {
        RoutineKind::Agent => ask_agent(app, runners, ask, None).await,
        RoutineKind::Script => run_script(runners.wt, routine).await,
        RoutineKind::ScriptAgent => {
            let script = run_script(runners.wt, routine).await;
            let mut run = ask_agent(app, runners, ask, Some(&script)).await;
            // A failed script fails the run even when the agent reported on it.
            if script.status == RoutineRunStatus::Failed {
                run.status = RoutineRunStatus::Failed;
            }
            run
        }
    }
}

/// Run the routine's script in its own sandbox slot (`routine-<id>#run`):
/// write it into the fresh work tree (from inside the sandbox), run it the way its [`task_rs::ScriptLang`]
/// says (Rust: `rustc` then the binary; stderr merged), tear the
/// slot down. A non-zero exit fails the run with the script's output.
async fn run_script(wt: Option<&WorkTree>, routine: &RoutineRow) -> RoutineRun {
    let Some(wt) = wt else {
        return fail(NOTE_NO_SANDBOX);
    };
    let agent = format!("{SCRIPT_AGENT_PREFIX}{}", routine.id);
    let slot = format!("{agent}{SLOT_KEY_SEP}{SCRIPT_TASK}");
    let image = Some(routine.image.trim())
        .filter(|i| !i.is_empty())
        .map(str::to_owned);
    if let Err(e) = wt.spawn_task(&agent, &slot, SCRIPT_TASK, image).await {
        return fail(&format!("sandbox not started: {e}"));
    }
    let cmd = routine.script_lang.write_and_run(&routine.script);
    let result = wt.run(&slot, &cmd, routine.network).await;
    if let Err(e) = wt.finish(&slot).await {
        tracing::warn!("routine {}: sandbox teardown: {e}", routine.id);
    }
    match result {
        Ok(output) => RoutineRun {
            status: RoutineRunStatus::Ok,
            output,
            parked: None,
        },
        Err(e) => fail(&e),
    }
}

/// Everything a run needs before the first model call: the engine, the
/// policy, the folder and the offered tools, plus the agent's config.
struct Prepared {
    target: Arc<dyn Inference>,
    tools: ToolSet,
    policy: Permissions,
    folder: PathBuf,
    has_folder: bool,
    offered: WebOffer,
    cfg: Option<task_rs::AgentConfigRow>,
}

/// Resolve the agent behind `routine` and what it may use in this run.
async fn prepare(
    app: &TaskApp,
    runners: RoutineRunners<'_>,
    routine: &RoutineRow,
) -> Option<Prepared> {
    let engine = runners.engine?;
    // A named agent contributes its persona/prompt/output-format, its tool
    // list and its permission policy; the routine's instruction is the task
    // text. The agent's configured model
    // routes through `engines` first (cloud models), else the shared engine.
    // No agent on the routine → the saved default agent, if any.
    let cfg = match crate::infra::settings::default_agent::or_default(Some(&routine.agent)) {
        None => None,
        Some(name) => app.agents.by_name(&name).await.ok().flatten(),
    };
    // Same fallbacks as chat: a stale tool list must not mute the agent, and
    // an agentless run gets the default policy (read-only tools run).
    let (tools, policy) = match &cfg {
        Some(cfg) => (
            ToolSet::from_names(&cfg.allowed_tools).unwrap_or_else(|_| ToolSet::all()),
            cfg.permissions(),
        ),
        None => (ToolSet::all(), Permissions::default()),
    };
    let folder = routine_folder(routine.id);
    let has_folder = std::fs::create_dir_all(&folder).is_ok();
    let offered =
        offered_web(runners.web, &tools, &policy).with_local(has_folder, true, &tools, &policy);
    let model = cfg.as_ref().map(|c| c.model.trim()).unwrap_or("");
    let target = runners
        .engines
        .and_then(|e| e.engine_for(model))
        .filter(|_| !model.is_empty())
        .unwrap_or_else(|| Arc::clone(engine));
    Some(Prepared {
        target,
        tools,
        policy,
        folder,
        has_folder,
        offered,
        cfg,
    })
}

/// One question to the agent: which routine, why it runs, a page reply.
#[derive(Clone, Copy)]
struct Ask<'a> {
    routine: &'a RoutineRow,
    trigger: &'a str,
    reply: Option<&'a RoutineReply>,
}

/// Ask the agent: the routine context block, its persona + the instruction
/// (+ the script's output for `script_agent`, + a page reply) through its
/// model, with the web tools its tool list and policy offer.
async fn ask_agent(
    app: &TaskApp,
    runners: RoutineRunners<'_>,
    ask: Ask<'_>,
    script: Option<&RoutineRun>,
) -> RoutineRun {
    let Ask {
        routine,
        trigger,
        reply,
    } = ask;
    let Some(p) = prepare(app, runners, routine).await else {
        return fail(NOTE_NO_ENGINE);
    };
    let Prepared {
        ref target,
        tools,
        policy: _,
        ref folder,
        has_folder,
        offered,
        ref cfg,
    } = p;
    let now = super::card_run::now_iso();
    let mut prompt = routine_context(&RunFacts {
        name: &routine.name,
        trigger,
        now: &now,
        discord: discord_target(routine).is_some(),
        web: offered.web(),
    });
    // Shared notes, then this routine's own notes from earlier runs.
    prompt.push_str(&MemNotes::new().prompt_context(None, has_folder.then_some(folder.as_path())));
    if let Some(cfg) = &cfg {
        for body in [&cfg.persona, &cfg.prompt, &cfg.output] {
            if !body.is_empty() {
                prompt.push_str(body);
                prompt.push('\n');
            }
        }
    }
    prompt.push_str(&offered.instruction(&tools));
    let earlier = app
        .store
        .routine_runs_page(routine.id, EARLIER_RUNS_MAX, 0)
        .await
        .map(|(runs, _)| runs)
        .unwrap_or_default();
    prompt.push_str(&earlier_runs_block(&earlier));
    if has_folder {
        prompt.push_str(&folder_block(&folder_files(folder)));
    }
    prompt.push_str(&routine.instruction);
    if let Some(s) = script {
        prompt.push_str(match s.status {
            RoutineRunStatus::Ok => SCRIPT_OUTPUT_HEAD,
            _ => SCRIPT_FAILED_HEAD,
        });
        prompt.push_str(&s.output);
    }
    if let Some(r) = reply {
        prompt.push_str(REPLY_PREVIOUS_HEAD);
        prompt.push_str(&r.previous_output);
        prompt.push_str(REPLY_USER_HEAD);
        prompt.push_str(&r.text);
        prompt.push_str(REPLY_TAIL);
    }
    let park = Park {
        routine_id: routine.id,
        agent: agent_name(cfg, routine),
    };
    let run_tools = run_tools(app, runners, &p, Some(park), None);
    run_loop(target, &run_tools, prompt).await
}

/// The agent a run is attributed to: the named one, else the routine's own
/// (possibly empty) agent field.
fn agent_name<'a>(cfg: &'a Option<task_rs::AgentConfigRow>, routine: &'a RoutineRow) -> &'a str {
    cfg.as_ref()
        .map_or(routine.agent.as_str(), |c| c.name.as_str())
}

/// The tools of one run over a prepared setup.
fn run_tools<'a>(
    app: &'a TaskApp,
    runners: RoutineRunners<'a>,
    p: &'a Prepared,
    park: Option<Park<'a>>,
    approved: Option<&'a ApprovedCall>,
) -> RunTools<'a> {
    RunTools {
        web: runners.web,
        offer: p.offered,
        policy: &p.policy,
        folder: p.has_folder.then_some(p.folder.as_path()),
        store: Some(app.store.as_ref()),
        park,
        approved,
    }
}

/// Continue a parked run from `base`: the allowed call may run once, then
/// the loop goes on as usual. None when the run cannot be set up (no engine).
async fn continue_run(
    app: &TaskApp,
    runners: RoutineRunners<'_>,
    routine: &RoutineRow,
    request: &ApprovalRow,
    base: &str,
) -> Option<RoutineRun> {
    let p = prepare(app, runners, routine).await?;
    let approved = ApprovedCall::new(pending_call(request));
    let park = Park {
        routine_id: routine.id,
        agent: agent_name(&p.cfg, routine),
    };
    let tools = run_tools(app, runners, &p, Some(park), Some(&approved));
    Some(run_loop(&p.target, &tools, base.to_owned()).await)
}

/// The saved call of a request, as the model is told about it.
pub fn pending_call(request: &ApprovalRow) -> PendingCall {
    PendingCall {
        tool: request.tool.clone(),
        subject: request.subject.clone(),
        reason: request.reason.clone(),
        why: request.why.clone(),
        suggested_rule: request.suggested_rule.clone(),
        agent: request.agent.clone(),
    }
}

/// The tools one run may call: the agent's tool list minus what its policy
/// removes outright. Web tools need `WebTools`; MCP needs a connected server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WebOffer {
    pub search: bool,
    pub fetch: bool,
    /// `TOOL: MCP server.tool {json}` on the owner's connected servers.
    pub mcp: bool,
    /// Write files into the routine's kept folder.
    pub files: bool,
    /// Save memory notes (own = this routine's, share = everyone's).
    pub memory: bool,
    /// Read the board and other routines (`BOARD_LIST`, `ROUTINE_SHOW`).
    pub board: bool,
}

pub const ROUTINE_FILES_INSTRUCTION: &str = "FILES: this routine has its own folder, kept between runs. To create or overwrite a file in it, reply with ONLY this block:\n<invoke name=\"coding\"><parameter name=\"path\">relative/path/to/file.ext</parameter><parameter name=\"code\">the complete file content</parameter></invoke>\nOne file per reply, short enough to fit in one reply. The owner reads these files; you cannot run them or read them back, so keep what you must remember in a note.\n";
pub const ROUTINE_MEMORY_INSTRUCTION: &str = "NOTES: every run starts without your earlier thoughts. To remember something for the next runs, save a Markdown note:\n- TOOL: MEMORY own <name> | <one-line text>\n- or, for several lines, reply with ONLY this block: <invoke name=\"memory\"><parameter name=\"scope\">own</parameter><parameter name=\"name\">short-name</parameter><parameter name=\"text\">markdown note</parameter></invoke>\n`own` notes belong to this routine and open every later run; saving an existing name replaces it. Keep a `progress` note: what is done and what the next run should do. `share` instead of `own` shows the note to every agent — never put secrets there.\n";
pub const ROUTINE_BOARD_INSTRUCTION: &str = "BOARD (read-only):\n- TOOL: BOARD_LIST - projects, cards and routines with their ids\n- TOOL: ROUTINE_SHOW <routine id> - one routine's instruction and latest runs\nYou cannot change the board from a routine run.\n";

impl WebOffer {
    pub const fn any(&self) -> bool {
        self.web() || self.mcp || self.files || self.memory || self.board
    }

    /// Add the tools that need no web: files and notes (with a folder) and
    /// board reads (with a store), as far as the tool list and policy offer.
    pub fn with_local(
        mut self,
        has_folder: bool,
        has_store: bool,
        tools: &ToolSet,
        policy: &Permissions,
    ) -> Self {
        let offered = PermissionGate::offered(tools, policy);
        self.files = has_folder && offered.allows(ToolKind::Coding);
        self.memory = has_folder && offered.allows(ToolKind::Memory);
        self.board = has_store && offered.allows(ToolKind::Board);
        self
    }

    /// At least one live-web tool (search or fetch).
    pub const fn web(&self) -> bool {
        self.search || self.fetch
    }

    const fn allows(&self, call: &ToolCall) -> bool {
        match call {
            ToolCall::Search(_) => self.search,
            ToolCall::Fetch(_) => self.fetch,
            ToolCall::Mcp { .. } => self.mcp,
            ToolCall::Coding { .. } => self.files,
            ToolCall::Memory { .. } => self.memory,
            ToolCall::BoardList | ToolCall::RoutineShow { .. } => self.board,
            _ => false,
        }
    }

    /// The tool protocol lines for the prompt; empty when nothing is offered.
    fn instruction(&self, tools: &ToolSet) -> String {
        let web = match self.web() {
            true => TOOL_WEB_INSTRUCTION,
            false => "",
        };
        let mcp = match self.mcp {
            true => Prompt::mcp_offer(tools),
            false => String::new(),
        };
        let pick = |on: bool, text: &'static str| match on {
            true => text,
            false => "",
        };
        let files = pick(self.files, ROUTINE_FILES_INSTRUCTION);
        let memory = pick(self.memory, ROUTINE_MEMORY_INSTRUCTION);
        let board = pick(self.board, ROUTINE_BOARD_INSTRUCTION);
        match self.any() {
            true => format!("{web}{mcp}{board}{files}{memory}{WEB_RULES}"),
            false => String::new(),
        }
    }
}

/// How a routine run calls a tool (the chat rules talk about a live user).
pub const WEB_RULES: &str = "To use a tool, reply with ONLY that one call: a TOOL: line (like: TOOL: SEARCH bitcoin price today), or one of the blocks shown above for the tools that use a block. The system runs it and gives you the result; then call another tool or write the final answer. No other XML or function-call syntax.\n\n";

pub fn offered_web(web: Option<&WebTools>, tools: &ToolSet, policy: &Permissions) -> WebOffer {
    let offered = PermissionGate::offered(tools, policy);
    let has_web = web.is_some();
    WebOffer {
        search: has_web && offered.allows(ToolKind::Search),
        fetch: has_web && offered.allows(ToolKind::Fetch),
        mcp: offered.allows(ToolKind::Mcp) && !Prompt::mcp_offer(tools).is_empty(),
        ..WebOffer::default()
    }
}

/// One model reply and whether it ran into the length limit.
struct Reply {
    text: String,
    cut: bool,
}

/// What the model's reply asks for next.
enum Step {
    Final(Reply),
    Call(ToolCall),
    /// A well-formed call to a tool not offered here.
    Unavailable,
    /// Something that looks like a tool call but does not parse.
    Malformed,
    /// A tool call in a reply cut at the length limit: never run.
    CutCall,
}

/// Tools a reply may call without the `TOOL:` marker ([`bare_call`]).
const BARE_SEARCH: &str = "SEARCH";
const BARE_FETCH: &str = "FETCH";
const URL_SCHEMES: [&str; 2] = ["https://", "http://"];
/// Markdown a model wraps around its last line.
const LINE_MARKUP: [char; 2] = ['`', '*'];

/// Recovery for models that drop the `TOOL:` marker: a reply whose LAST line
/// is `SEARCH <query>` or `FETCH <url>` (upper case, nothing after the URL)
/// waits for that call. Text after such a line makes it part of an answer.
pub fn bare_call(reply: &str) -> Option<ToolCall> {
    if ToolCall::offers(reply) {
        return None;
    }
    let markup = |c: char| c.is_whitespace() || LINE_MARKUP.contains(&c);
    let text = ToolCall::visible(reply).trim_end_matches(markup);
    let line = text.lines().next_back()?.trim_start_matches(markup);
    let (verb, arg) = line.split_once(' ')?;
    let arg = arg.trim();
    match verb {
        BARE_SEARCH if !arg.is_empty() => Some(ToolCall::Search(arg.to_owned())),
        BARE_FETCH if is_url(arg) => Some(ToolCall::Fetch(arg.to_owned())),
        _ => None,
    }
}

fn is_url(arg: &str) -> bool {
    !arg.contains(char::is_whitespace) && URL_SCHEMES.iter().any(|s| arg.starts_with(s))
}

fn next_step(reply: Reply, offer: &WebOffer) -> Step {
    let bare = bare_call(&reply.text);
    if !offer.any() || (bare.is_none() && !ToolCall::offers(&reply.text)) {
        return Step::Final(reply);
    }
    if reply.cut {
        return Step::CutCall;
    }
    match bare.or_else(|| ToolCall::parse(&reply.text)) {
        Some(call) if offer.allows(&call) => Step::Call(call),
        Some(_) => Step::Unavailable,
        None => Step::Malformed,
    }
}

/// The web-and-MCP loop of one run, without a folder or board.
pub async fn run_with_tools(
    engine: &Arc<dyn Inference>,
    web: Option<&WebTools>,
    offer: &WebOffer,
    policy: &Permissions,
    prompt: String,
) -> RoutineRun {
    let tools = RunTools {
        web,
        offer: *offer,
        policy,
        folder: None,
        store: None,
        park: None,
        approved: None,
    };
    run_loop(engine, &tools, prompt).await
}

/// The model loop of one run: submit, run the tool it asks for (through the
/// permission gate, unattended), feed the result back, repeat until it
/// writes a plain answer or the rounds run out. A final answer cut at the
/// length limit is continued; the files really written are listed under it.
pub async fn run_loop(
    engine: &Arc<dyn Inference>,
    tools: &RunTools<'_>,
    prompt: String,
) -> RoutineRun {
    let mut transcript = String::new();
    let mut written: Vec<String> = Vec::new();
    for _ in 0..ROUTINE_TOOL_ROUNDS {
        let base = format!("{prompt}{transcript}");
        let reply = match infer(engine, base.clone()).await {
            Ok(reply) => reply,
            Err(note) => return fail(&note),
        };
        // A tool call cut at the length limit (a long file block) is
        // continued like a long answer before it is judged.
        let reply = if reply.cut && tools.offer.any() && ToolCall::offers(&reply.text) {
            extend(engine, &base, reply).await
        } else {
            reply
        };
        let note = match next_step(reply, &tools.offer) {
            Step::Final(reply) => {
                let text = complete(engine, &format!("{prompt}{transcript}"), reply).await;
                return done(with_files(text, tools.folder, &written));
            }
            Step::Unavailable => NOTE_TOOL_UNAVAILABLE.to_owned(),
            Step::Malformed => NOTE_TOOL_MALFORMED.to_owned(),
            Step::CutCall => NOTE_CALL_CUT.to_owned(),
            Step::Call(call) => {
                // A parked run stores what came before the call, so the next
                // run opens on the transcript the model already saw.
                let before = format!("{prompt}{transcript}");
                transcript.push_str(CALLED_HEAD);
                transcript.push_str(&call_line(&call));
                match run_call(tools, call.clone(), &mut written).await {
                    Outcome::Note(note) => note,
                    Outcome::Ask(verdict) => {
                        return park(tools, &before, &call, &verdict).await;
                    }
                }
            }
        };
        transcript.push_str(TOOL_RESULT_HEADER);
        transcript.push_str(&clip(&note, TOOL_RESULT_MAX));
    }
    // Rounds used up: one last reply that must be the answer.
    let base = format!("{prompt}{transcript}{FINAL_NOW}");
    match infer(engine, base.clone()).await {
        Ok(reply) if !ToolCall::offers(&reply.text) && bare_call(&reply.text).is_none() => {
            let text = complete(engine, &base, reply).await;
            done(with_files(text, tools.folder, &written))
        }
        Ok(_) => fail(NOTE_ROUNDS_OUT),
        Err(note) => fail(&note),
    }
}

/// True when `text` is a complete HTML document (it closes with `</html>`):
/// a page that ends right at the length limit needs no continuation.
pub fn is_whole_page(text: &str) -> bool {
    let end = text.trim_end();
    end.len() >= HTML_END_TAG.len()
        && end.is_char_boundary(end.len() - HTML_END_TAG.len())
        && end[end.len() - HTML_END_TAG.len()..].eq_ignore_ascii_case(HTML_END_TAG)
}

/// A final answer cut at the length limit is asked to continue (up to
/// [`CONTINUE_MAX`] times); one still cut after that says so.
async fn complete(engine: &Arc<dyn Inference>, base: &str, reply: Reply) -> String {
    let Reply { mut text, cut } = extend(engine, base, reply).await;
    if cut && !is_whole_page(&text) {
        text.push_str(NOTE_CUT);
    }
    text
}

/// True when a reply that hit the length limit is still whole: a complete
/// HTML page, or a tool block that closed (`</invoke>`).
fn is_finished(text: &str) -> bool {
    is_whole_page(text) || text.trim_end().ends_with(INVOKE_END_TAG)
}

/// Asks a reply cut at the length limit to go on (up to [`CONTINUE_MAX`]
/// times) and joins the parts; `cut` stays set when it never finished.
async fn extend(engine: &Arc<dyn Inference>, base: &str, reply: Reply) -> Reply {
    let Reply { mut text, mut cut } = reply;
    for _ in 0..CONTINUE_MAX {
        if !cut || is_finished(&text) {
            return Reply { text, cut: false };
        }
        let more = infer(
            engine,
            format!("{base}{CONTINUE_HEAD}{text}{CONTINUE_TAIL}"),
        )
        .await;
        match more {
            Ok(more) => {
                text.push_str(&more.text);
                cut = more.cut;
            }
            Err(_) => break,
        }
    }
    let cut = cut && !is_finished(&text);
    Reply { text, cut }
}

/// The answer plus the files this run really wrote (nothing when none).
fn with_files(mut text: String, folder: Option<&Path>, written: &[String]) -> String {
    let (Some(folder), false) = (folder, written.is_empty()) else {
        return text;
    };
    text.push_str(FILES_WRITTEN_HEAD);
    text.push_str(&format!("`{}`):\n", folder.display()));
    let mut names: Vec<&String> = written.iter().collect();
    names.sort();
    names.dedup();
    for name in names {
        text.push_str(&format!("- {name}\n"));
    }
    text
}

pub(crate) fn call_line(call: &ToolCall) -> String {
    let (tool, subject) = PermissionGate::request(call);
    format!("{} {subject}", tool.as_str())
}

/// How one call ended for the model.
enum Outcome {
    /// The text the model reads back (result, error, or why it was not run).
    Note(String),
    /// The policy asked and a human can be asked: park the run.
    Ask(task_rs::Verdict),
}

/// Park the run on `call`: store the request with the transcript so far, and
/// tell the model-visible transcript how it will continue.
async fn park(
    tools: &RunTools<'_>,
    before: &str,
    call: &ToolCall,
    verdict: &task_rs::Verdict,
) -> RoutineRun {
    let (Some(park), Some(store)) = (tools.park, tools.store) else {
        return fail(&PermissionGate::note(verdict));
    };
    let pending = PermissionGate::pending(call, verdict, Some(park.agent));
    let borrowed = ApprovalCall {
        tool: &pending.tool,
        subject: &pending.subject,
        why: &pending.why,
        reason: &pending.reason,
        suggested_rule: pending.suggested_rule.as_deref(),
    };
    // The resumed run opens on the same transcript plus the allowance.
    let resume = format!(
        "{before}{CALLED_HEAD}{}{TOOL_RESULT_HEADER}{RESUME_NOTE}\n",
        call_line(call)
    );
    let new = ApprovalNew::routine(park.routine_id, Some(park.agent), &borrowed);
    let request_id = match store.add_approval(&new, Some(&resume)).await {
        Ok(id) => id,
        Err(e) => {
            tracing::warn!(
                "routine {}: approval request not stored: {e}",
                park.routine_id
            );
            return fail(&PermissionGate::note(verdict));
        }
    };
    RoutineRun {
        status: RoutineRunStatus::NeedsApproval,
        output: format!("waiting for approval: {} {}", pending.tool, pending.subject),
        parked: Some(Parked {
            request_id,
            call: pending,
        }),
    }
}

/// Run one offered call through the gate; the returned text is what the
/// model reads back (result, tool error, or why it was not run). A file
/// that was written is added to `written`.
async fn run_call(tools: &RunTools<'_>, call: ToolCall, written: &mut Vec<String>) -> Outcome {
    // The one call the owner allowed on a resumed run runs unasked.
    let granted = tools.approved.is_some_and(|a| a.take(&call));
    // Unattended: nobody can answer an "ask", so only an allow runs —
    // unless a park is configured, then the run stops for the owner.
    if !granted {
        let verdict = PermissionGate::check(tools.policy, &call, true);
        if verdict.decision == Decision::Ask && tools.park.is_some() && tools.store.is_some() {
            return Outcome::Ask(verdict);
        }
        if verdict.decision != Decision::Allow {
            return Outcome::Note(PermissionGate::note(&verdict));
        }
    }
    Outcome::Note(run_allowed(tools, call, written).await)
}

/// The call itself, already allowed.
async fn run_allowed(tools: &RunTools<'_>, call: ToolCall, written: &mut Vec<String>) -> String {
    let result = match (call, tools.web) {
        (ToolCall::Mcp { server, tool, args }, _) => {
            super::chat::mcp_call_blocking(server, tool, args).await
        }
        (ToolCall::Search(query), Some(web)) => {
            let searcher = Arc::clone(&web.searcher);
            let asked = query.clone();
            tokio::task::spawn_blocking(move || searcher.search(&query))
                .await
                .map_err(|_| NOTE_TASK_PANIC.to_owned())
                .and_then(|r| r)
                .map(|results| match results.is_empty() {
                    true => NOTE_NO_RESULTS.to_owned(),
                    false => Prompt::format_results(&asked, &results),
                })
        }
        (ToolCall::Fetch(url), Some(web)) => {
            let fetcher = Arc::clone(&web.fetcher);
            tokio::task::spawn_blocking(move || fetcher.fetch(&url))
                .await
                .map_err(|_| NOTE_TASK_PANIC.to_owned())
                .and_then(|r| r)
        }
        (ToolCall::Coding { path, code }, _) => {
            let saved = write_file(tools.folder, &path, &code).await;
            if saved.is_ok() {
                written.push(path);
            }
            saved.map(|()| NOTE_FILE_WRITTEN.to_owned())
        }
        (ToolCall::Memory { scope, name, text }, _) => {
            save_note(tools.folder, scope, name, text).await
        }
        (ToolCall::BoardList, _) => match tools.store {
            Some(store) => super::board::board_summary(store).await,
            None => Err(NOTE_NO_BOARD.to_owned()),
        },
        (ToolCall::RoutineShow { routine_id }, _) => match tools.store {
            Some(store) => super::board::routine_detail(store, routine_id).await,
            None => Err(NOTE_NO_BOARD.to_owned()),
        },
        _ => Err(NOTE_TOOL_UNAVAILABLE.to_owned()),
    };
    result.unwrap_or_else(|e| format!("{NOTE_TOOL_ERROR}{e}"))
}

/// Write one file into the routine folder: relative path only, no
/// symlinks, and at most [`FOLDER_FILES_MAX`] files in all.
async fn write_file(folder: Option<&Path>, rel: &str, code: &str) -> Result<(), String> {
    let folder = folder.ok_or(NOTE_NO_FOLDER)?;
    let target = super::card_run::resolve_in_tree(folder, rel)?;
    let existing = tokio::fs::symlink_metadata(&target).await.ok();
    if existing
        .as_ref()
        .is_some_and(|m| m.file_type().is_symlink())
    {
        return Err(NOTE_SYMLINK.to_owned());
    }
    let root = folder.to_path_buf();
    let count = tokio::task::spawn_blocking(move || folder_files(&root).len())
        .await
        .map_err(|_| NOTE_TASK_PANIC.to_owned())?;
    if existing.is_none() && count >= FOLDER_FILES_MAX {
        return Err(NOTE_FOLDER_FULL.to_owned());
    }
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    tokio::fs::write(&target, code)
        .await
        .map_err(|e| e.to_string())
}

/// Save a memory note: `own` in the routine folder, `share` for everyone.
async fn save_note(
    folder: Option<&Path>,
    scope: MemScope,
    name: MemName,
    text: String,
) -> Result<String, String> {
    let folder = folder.map(Path::to_path_buf);
    tokio::task::spawn_blocking(move || {
        MemNotes::new()
            .save(scope, None, folder.as_deref(), &name, &text)
            .map(|_| format!("saved {} memory note {}", scope.as_str(), name.file_name()))
    })
    .await
    .map_err(|_| NOTE_TASK_PANIC.to_owned())?
}

async fn infer(engine: &Arc<dyn Inference>, prompt: String) -> Result<Reply, String> {
    let limit = engine.reply_limit(INFER_MAX_TOKENS);
    let rx = engine
        .submit(prompt, INFER_MAX_TOKENS, false)
        .map_err(|e| format!("{NOTE_INFER_ERR}{e}"))?;
    match rx.await {
        Ok(Ok(reply)) => Ok(Reply {
            cut: reply.stats.decode_tokens + CUT_MARGIN_TOKENS >= limit,
            text: reply.text,
        }),
        Err(_) | Ok(Err(_)) => Err(NOTE_INFER_DROPPED.to_owned()),
    }
}

/// First `max` chars of `text` (char-safe).
fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn done(output: String) -> RoutineRun {
    RoutineRun {
        status: RoutineRunStatus::Ok,
        output,
        parked: None,
    }
}

fn fail(note: &str) -> RoutineRun {
    RoutineRun {
        status: RoutineRunStatus::Failed,
        output: note.to_owned(),
        parked: None,
    }
}

/// Run output as stored on the run record (capped at `SUMMARY_CHARS`).
pub fn summarize(run: &RoutineRun) -> String {
    task_rs::routine_summary(&run.output)
}
