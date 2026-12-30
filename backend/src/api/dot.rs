//! `/api/dot` and `/api/settings/dot`: the always-on helper bot. Any role
//! reads it, an editor opens its chat, the owner switches it on.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use task_rs::ChatThreadRow;

use super::{ApiError, AuthUser, TaskStore, record_activity, require_edit, require_owner, store_err};
use crate::app::dot::{self, DotView};
use crate::app::events::{EventKind, publish};
use crate::app::live_turns::LiveTurns;
use crate::infra::settings::dot as setting;

const ACTIVITY_KIND: &str = "dot";
const IS_OFF: &str = "the dot is off (Settings → dot)";
const NO_PROJECT: &str = "pick the project the dot works in";
const NO_AGENT: &str = "pick an agent for the dot, or set a default agent";

pub(super) fn routes() -> Router<TaskStore> {
    Router::new()
        .route("/api/dot", get(get_dot))
        .route("/api/dot/thread", post(open_thread))
        .route("/api/settings/dot", put(put_dot))
}

async fn dot_view(state: &TaskStore, live: &LiveTurns) -> Result<Json<DotView>, ApiError> {
    let runs = state.app.cards.active_runs().await.map_err(store_err)?;
    let running: Vec<i64> = runs.iter().map(|r| r.card.id).collect();
    let view = dot::view(&state.store, live, &running).await;
    Ok(Json(view.map_err(store_err)?))
}

async fn get_dot(
    State(state): State<TaskStore>,
    Extension(live): Extension<Arc<LiveTurns>>,
    _user: AuthUser,
) -> Result<Json<DotView>, ApiError> {
    dot_view(&state, &live).await
}

/// The dot's chat, made again when somebody deleted it.
async fn open_thread(
    State(state): State<TaskStore>,
    user: AuthUser,
) -> Result<Json<ChatThreadRow>, ApiError> {
    require_edit(&user)?;
    if !setting::get().enabled {
        return Err(ApiError(IS_OFF.to_owned(), StatusCode::CONFLICT));
    }
    Ok(Json(dot::ensure_thread(&state.store).await.map_err(store_err)?))
}

#[derive(Deserialize)]
struct DotRequest {
    enabled: bool,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    project_id: Option<i64>,
    max_per_day: u32,
}

async fn put_dot(
    State(state): State<TaskStore>,
    Extension(live): Extension<Arc<LiveTurns>>,
    user: AuthUser,
    Json(req): Json<DotRequest>,
) -> Result<Json<DotView>, ApiError> {
    require_owner(&user)?;
    let next = setting::Dot {
        enabled: req.enabled,
        agent: req.agent.filter(|a| !a.trim().is_empty()),
        project_id: req.project_id,
        max_per_day: req.max_per_day,
        thread_id: setting::get().thread_id,
    };
    next.validate().map_err(ApiError::bad_request)?;
    if next.enabled {
        let agent = next.agent_name().ok_or_else(|| ApiError::bad_request(NO_AGENT))?;
        let agents = state.store.list_agents().await.map_err(store_err)?;
        if !agents.iter().any(|a| a.name == agent) {
            return Err(ApiError::bad_request(NO_AGENT));
        }
        if next.project_id.is_none() {
            return Err(ApiError::bad_request(NO_PROJECT));
        }
    }
    setting::save(&next).map_err(ApiError::bad_request)?;
    if next.enabled {
        dot::ensure_thread(&state.store).await.map_err(store_err)?;
    }
    let note = match next.enabled {
        true => format!("dot on, up to {} card runs a day", next.max_per_day),
        false => "dot off".to_owned(),
    };
    record_activity(&state.store, ACTIVITY_KIND, note).await;
    publish(EventKind::Dot);
    dot_view(&state, &live).await
}
