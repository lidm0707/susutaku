//! `/api/wallet/*`: the Wallet page. Any role reads; the owner answers
//! requests, gives and revokes grants, and manages wallets and RPC URLs.
//! Signing itself happens in `infra::wallet::bridge` once a request is
//! approved — this module only records the owner's decisions.

use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use task_rs::wallet::{
    Chain, Family, GrantLimits, RequestStatus, Scope, WALLET_LIST_DEFAULT, WALLET_LIST_MAX, WalletGrantRow,
    WalletRequestRow, WalletRow, WalletSignatureRow,
};

use task_rs::TaskStatus;

use super::{ApiError, AuthUser, TaskStore, require_owner, store_err};
use crate::app::events::{EventKind, publish};

pub(super) fn routes() -> Router<TaskStore> {
    Router::new()
        .route("/api/wallet/requests", get(list_requests))
        .route("/api/wallet/requests/{id}", get(get_request).post(answer_request))
        .route("/api/wallet/grants", get(list_grants))
        .route("/api/wallet/grants/{id}", delete(revoke_grant))
        .route("/api/wallet/signatures", get(list_signatures))
        .route("/api/wallet/wallets", get(list_wallets).post(create_wallet))
        .route("/api/wallet/wallets/{id}", delete(delete_wallet))
        .route("/api/wallet/wallets/{id}/balance", get(wallet_balance))
        .route("/api/wallet/rpc", get(get_rpc).put(put_rpc))
}

fn page(params: &BTreeMap<String, String>) -> i64 {
    params
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(WALLET_LIST_DEFAULT)
        .clamp(1, WALLET_LIST_MAX)
}

async fn list_requests(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(params): Query<BTreeMap<String, String>>,
) -> Result<Json<Vec<WithTask<WalletRequestRow>>>, ApiError> {
    let status = match params.get("status").map(String::as_str).filter(|s| !s.is_empty()) {
        Some(s) => Some(RequestStatus::parse(s).ok_or_else(|| ApiError::bad_request(format!("unknown status {s}")))?),
        None => None,
    };
    let rows = state.store.wallet_request_list(status, page(&params)).await.map_err(store_err)?;
    let done = closed_tasks(&state, rows.iter().map(|r| r.card_id)).await?;
    Ok(Json(rows.into_iter().map(|row| WithTask::new(row.card_id, &done, row)).collect()))
}

/// A row plus whether its task is finished: an `until_done` grant of a
/// finished task covers nothing any more, and offering one is pointless.
#[derive(Serialize)]
struct WithTask<T> {
    #[serde(flatten)]
    row: T,
    task_done: bool,
}

impl<T> WithTask<T> {
    fn new(card_id: Option<i64>, done: &[i64], row: T) -> Self {
        Self { task_done: card_id.is_some_and(|id| done.contains(&id)), row }
    }
}

/// Which of these tasks are closed (done or failed). A deleted task counts
/// as closed: nothing runs for it any more.
async fn closed_tasks(state: &TaskStore, ids: impl Iterator<Item = Option<i64>>) -> Result<Vec<i64>, ApiError> {
    let mut ids: Vec<i64> = ids.flatten().collect();
    ids.sort_unstable();
    ids.dedup();
    let mut closed = Vec::new();
    for id in ids {
        let open = state
            .store
            .get(id)
            .await
            .map_err(store_err)?
            .is_some_and(|c| !TaskStatus::parse(&c.column_id).is_closed());
        if !open {
            closed.push(id);
        }
    }
    Ok(closed)
}

async fn get_request(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<WithTask<WalletRequestRow>>, ApiError> {
    let row = state
        .store
        .wallet_request_get(id)
        .await
        .map_err(store_err)?
        .ok_or_else(|| ApiError::not_found("no such wallet request"))?;
    let done = closed_tasks(&state, std::iter::once(row.card_id)).await?;
    Ok(Json(WithTask::new(row.card_id, &done, row)))
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Decision {
    ApproveOnce,
    Deny,
    /// Approve and keep approving this task's requests within `grant`.
    Grant,
}

/// Grant form: a duration in hours and/or "until the task is done", plus caps.
#[derive(Debug, Deserialize, Default)]
struct GrantForm {
    hours: Option<i64>,
    #[serde(default)]
    until_done: bool,
    max_signs: Option<u32>,
    #[serde(default, with = "task_rs::wallet::opt_u128_str")]
    max_native_per_tx: Option<u128>,
    #[serde(default, with = "task_rs::wallet::opt_u128_str")]
    max_native_per_day: Option<u128>,
    #[serde(default)]
    allowed_targets: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Answer {
    decision: Decision,
    #[serde(default)]
    grant: Option<GrantForm>,
}

#[derive(Serialize)]
struct AnswerView {
    request: WalletRequestRow,
    grant_id: Option<i64>,
}

async fn answer_request(
    State(state): State<TaskStore>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(a): Json<Answer>,
) -> Result<Json<AnswerView>, ApiError> {
    require_owner(&user)?;
    let store = &state.store;
    let req = store.wallet_request_get(id).await.map_err(store_err)?.ok_or_else(|| ApiError::not_found("no such wallet request"))?;
    if req.status() != Some(RequestStatus::Pending) {
        return Err(ApiError::bad_request(format!("request {id} is {} already", req.status)));
    }
    let by = user.0.username.clone();
    let mut grant_id = None;
    let status = match a.decision {
        Decision::Deny => RequestStatus::Denied,
        Decision::ApproveOnce => RequestStatus::Approved,
        Decision::Grant => {
            if req.decoded.risky.is_some() {
                return Err(ApiError::bad_request(
                    "this request is always asked (it is risky): approve it once instead",
                ));
            }
            let scope = Scope::parse(&req.scope).ok_or_else(|| ApiError::internal("bad stored scope"))?;
            let form = a.grant.unwrap_or_default();
            let now = Utc::now();
            let limits = GrantLimits {
                expires_at: form.hours.map(|h| now + Duration::hours(h)),
                until_done: form.until_done,
                max_signs: form.max_signs,
                max_native_per_tx: form.max_native_per_tx,
                max_native_per_day: form.max_native_per_day,
                allowed_targets: form.allowed_targets.into_iter().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect(),
            };
            limits.validate(&scope, now).map_err(ApiError::bad_request)?;
            if limits.until_done
                && limits.expires_at.is_none()
                && !closed_tasks(&state, std::iter::once(req.card_id)).await?.is_empty()
            {
                return Err(ApiError::bad_request(
                    "the task is finished already: an \"until done\" grant would cover nothing — pick hours, or approve once",
                ));
            }
            let gid = store
                .wallet_grant_insert(&req.agent, &scope, &req.chain, &limits, Some(id), &by)
                .await
                .map_err(store_err)?;
            store.wallet_grant_use(gid).await.map_err(store_err)?;
            grant_id = Some(gid);
            RequestStatus::Approved
        }
    };
    if !store.wallet_request_decide(id, status, &by, grant_id).await.map_err(store_err)? {
        if let Some(gid) = grant_id {
            store.wallet_grant_revoke(gid).await.map_err(store_err)?;
        }
        return Err(ApiError::bad_request(format!("request {id} was answered meanwhile")));
    }
    tracing::info!("wallet: request {id} {} by {by}", status.as_str());
    publish(EventKind::Wallet);
    if status == RequestStatus::Approved && req.card_id.is_some() {
        resume_in_background(state.clone(), id);
    }
    let request = store.wallet_request_get(id).await.map_err(store_err)?.ok_or_else(|| ApiError::not_found("gone"))?;
    Ok(Json(AnswerView { request, grant_id }))
}

/// The card goes on by itself; the owner's click does not wait for its run.
fn resume_in_background(state: TaskStore, request_id: i64) {
    tokio::spawn(async move {
        let resumed = crate::app::wallet_resume::resume_card(
            state.app.store.clone(),
            state.engine.clone(),
            state.engines.clone(),
            state.wt.clone(),
            request_id,
        )
        .await;
        if let Err(e) = resumed {
            tracing::warn!(error = %e, request = request_id, "run after a wallet approval failed");
        }
    });
}

async fn list_grants(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(params): Query<BTreeMap<String, String>>,
) -> Result<Json<Vec<WithTask<WalletGrantRow>>>, ApiError> {
    let rows = state.store.wallet_grant_list(page(&params)).await.map_err(store_err)?;
    let done = closed_tasks(&state, rows.iter().map(|g| g.card_id)).await?;
    Ok(Json(rows.into_iter().map(|row| WithTask::new(row.card_id, &done, row)).collect()))
}

async fn revoke_grant(
    State(state): State<TaskStore>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_owner(&user)?;
    let revoked = state.store.wallet_grant_revoke(id).await.map_err(store_err)?;
    if revoked {
        tracing::info!("wallet: grant {id} revoked by {}", user.0.username);
        publish(EventKind::Wallet);
    }
    Ok(Json(serde_json::json!({"revoked": revoked})))
}

async fn list_signatures(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(params): Query<BTreeMap<String, String>>,
) -> Result<Json<Vec<WalletSignatureRow>>, ApiError> {
    let card = params.get("card_id").and_then(|v| v.parse::<i64>().ok());
    Ok(Json(state.store.wallet_signature_list(card, page(&params)).await.map_err(store_err)?))
}

async fn list_wallets(State(state): State<TaskStore>, _user: AuthUser) -> Result<Json<Vec<WalletRow>>, ApiError> {
    Ok(Json(state.store.wallet_list().await.map_err(store_err)?))
}

#[derive(Debug, Deserialize)]
struct NewWallet {
    agent: String,
    family: String,
    /// Secret to import (Solana base58 / byte array, EVM hex). Blank =
    /// generate. Never stored in clear, never returned.
    #[serde(default)]
    import: Option<String>,
}

async fn create_wallet(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(n): Json<NewWallet>,
) -> Result<Json<WalletRow>, ApiError> {
    require_owner(&user)?;
    let agent = n.agent.trim().to_owned();
    if agent.is_empty() {
        return Err(ApiError::bad_request("pick an agent"));
    }
    let family = Family::parse(&n.family).ok_or_else(|| ApiError::bad_request("family must be solana or evm"))?;
    let import = n.import;
    let (sealed, address) = tokio::task::spawn_blocking(move || {
        let (secret, address) = crate::infra::wallet::make_secret(family, import.as_deref())?;
        let sealed = crate::infra::wallet::keys::seal(&secret, family.as_str(), &address)?;
        Ok::<_, String>((sealed, address))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
    .map_err(ApiError::bad_request)?;
    let id = state
        .store
        .wallet_insert(&agent, family.as_str(), &address, &sealed)
        .await
        .map_err(store_err)?
        .ok_or_else(|| ApiError::bad_request(format!("{agent} already has a {} wallet", family.as_str())))?;
    tracing::info!("wallet: {} wallet {address} for {agent} by {}", family.as_str(), user.0.username);
    publish(EventKind::Wallet);
    state.store.wallet_get(id).await.map_err(store_err)?.map(Json).ok_or_else(|| ApiError::internal("wallet vanished"))
}

async fn delete_wallet(
    State(state): State<TaskStore>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_owner(&user)?;
    let deleted = state.store.wallet_delete(id).await.map_err(store_err)?;
    if deleted {
        tracing::warn!("wallet: wallet {id} deleted by {}", user.0.username);
        publish(EventKind::Wallet);
    }
    Ok(Json(serde_json::json!({"deleted": deleted})))
}

#[derive(Serialize)]
struct BalanceView {
    chain: String,
    /// Lamports / wei, as a string.
    balance: String,
    unit: &'static str,
    decimals: u32,
}

async fn wallet_balance(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Path(id): Path<i64>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Result<Json<BalanceView>, ApiError> {
    let w = state.store.wallet_get(id).await.map_err(store_err)?.ok_or_else(|| ApiError::not_found("no such wallet"))?;
    let chain = params
        .get("chain")
        .and_then(|c| Chain::parse(c))
        .ok_or_else(|| ApiError::bad_request("chain=solana:<cluster> or evm:<id>"))?;
    if chain.family().as_str() != w.family {
        return Err(ApiError::bad_request(format!("{chain} is not a {} chain", w.family)));
    }
    let (unit, decimals) = chain.native_unit();
    let c = chain.clone();
    let bal = tokio::task::spawn_blocking(move || crate::infra::wallet::rpc::balance(&c, &w.address))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(BalanceView { chain: chain.to_string(), balance: bal.to_string(), unit, decimals }))
}

async fn get_rpc(_user: AuthUser) -> Json<BTreeMap<String, String>> {
    Json(crate::infra::wallet::rpc::rpc_urls())
}

async fn put_rpc(
    user: AuthUser,
    Json(urls): Json<BTreeMap<String, String>>,
) -> Result<Json<BTreeMap<String, String>>, ApiError> {
    require_owner(&user)?;
    crate::infra::wallet::rpc::save_rpc_urls(&urls).map(Json).map_err(ApiError::bad_request)
}
