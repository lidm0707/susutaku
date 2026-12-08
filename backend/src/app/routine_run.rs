//! Runs a routine and records a `RoutineRun`. By [`task_rs::RoutineKind`]:
//! `agent` submits its instruction to the model (through the named agent's
//! config when set); `script` runs its script (Rust by default) in a podman sandbox slot
//! (same manager + limits as card runs); `script_agent` runs the script, then
//! hands its output to the agent with the instruction. Routines never touch
//! the task board — recurring automation is a separate entity from tasks.

use std::sync::Arc;

use task_rs::{
    ROUTINE_TRIGGER_MANUAL, ROUTINE_TRIGGER_REPLY, RoutineKind, RoutineRow, RoutineRunRow,
    StoreError,
};

use task_rs::{Decision, Permissions};

use crate::domain::{
    PermissionGate, Prompt, TOOL_RESULT_HEADER, TOOL_WEB_INSTRUCTION, ToolCall, ToolKind, ToolSet,
};
use crate::port::outbound::{Fetcher, Inference, ModelEngines, Searcher};

use super::card_run::{SLOT_KEY_SEP, WorkTree};

use super::task::TaskApp;

/// Reply budget of one routine run; routines write reports, so keep room.
pub const INFER_MAX_TOKENS: usize = 4096;
pub const NOTE_NO_ENGINE: &str = "no inference engine configured";
pub const NOTE_NO_SANDBOX: &str = "no sandbox (work tree manager) available to run the script";

/// Web tool calls one routine run may make before it must answer.
pub const ROUTINE_TOOL_ROUNDS: usize = 8;
/// Cap on one tool result fed back into the prompt (chars).
pub const TOOL_RESULT_MAX: usize = 6000;
pub const NOTE_ROUNDS_OUT: &str =
    "routine ended: out of tool rounds before the agent wrote its answer";
pub const NOTE_INFER_ERR: &str = "inference failed: ";
pub const NOTE_INFER_DROPPED: &str = "inference: engine dropped or rejected the job";
const NOTE_TOOL_ERROR: &str = "tool failed: ";
const NOTE_NO_RESULTS: &str = "no results";
const NOTE_TASK_PANIC: &str = "tool task panicked";
/// Fed back when the model calls anything but the offered web tools.
pub const NOTE_TOOL_UNAVAILABLE: &str = "that tool is not available in a routine run: nothing was run. Only the web tools listed above exist here. Write the final answer, or call an offered tool as `TOOL: SEARCH <query>` / `TOOL: FETCH <url>`.";
const CALLED_HEAD: &str = "\n\nYou called: ";
/// Appended once the tool rounds are used up: one last, tool-free reply.
pub const FINAL_NOW: &str = "\n\nNo more tool calls are allowed. Write the final answer now from what you have — no TOOL line.";

/// Tells the model what a routine run is, so it writes the deliverable
/// instead of answering like a chat ("I cannot send this to your inbox").
pub const CONTEXT_HEAD: &str = "ROUTINE RUN: you are running unattended as the scheduled routine ";
pub const CONTEXT_RULES: &str = "Nobody is chatting with you: do not ask questions, offer options, or suggest the user come back later. Your final reply IS the deliverable — write the content itself, in the language of the instruction.\n";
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
}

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
        "{CONTEXT_HEAD}\"{}\" (trigger: {}; current time: {} UTC).\n{CONTEXT_RULES}{CONTEXT_DELIVERY}{discord}{CONTEXT_DELIVERY_TAIL}{web}\n",
        facts.name, facts.trigger, facts.now
    )
}

/// Execute one routine run and store its record. Owner-driven: the API gate
/// keeps this behind the owner role; the scheduler passes the same path.
pub async fn run_routine(
    app: &TaskApp,
    store: &crate::infra::postgres::Store,
    runners: RoutineRunners<'_>,
    routine: &RoutineRow,
    trigger: &'static str,
    reply: Option<&RoutineReply>,
) -> Result<RoutineRun, StoreError> {
    let outcome = execute(app, runners, routine, trigger, reply).await;
    let ok = outcome.status == RoutineRunStatus::Ok;
    let summary = summarize(&outcome);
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
    Ok(outcome)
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
) -> Result<(RoutineRun, RoutineRunRow), StoreError> {
    let trigger = if reply.is_some() {
        ROUTINE_TRIGGER_REPLY
    } else {
        ROUTINE_TRIGGER_MANUAL
    };
    let run = run_routine(app, store, runners, routine, trigger, reply).await?;
    let row = store
        .latest_routine_run(routine.id)
        .await?
        .ok_or(StoreError::NoSuchRoutine)?;
    Ok((run, row))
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
        },
        Err(e) => fail(&e),
    }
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
    let Some(engine) = runners.engine else {
        return fail(NOTE_NO_ENGINE);
    };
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
    let offered = offered_web(runners.web, &tools, &policy);
    let now = super::card_run::now_iso();
    let mut prompt = routine_context(&RunFacts {
        name: &routine.name,
        trigger,
        now: &now,
        discord: discord_target(routine).is_some(),
        web: offered.any(),
    });
    if let Some(cfg) = &cfg {
        for body in [&cfg.persona, &cfg.prompt, &cfg.output] {
            if !body.is_empty() {
                prompt.push_str(body);
                prompt.push('\n');
            }
        }
    }
    prompt.push_str(&offered.instruction());
    prompt.push_str(&routine.instruction);
    if let Some(s) = script {
        prompt.push_str(match s.status {
            RoutineRunStatus::Ok => SCRIPT_OUTPUT_HEAD,
            RoutineRunStatus::Failed => SCRIPT_FAILED_HEAD,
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
    let model = cfg.as_ref().map(|c| c.model.trim()).unwrap_or("");
    let routed = runners
        .engines
        .and_then(|e| e.engine_for(model))
        .filter(|_| !model.is_empty());
    let target = routed.as_ref().unwrap_or(engine);
    run_with_tools(target, runners.web, &offered, &policy, prompt).await
}

/// The web tools one run may call: the agent's tool list minus what its
/// policy removes outright, and nothing at all without `WebTools`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WebOffer {
    pub search: bool,
    pub fetch: bool,
}

impl WebOffer {
    pub const fn any(&self) -> bool {
        self.search || self.fetch
    }

    const fn allows(&self, call: &ToolCall) -> bool {
        match call {
            ToolCall::Search(_) => self.search,
            ToolCall::Fetch(_) => self.fetch,
            _ => false,
        }
    }

    /// The tool protocol lines for the prompt; empty when nothing is offered.
    fn instruction(&self) -> String {
        if !self.any() {
            return String::new();
        }
        format!("{TOOL_WEB_INSTRUCTION}{WEB_RULES}")
    }
}

/// How a routine run calls a tool (the chat rules talk about a live user).
pub const WEB_RULES: &str = "To use a tool, reply with ONLY one tool line (like: TOOL: SEARCH bitcoin price today). The system runs it and gives you the results; then call another tool or write the final answer. Plain TOOL: lines only — no XML or function-call syntax.\n\n";

pub fn offered_web(web: Option<&WebTools>, tools: &ToolSet, policy: &Permissions) -> WebOffer {
    if web.is_none() {
        return WebOffer::default();
    }
    let offered = PermissionGate::offered(tools, policy);
    WebOffer {
        search: offered.allows(ToolKind::Search),
        fetch: offered.allows(ToolKind::Fetch),
    }
}

/// What the model's reply asks for next.
enum Step {
    Final(String),
    Call(ToolCall),
    /// A tool line that is malformed or not offered here.
    Unavailable,
}

fn next_step(text: String, offer: &WebOffer) -> Step {
    if !offer.any() || !ToolCall::offers(&text) {
        return Step::Final(text);
    }
    match ToolCall::parse(&text) {
        Some(call) if offer.allows(&call) => Step::Call(call),
        _ => Step::Unavailable,
    }
}

/// The model loop of one run: submit, run the web tool it asks for (through
/// the permission gate, unattended), feed the result back, repeat until it
/// writes a plain answer or the rounds run out.
pub async fn run_with_tools(
    engine: &Arc<dyn Inference>,
    web: Option<&WebTools>,
    offer: &WebOffer,
    policy: &Permissions,
    prompt: String,
) -> RoutineRun {
    let mut transcript = String::new();
    for _ in 0..ROUTINE_TOOL_ROUNDS {
        let text = match infer(engine, format!("{prompt}{transcript}")).await {
            Ok(text) => text,
            Err(note) => return fail(&note),
        };
        let note = match next_step(text, offer) {
            Step::Final(text) => return done(text),
            Step::Unavailable => NOTE_TOOL_UNAVAILABLE.to_owned(),
            Step::Call(call) => {
                transcript.push_str(CALLED_HEAD);
                transcript.push_str(&call_line(&call));
                run_call(web, policy, call).await
            }
        };
        transcript.push_str(TOOL_RESULT_HEADER);
        transcript.push_str(&clip(&note, TOOL_RESULT_MAX));
    }
    // Rounds used up: one last reply that must be the answer.
    match infer(engine, format!("{prompt}{transcript}{FINAL_NOW}")).await {
        Ok(text) if !ToolCall::offers(&text) => done(text),
        Ok(_) => fail(NOTE_ROUNDS_OUT),
        Err(note) => fail(&note),
    }
}

fn call_line(call: &ToolCall) -> String {
    let (tool, subject) = PermissionGate::request(call);
    format!("{} {subject}", tool.as_str())
}

/// Run one offered web call through the gate; the returned text is what the
/// model reads back (result, tool error, or why it was not run).
async fn run_call(web: Option<&WebTools>, policy: &Permissions, call: ToolCall) -> String {
    let Some(web) = web else {
        return NOTE_TOOL_UNAVAILABLE.to_owned();
    };
    // Unattended: nobody can answer an "ask", so only an allow runs.
    let verdict = PermissionGate::check(policy, &call, true);
    if verdict.decision != Decision::Allow {
        return PermissionGate::note(&verdict);
    }
    let result = match call {
        ToolCall::Search(query) => {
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
        ToolCall::Fetch(url) => {
            let fetcher = Arc::clone(&web.fetcher);
            tokio::task::spawn_blocking(move || fetcher.fetch(&url))
                .await
                .map_err(|_| NOTE_TASK_PANIC.to_owned())
                .and_then(|r| r)
        }
        _ => Err(NOTE_TOOL_UNAVAILABLE.to_owned()),
    };
    result.unwrap_or_else(|e| format!("{NOTE_TOOL_ERROR}{e}"))
}

async fn infer(engine: &Arc<dyn Inference>, prompt: String) -> Result<String, String> {
    let rx = engine
        .submit(prompt, INFER_MAX_TOKENS, false)
        .map_err(|e| format!("{NOTE_INFER_ERR}{e}"))?;
    match rx.await {
        Ok(Ok(reply)) => Ok(reply.text),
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
    }
}

fn fail(note: &str) -> RoutineRun {
    RoutineRun {
        status: RoutineRunStatus::Failed,
        output: note.to_owned(),
    }
}

/// Run output as stored on the run record (capped at `SUMMARY_CHARS`).
pub fn summarize(run: &RoutineRun) -> String {
    task_rs::routine_summary(&run.output)
}
