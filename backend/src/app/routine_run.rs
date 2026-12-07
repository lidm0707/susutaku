//! Runs a routine and records a `RoutineRun`. By [`task_rs::RoutineKind`]:
//! `agent` submits its instruction to the model (through the named agent's
//! config when set); `script` runs its script (Rust by default) in a podman sandbox slot
//! (same manager + limits as card runs); `script_agent` runs the script, then
//! hands its output to the agent with the instruction. Routines never touch
//! the task board — recurring automation is a separate entity from tasks.

use std::sync::Arc;

use task_rs::{
    ROUTINE_TRIGGER_MANUAL, ROUTINE_TRIGGER_REPLY, RoutineKind, RoutineRow, RoutineRunRow, StoreError,
};

use crate::port::outbound::{Inference, ModelEngines};

use super::card_run::{SLOT_KEY_SEP, WorkTree};

use super::task::TaskApp;

/// Reply budget of one routine run; routines write reports, so keep room.
pub const INFER_MAX_TOKENS: usize = 4096;
pub const NOTE_NO_ENGINE: &str = "no inference engine configured";
pub const NOTE_NO_SANDBOX: &str = "no sandbox (work tree manager) available to run the script";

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

/// What a routine run can use: the shared model engine, the provider
/// registry (an agent's `provider:model`), and the sandbox manager for
/// script kinds. Any of them may be missing (tests, misconfigured hosts).
#[derive(Clone, Copy, Default)]
pub struct RoutineRunners<'a> {
    pub engine: Option<&'a Arc<dyn Inference>>,
    pub engines: Option<&'a dyn ModelEngines>,
    pub wt: Option<&'a WorkTree>,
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
    let outcome = execute(app, runners, routine, reply).await;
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

/// Fire-and-forget Discord post when the routine opts in and a webhook is set.
fn discord_alert(routine: &RoutineRow, ok: bool, trigger: &str, output: &str) {
    if !routine.discord_notify {
        return;
    }
    let Some(url) = crate::infra::alerts::read_webhook() else {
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
    let trigger = if reply.is_some() { ROUTINE_TRIGGER_REPLY } else { ROUTINE_TRIGGER_MANUAL };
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
    reply: Option<&RoutineReply>,
) -> RoutineRun {
    match routine.kind {
        RoutineKind::Agent => ask_agent(app, runners, routine, reply, None).await,
        RoutineKind::Script => run_script(runners.wt, routine).await,
        RoutineKind::ScriptAgent => {
            let script = run_script(runners.wt, routine).await;
            let mut run = ask_agent(app, runners, routine, reply, Some(&script)).await;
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

/// Ask the agent: its persona + the instruction (+ the script's output for
/// `script_agent`, + a page reply) through its model.
async fn ask_agent(
    app: &TaskApp,
    runners: RoutineRunners<'_>,
    routine: &RoutineRow,
    reply: Option<&RoutineReply>,
    script: Option<&RoutineRun>,
) -> RoutineRun {
    let Some(engine) = runners.engine else {
        return fail(NOTE_NO_ENGINE);
    };
    // A named agent contributes its persona/prompt/output-format; the
    // routine's instruction is the task text. The agent's configured model
    // routes through `engines` first (cloud models), else the shared engine.
    // No agent on the routine → the saved default agent, if any.
    let cfg = match crate::infra::settings::default_agent::or_default(Some(&routine.agent)) {
        None => None,
        Some(name) => app.agents.by_name(&name).await.ok().flatten(),
    };
    let mut prompt = String::new();
    if let Some(cfg) = &cfg {
        for body in [&cfg.persona, &cfg.prompt, &cfg.output] {
            if !body.is_empty() {
                prompt.push_str(body);
                prompt.push('\n');
            }
        }
    }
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
    let rx = match target.submit(prompt, INFER_MAX_TOKENS, false) {
        Ok(rx) => rx,
        Err(e) => return fail(&format!("inference failed: {e}")),
    };
    match rx.await {
        Ok(Ok(reply)) => RoutineRun {
            status: RoutineRunStatus::Ok,
            output: reply.text,
        },
        Err(_) | Ok(Err(_)) => fail("inference: engine dropped or rejected the job"),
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
