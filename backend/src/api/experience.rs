//! `/api/experience/*`, `/api/lessons*`, `/api/tasks/{id}/tape*` and the
//! autopilot setting: what card runs taught, and what follows from it.
//! Any role reads; an editor answers lessons and applies a suggested rule;
//! the owner turns autopilot on.

use std::collections::BTreeMap;
use std::path::Path as FsPath;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use task_rs::{
    EXPERIENCE_DAYS_DEFAULT, EXPERIENCE_DAYS_MAX, LESSON_LIST_DEFAULT, LESSON_LIST_MAX,
    LESSON_MAX_CHARS, LessonRow, LessonStatus, NEXT_LIST_DEFAULT, NEXT_LIST_MAX,
};

use super::{ApiError, AuthUser, TaskStore, record_activity, require_edit, require_owner, store_err};
use crate::app::events::{EventKind, publish};
use crate::app::experience::{self, AgentExperience, NextCard, Suggestions};
use crate::app::run_tape::{Replay, Tape, replay};
use crate::infra::run_tapes;
use crate::infra::settings::autopilot::{self, Autopilot};

const NO_TAPE: &str = "no run of this task was recorded yet";
const ACTIVITY_KIND: &str = "experience";

pub(super) fn routes() -> Router<TaskStore> {
    Router::new()
        .route("/api/experience/agents", get(list_agents))
        .route("/api/experience/next", get(list_next))
        .route("/api/experience/suggestions", get(list_suggestions))
        .route("/api/experience/suggestions/rule", post(apply_rule))
        .route("/api/lessons", get(list_lessons))
        .route("/api/lessons/{id}", post(answer_lesson))
        .route("/api/tasks/{id}/tape", get(get_tape))
        .route("/api/tasks/{id}/tape/replay", post(replay_tape))
        .route("/api/settings/autopilot", get(get_autopilot).put(put_autopilot))
}

type Params = BTreeMap<String, String>;

fn number<T: std::str::FromStr>(params: &Params, key: &str) -> Option<T> {
    params.get(key).and_then(|v| v.parse().ok())
}

fn not_found(msg: &str) -> ApiError {
    ApiError(msg.to_owned(), StatusCode::NOT_FOUND)
}

/// `?days=` (default 30, max 365) and `?project_id=`.
async fn list_agents(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(params): Query<Params>,
) -> Result<Json<Vec<AgentExperience>>, ApiError> {
    let days = number(&params, "days")
        .unwrap_or(EXPERIENCE_DAYS_DEFAULT)
        .clamp(1, EXPERIENCE_DAYS_MAX);
    let rows = experience::agents(&state.app, days, number(&params, "project_id")).await;
    Ok(Json(rows.map_err(store_err)?))
}

/// The waiting cards, best first (`?project_id=`, `?limit=`).
async fn list_next(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(params): Query<Params>,
) -> Result<Json<Vec<NextCard>>, ApiError> {
    let limit = number(&params, "limit")
        .unwrap_or(NEXT_LIST_DEFAULT)
        .clamp(1, NEXT_LIST_MAX);
    let next = experience::next_cards(&state.app, number(&params, "project_id"), limit).await;
    Ok(Json(next.map_err(store_err)?))
}

async fn list_suggestions(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Suggestions>, ApiError> {
    let all = experience::suggestions(&state.app).await;
    Ok(Json(all.map_err(store_err)?))
}

#[derive(Deserialize)]
struct RuleRequest {
    agent: String,
    rule: String,
}

/// Add a suggested rule to the agent's allow rules.
async fn apply_rule(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<RuleRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    experience::apply_rule(&state.app, &req.agent, &req.rule)
        .await
        .map_err(ApiError::bad_request)?;
    let note = format!("allowed {} for agent {} (suggested)", req.rule, req.agent);
    record_activity(&state.store, ACTIVITY_KIND, note).await;
    Ok("ok")
}

/// Newest first; `?status=proposed|accepted|rejected`, `?agent=`, `?limit=`.
async fn list_lessons(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(params): Query<Params>,
) -> Result<Json<Vec<LessonRow>>, ApiError> {
    let status = match params.get("status").filter(|s| !s.is_empty()) {
        Some(s) => Some(
            LessonStatus::parse(s)
                .ok_or_else(|| ApiError::bad_request(format!("unknown status {s}")))?,
        ),
        None => None,
    };
    let limit = number(&params, "limit")
        .unwrap_or(LESSON_LIST_DEFAULT)
        .clamp(1, LESSON_LIST_MAX);
    let agent = params.get("agent").map(String::as_str).filter(|a| !a.is_empty());
    let rows = state.store.lessons(status, agent, limit).await;
    Ok(Json(rows.map_err(store_err)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum LessonDecision {
    Accept,
    Reject,
}

impl LessonDecision {
    const fn status(&self) -> LessonStatus {
        match self {
            Self::Accept => LessonStatus::Accepted,
            Self::Reject => LessonStatus::Rejected,
        }
    }
}

#[derive(Deserialize)]
struct LessonAnswer {
    decision: LessonDecision,
    /// Reword the lesson while answering.
    #[serde(default)]
    text: Option<String>,
}

/// Accept or reject a lesson; an accepted one can be rejected later (and
/// back), which takes it out of the agent's prompts.
async fn answer_lesson(
    State(state): State<TaskStore>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<LessonAnswer>,
) -> Result<Json<LessonRow>, ApiError> {
    require_edit(&user)?;
    let text = req.text.as_deref().map(str::trim);
    if text.is_some_and(|t| t.is_empty() || t.chars().count() > LESSON_MAX_CHARS) {
        return Err(ApiError::bad_request(format!(
            "a lesson is 1 to {LESSON_MAX_CHARS} characters"
        )));
    }
    let status = req.decision.status();
    let found = state.store.answer_lesson(id, status, text).await;
    if !found.map_err(store_err)? {
        return Err(not_found(ApiError::NOT_FOUND_MSG));
    }
    let row = state.store.lesson(id).await.map_err(store_err)?;
    let row = row.ok_or_else(|| not_found(ApiError::NOT_FOUND_MSG))?;
    let note = format!("{} lesson {id} of agent {}", status.as_str(), row.agent);
    record_activity(&state.store, ACTIVITY_KIND, note).await;
    publish(EventKind::Experience);
    Ok(Json(row))
}

/// The tape of the card's newest recorded run.
async fn latest_tape(card_id: i64) -> Result<Tape, ApiError> {
    let read = tokio::task::spawn_blocking(move || {
        run_tapes::latest(FsPath::new(run_tapes::TAPES_ROOT), card_id)
    });
    let json = read
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| not_found(NO_TAPE))?;
    serde_json::from_str(&json).map_err(|e| ApiError::internal(format!("unreadable tape: {e}")))
}

async fn get_tape(_user: AuthUser, Path(id): Path<i64>) -> Result<Json<Tape>, ApiError> {
    Ok(Json(latest_tape(id).await?))
}

/// Drive the work loop again from the card's newest tape, with the code
/// that runs now. Changes nothing: no model, no sandbox, no card event.
async fn replay_tape(_user: AuthUser, Path(id): Path<i64>) -> Result<Json<Replay>, ApiError> {
    let tape = latest_tape(id).await?;
    Ok(Json(replay(&tape).await))
}

/// The setting, and until when autopilot waits after failed runs.
#[derive(Serialize)]
struct AutopilotView {
    #[serde(flatten)]
    setting: Autopilot,
    paused_until: Option<chrono::DateTime<chrono::Utc>>,
}

async fn autopilot_view(state: &TaskStore) -> Json<AutopilotView> {
    Json(AutopilotView {
        setting: autopilot::get(),
        paused_until: experience::autopilot_paused_until(&state.app).await,
    })
}

async fn get_autopilot(State(state): State<TaskStore>, _user: AuthUser) -> Json<AutopilotView> {
    autopilot_view(&state).await
}

/// Owner only. Saving also ends a pause: the failed runs before it are
/// forgiven.
async fn put_autopilot(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(setting): Json<Autopilot>,
) -> Result<Json<AutopilotView>, ApiError> {
    require_owner(&user)?;
    autopilot::save(setting).map_err(ApiError::bad_request)?;
    let note = match setting.enabled {
        true => format!("autopilot on, up to {} runs a day", setting.max_per_day),
        false => "autopilot off".to_owned(),
    };
    record_activity(&state.store, ACTIVITY_KIND, note).await;
    Ok(autopilot_view(&state).await)
}
