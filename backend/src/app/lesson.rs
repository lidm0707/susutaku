//! Lessons: after a run an agent failed by itself, one more model turn asks
//! what it should do differently. The answer waits as `proposed`; only a
//! lesson a person accepted opens the agent's later card prompts.

use std::sync::Arc;
use std::time::Duration;

use task_rs::{AgentConfigRow, LESSONS_IN_PROMPT, LESSONS_PENDING_MAX, LessonStatus};

use super::card_run::{prior_context, submit, tail};
use super::events::{EventKind, publish};
use super::task::TaskApp;
use crate::domain::ToolCall;
use crate::port::outbound::{Inference, ModelEngines};
use task_rs::store::CardRow;

pub const LESSON_MAX_TOKENS: usize = 256;
/// The lesson turn is cut here: nothing waits for it but the lesson.
pub const LESSON_TURN_SECS: u64 = 120;
/// How much of the failed run the lesson turn sees (its newest part).
pub const LESSON_CONTEXT_MAX_CHARS: usize = 12_000;
const LESSON_TASK: &str = "task:\n";
const LESSON_EVENTS: &str = "\n\nwhat happened, newest last:\n";

/// The agent's accepted lessons as a prompt block; empty without any.
pub async fn block(app: &TaskApp, agent: &str) -> String {
    let accepted = app
        .store
        .lessons(Some(LessonStatus::Accepted), Some(agent), LESSONS_IN_PROMPT)
        .await
        .unwrap_or_default();
    task_rs::lessons_block(&accepted)
}

/// The prompt of the lesson turn: the task and how the run went.
pub fn lesson_prompt(title: &str, events: &str) -> String {
    let events = tail(events, LESSON_CONTEXT_MAX_CHARS);
    format!(
        "{LESSON_TASK}{title}{LESSON_EVENTS}{events}{}",
        task_rs::LESSON_PROMPT
    )
}

/// Ask the agent for a lesson from the card's failed run and store it as
/// proposed. Best effort: no lesson is no error.
pub async fn propose(
    app: &TaskApp,
    engine: &Arc<dyn Inference>,
    engines: Option<&dyn ModelEngines>,
    cfg: &AgentConfigRow,
    card: &CardRow,
) {
    let waiting = app.store.lessons_waiting(&cfg.name).await;
    if waiting.unwrap_or(LESSONS_PENDING_MAX) >= LESSONS_PENDING_MAX {
        return;
    }
    let Some(events) = prior_context(app, card.id).await else {
        return;
    };
    let turn = submit(
        engine,
        engines,
        cfg,
        lesson_prompt(&card.title, &events),
        LESSON_MAX_TOKENS,
    );
    let Ok(Ok(reply)) = tokio::time::timeout(Duration::from_secs(LESSON_TURN_SECS), turn).await
    else {
        return;
    };
    let Some(text) = task_rs::clean_lesson(ToolCall::visible(&reply.text)) else {
        return;
    };
    match app.store.add_lesson(&cfg.name, Some(card.id), &text).await {
        Ok(Some(_)) => publish(EventKind::Experience),
        Ok(None) => {}
        Err(e) => tracing::warn!(card = card.id, error = %e, "lesson not stored"),
    }
}
