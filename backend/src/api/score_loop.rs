//! `/api/loop-types*` and `/api/tasks/{id}/loop`: kinds of scored tasks, and
//! which kind a task is. Any role reads; an editor changes them.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use task_rs::{
    CardLoop, LOOP_SCORES_SHOWN, LoopScoreRow, LoopType, LoopTypeDraft, StoreError, clean_refs,
};

use super::{ApiError, AuthUser, TaskStore, record_activity, require_edit, store_err};
use crate::app::events::{EventKind, publish};

const ACTIVITY_KIND: &str = "loop";

pub(super) fn routes() -> Router<TaskStore> {
    Router::new()
        .route("/api/loop-types", get(list_types).post(create_type))
        .route("/api/loop-types/{id}", put(update_type).delete(delete_type))
        .route("/api/tasks/{id}/loop", get(get_loop).put(put_loop))
}

fn not_found() -> ApiError {
    ApiError(ApiError::NOT_FOUND_MSG.to_owned(), StatusCode::NOT_FOUND)
}

async fn list_types(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Vec<LoopType>>, ApiError> {
    Ok(Json(state.store.loop_types().await.map_err(store_err)?))
}

/// The draft with its limits checked and a judge that exists.
async fn checked(state: &TaskStore, draft: LoopTypeDraft) -> Result<LoopTypeDraft, ApiError> {
    let draft = draft.checked().map_err(ApiError::bad_request)?;
    if let Some(judge) = &draft.judge {
        let found = state.app.agents.by_name(judge).await.map_err(store_err)?;
        if found.is_none() {
            return Err(ApiError::bad_request(format!("there is no agent {judge}")));
        }
    }
    Ok(draft)
}

async fn create_type(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(draft): Json<LoopTypeDraft>,
) -> Result<Json<i64>, ApiError> {
    require_edit(&user)?;
    let draft = checked(&state, draft).await?;
    let id = state.store.add_loop_type(&draft).await.map_err(store_err)?;
    let note = format!("added loop type {}", draft.name);
    record_activity(&state.store, ACTIVITY_KIND, note).await;
    Ok(Json(id))
}

async fn update_type(
    State(state): State<TaskStore>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(draft): Json<LoopTypeDraft>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    let draft = checked(&state, draft).await?;
    let found = state.store.update_loop_type(id, &draft).await;
    if !found.map_err(store_err)? {
        return Err(not_found());
    }
    let note = format!("changed loop type {}", draft.name);
    record_activity(&state.store, ACTIVITY_KIND, note).await;
    Ok("ok")
}

async fn delete_type(
    State(state): State<TaskStore>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    if !state.store.delete_loop_type(id).await.map_err(store_err)? {
        return Err(not_found());
    }
    record_activity(&state.store, ACTIVITY_KIND, format!("deleted loop type {id}")).await;
    Ok("ok")
}

#[derive(Serialize)]
struct LoopView {
    setting: Option<CardLoop>,
    /// Newest first, those of earlier attempts included.
    scores: Vec<LoopScoreRow>,
}

async fn view(state: &TaskStore, card_id: i64) -> Result<Json<LoopView>, ApiError> {
    let setting = state.store.card_loop(card_id).await.map_err(store_err)?;
    let scores = state.store.loop_scores(card_id, LOOP_SCORES_SHOWN).await;
    Ok(Json(LoopView {
        setting,
        scores: scores.map_err(store_err)?,
    }))
}

async fn get_loop(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<LoopView>, ApiError> {
    view(&state, id).await
}

#[derive(Deserialize)]
struct LoopRequest {
    /// `null` takes the task out of its loop.
    type_id: Option<i64>,
    #[serde(default)]
    refs: Vec<String>,
}

/// Starts the task's rounds over. A run that is live keeps the setting it
/// started with.
async fn put_loop(
    State(state): State<TaskStore>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<LoopRequest>,
) -> Result<Json<LoopView>, ApiError> {
    require_edit(&user)?;
    let refs = clean_refs(req.refs).map_err(ApiError::bad_request)?;
    let card = state.app.cards.get(id).await.map_err(store_err)?;
    card.ok_or(StoreError::NoSuchCard).map_err(store_err)?;
    let saved = match req.type_id {
        Some(type_id) => {
            let types = state.store.loop_types().await.map_err(store_err)?;
            if !types.iter().any(|t| t.id == type_id) {
                return Err(ApiError::bad_request(format!("no loop type {type_id}")));
            }
            state.store.set_card_loop(id, type_id, &refs).await
        }
        None => state.store.clear_card_loop(id).await,
    };
    saved.map_err(store_err)?;
    publish(EventKind::Card);
    view(&state, id).await
}
