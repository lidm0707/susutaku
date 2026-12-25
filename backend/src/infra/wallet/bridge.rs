//! File bridge between a sandbox and the wallet: the sandbox has no route to
//! the backend (and often no network), but its workspace (`workspace_in` its
//! work tree) is a host folder mounted at `/workspace`. Every running agent
//! session gets `/workspace/.wallet/`:
//!
//! - `config.json` (written here): agent, addresses per family, RPC URLs.
//! - `req-<id>.json` (written by the sandbox): one [`SignRequest`].
//! - `res-<id>.json` (written here): `{status, request_id, result|error}`,
//!   status `pending` until the owner answers, then `signed` / `denied` /
//!   `error`.
//!
//! The decision per request: a signed earlier answer for the same payload is
//! returned again; an owner approval is signed; a live grant that covers it
//! is signed; anything else waits on the Wallet page.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::Utc;
use core_agent::podman::workspace_in;
use serde_json::{Value, json};
use task_rs::wallet::{
    Family, GrantContext, NewWalletRequest, REQUEST_TEXT_MAX, REQUEST_TTL_HOURS, RequestStatus, Scope,
    SignRequest, WalletRequestRow, decode,
};
use task_rs::{AgentSessionFilter, NotificationNew, SessionStatus, TaskStatus};

use crate::app::events::{EventKind, publish};
use crate::infra::postgres::Store;
use crate::infra::postgres::wallet::NewSignature;

/// Folder inside each workspace.
pub const WALLET_DIR: &str = ".wallet";
const CONFIG_FILE: &str = "config.json";
const REQ_PREFIX: &str = "req-";
const RES_PREFIX: &str = "res-";
const JSON_EXT: &str = ".json";
const TICK: Duration = Duration::from_millis(1000);
/// Ticks between expiry sweeps of old pending requests.
const EXPIRE_EVERY_TICKS: u32 = 60;
/// Largest request file read.
const REQ_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Request files older than this are ignored (a dead page left them).
const REQ_STALE: Duration = Duration::from_secs(REQUEST_TTL_HOURS as u64 * 3600);
/// After a deny, a new ask for the same payload waits this long before it
/// reaches the owner again (no deny-spam loops).
const DENY_COOLDOWN_MINUTES: i64 = 10;
/// Longest a client id (file name part) may be.
const CLIENT_ID_MAX: usize = 64;
const SESSIONS_SCANNED: i64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reply {
    Pending,
    Signed,
    Denied,
    Error,
}

impl Reply {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Signed => "signed",
            Self::Denied => "denied",
            Self::Error => "error",
        }
    }
}

/// One running session the bridge serves.
struct Session {
    kind: String,
    key: String,
    agent: String,
    dir: PathBuf,
}

/// Start the bridge loop.
pub fn spawn(store: Store) {
    tokio::spawn(async move {
        let mut configs: HashMap<PathBuf, String> = HashMap::new();
        let mut tick = tokio::time::interval(TICK);
        let mut n: u32 = 0;
        loop {
            tick.tick().await;
            n = n.wrapping_add(1);
            if n % EXPIRE_EVERY_TICKS == 1 {
                match store.wallet_request_expire(REQUEST_TTL_HOURS).await {
                    Ok(0) => {}
                    Ok(k) => {
                        tracing::info!("wallet: {k} request(s) expired");
                        publish(EventKind::Wallet);
                    }
                    Err(e) => tracing::warn!("wallet: expire failed: {e}"),
                }
            }
            if let Err(e) = scan(&store, &mut configs).await {
                tracing::warn!("wallet bridge: {e}");
            }
        }
    });
}

/// One round over the running sessions. `configs` holds what was written, per
/// wallet folder: a new run of the same card has a new folder.
pub async fn scan(store: &Store, configs: &mut HashMap<PathBuf, String>) -> Result<(), String> {
    let rows = store
        .list_sessions(&AgentSessionFilter { status: Some(SessionStatus::Running), limit: Some(SESSIONS_SCANNED) })
        .await
        .map_err(|e| e.to_string())?;
    let wallets = store.wallet_list().await.map_err(|e| e.to_string())?;
    let rpc = super::rpc::rpc_urls();
    let mut live = Vec::new();
    for r in rows {
        if r.work_tree.is_empty() || r.agent.is_empty() {
            continue;
        }
        let workspace = workspace_in(Path::new(&r.work_tree));
        if !workspace.is_dir() {
            continue;
        }
        let s = Session { kind: r.kind, key: r.key, agent: r.agent, dir: workspace.join(WALLET_DIR) };
        let addresses: serde_json::Map<String, Value> = wallets
            .iter()
            .filter(|w| w.agent == s.agent)
            .map(|w| (w.family.clone(), Value::String(w.address.clone())))
            .collect();
        let config = json!({
            "agent": s.agent,
            "scope": Scope::of_session(&s.kind, &s.key).to_string(),
            "addresses": addresses,
            "rpc": rpc,
        })
        .to_string();
        if configs.get(&s.dir) != Some(&config) && write_config(&s.dir, &config) {
            configs.insert(s.dir.clone(), config);
        }
        live.push(s.dir.clone());
        for (client_id, path) in pending_files(&s.dir) {
            if let Err(e) = handle(store, &s, &client_id, &path).await {
                tracing::warn!("wallet: {} {client_id}: {e}", s.key);
            }
        }
    }
    configs.retain(|k, _| live.contains(k));
    Ok(())
}

/// The `.wallet` folder only if it is a real folder (never a symlink).
fn real_dir(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
}

fn write_config(dir: &Path, config: &str) -> bool {
    if !dir.exists() && std::fs::create_dir(dir).is_err() {
        return false;
    }
    real_dir(dir) && write_file(&dir.join(CONFIG_FILE), config)
}

/// Replace `path` with `body`; an existing symlink is unlinked, never followed.
fn write_file(path: &Path, body: &str) -> bool {
    use std::io::Write;
    if std::fs::symlink_metadata(path).is_ok() && std::fs::remove_file(path).is_err() {
        return false;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(body.as_bytes()))
        .is_ok()
}

fn valid_client_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= CLIENT_ID_MAX && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Request files with no final answer yet.
fn pending_files(dir: &Path) -> Vec<(String, PathBuf)> {
    if !real_dir(dir) {
        return Vec::new();
    }
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let now = SystemTime::now();
    let mut out = Vec::new();
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_prefix(REQ_PREFIX).and_then(|n| n.strip_suffix(JSON_EXT)) else { continue };
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        let fresh = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|age| age < REQ_STALE);
        if !valid_client_id(id) || !meta.is_file() || meta.len() > REQ_MAX_BYTES || !fresh {
            continue;
        }
        let res = dir.join(format!("{RES_PREFIX}{id}{JSON_EXT}"));
        let answered = std::fs::read_to_string(&res)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .is_some_and(|v| v.get("status").and_then(Value::as_str) != Some(Reply::Pending.as_str()));
        if !answered {
            out.push((id.to_owned(), e.path()));
        }
    }
    out
}

fn reply(s: &Session, client_id: &str, status: Reply, request_id: Option<i64>, body: Value) {
    let mut v = json!({"status": status.as_str(), "request_id": request_id});
    if let (Some(o), Value::Object(extra)) = (v.as_object_mut(), body) {
        o.extend(extra);
    }
    let path = s.dir.join(format!("{RES_PREFIX}{client_id}{JSON_EXT}"));
    let fresh = v.to_string();
    // a pending reply is rewritten only when it changes
    if std::fs::read_to_string(&path).ok().as_deref() != Some(fresh.as_str()) {
        write_file(&path, &fresh);
    }
}

fn error(s: &Session, client_id: &str, request_id: Option<i64>, msg: &str) {
    reply(s, client_id, Reply::Error, request_id, json!({"error": msg}));
}

fn clip(s: &str) -> String {
    s.chars().take(REQUEST_TEXT_MAX).collect()
}

async fn handle(store: &Store, s: &Session, client_id: &str, path: &Path) -> Result<(), String> {
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut req: SignRequest = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(e) => {
            error(s, client_id, None, &format!("bad request: {e}"));
            return Ok(());
        }
    };
    req.reason = clip(&req.reason);
    req.origin = clip(&req.origin);
    let decoded = match decode(&req) {
        Ok(d) => d,
        Err(e) => {
            error(s, client_id, None, &format!("cannot read this request: {e}"));
            return Ok(());
        }
    };
    let family = req.chain.family();
    let Some((wallet, sealed)) = store.wallet_key(&s.agent, family.as_str()).await.map_err(|e| e.to_string())? else {
        error(
            s,
            client_id,
            None,
            &format!("agent {} has no {} wallet: ask the owner to add one on the Wallet page", s.agent, family.as_str()),
        );
        return Ok(());
    };
    let scope = Scope::of_session(&s.kind, &s.key);
    let hash = req.payload_hash();
    let latest = store.wallet_request_latest(&s.agent, &scope, &hash).await.map_err(|e| e.to_string())?;
    if let Some(row) = &latest {
        match row.status() {
            Some(RequestStatus::Signed) => {
                let result = row.result.as_deref().and_then(|r| serde_json::from_str(r).ok()).unwrap_or(Value::Null);
                reply(s, client_id, Reply::Signed, Some(row.id), json!({"result": result}));
                return Ok(());
            }
            Some(RequestStatus::Approved) => {
                return sign_and_reply(store, s, client_id, row, &req, family, &wallet.address, &sealed, row.grant_id)
                    .await;
            }
            Some(RequestStatus::Pending) => {
                reply(s, client_id, Reply::Pending, Some(row.id), json!({"summary": row.decoded.summary}));
                return Ok(());
            }
            Some(RequestStatus::Denied) if denied_recently(row) => {
                reply(s, client_id, Reply::Denied, Some(row.id), json!({"error": "the owner denied this request"}));
                return Ok(());
            }
            _ => {}
        }
    }
    // a grant that covers it?
    let chain = req.chain.to_string();
    let grant_id = covering_grant(store, s, &scope, &req, &decoded).await?;
    let new = NewWalletRequest { agent: s.agent.clone(), scope: scope.clone(), req: req.clone(), decoded: decoded.clone() };
    let id = store.wallet_request_insert(&new).await.map_err(|e| e.to_string())?;
    let row = store.wallet_request_get(id).await.map_err(|e| e.to_string())?.ok_or("request vanished")?;
    publish(EventKind::Wallet);
    if let Some(gid) = grant_id {
        store.wallet_grant_use(gid).await.map_err(|e| e.to_string())?;
        return sign_and_reply(store, s, client_id, &row, &req, family, &wallet.address, &sealed, Some(gid)).await;
    }
    tracing::info!("wallet: {} asks to sign on {chain}: {}", s.agent, decoded.summary);
    let note = NotificationNew::wallet_request(scope.card_id(), &s.agent, &decoded.summary);
    if let Err(e) = store.add_notification(&note).await {
        tracing::warn!("wallet: notification failed: {e}");
    }
    publish(EventKind::Notification);
    reply(s, client_id, Reply::Pending, Some(id), json!({"summary": decoded.summary}));
    Ok(())
}

fn denied_recently(row: &WalletRequestRow) -> bool {
    row.decided_at
        .as_deref()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .is_some_and(|t| Utc::now() - t.with_timezone(&Utc) < chrono::Duration::minutes(DENY_COOLDOWN_MINUTES))
}

async fn covering_grant(
    store: &Store,
    s: &Session,
    scope: &Scope,
    req: &SignRequest,
    decoded: &task_rs::wallet::Decoded,
) -> Result<Option<i64>, String> {
    let grants = store.wallet_grants_for(&s.agent, scope, &req.chain.to_string()).await.map_err(|e| e.to_string())?;
    if grants.is_empty() {
        return Ok(None);
    }
    let scope_open = match scope.card_id() {
        Some(id) => store
            .get(id)
            .await
            .map_err(|e| e.to_string())?
            .is_some_and(|c| !TaskStatus::parse(&c.column_id).is_closed()),
        None => true,
    };
    for row in grants {
        let Some(g) = row.to_grant() else { continue };
        let spent_today = store.wallet_grant_spent_today(g.id).await.map_err(|e| e.to_string())?;
        let cx = GrantContext { agent: &s.agent, scope, chain: &req.chain, now: Utc::now(), spent_today, scope_open };
        match g.covers(decoded, &cx) {
            Ok(()) => return Ok(Some(g.id)),
            Err(miss) => tracing::debug!("wallet: grant {} skipped: {miss}", g.id),
        }
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
async fn sign_and_reply(
    store: &Store,
    s: &Session,
    client_id: &str,
    row: &WalletRequestRow,
    req: &SignRequest,
    family: Family,
    address: &str,
    sealed: &[u8],
    grant_id: Option<i64>,
) -> Result<(), String> {
    let req = req.clone();
    let sealed = sealed.to_vec();
    let address = address.to_owned();
    let fam = family.as_str().to_owned();
    let out = tokio::task::spawn_blocking(move || {
        let secret = super::keys::open(&sealed, &fam, &address)?;
        super::sign(&secret, &address, &req)
    })
    .await
    .map_err(|e| e.to_string())?;
    match out {
        Ok(signed) => {
            let result = signed.result.to_string();
            store
                .wallet_request_finish(row.id, RequestStatus::Signed, Some(&result), None, grant_id)
                .await
                .map_err(|e| e.to_string())?;
            store
                .wallet_signature_insert(&NewSignature { request: row, grant_id, tx_ref: signed.tx_ref.as_deref() })
                .await
                .map_err(|e| e.to_string())?;
            tracing::info!("wallet: signed request {} for {}", row.id, s.agent);
            reply(s, client_id, Reply::Signed, Some(row.id), json!({"result": signed.result}));
        }
        Err(e) => {
            store
                .wallet_request_finish(row.id, RequestStatus::Failed, None, Some(&e), grant_id)
                .await
                .map_err(|e| e.to_string())?;
            error(s, client_id, Some(row.id), &e);
        }
    }
    publish(EventKind::Wallet);
    Ok(())
}
