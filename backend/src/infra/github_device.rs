//! GitHub OAuth device flow: connect an agent to its own GitHub account.
//!
//! 1. [`start`] asks GitHub for a device code; the user opens
//!    `verification_uri` and types `user_code` while signed in as the
//!    agent's account.
//! 2. The UI calls [`poll`] every `interval` seconds until GitHub hands out
//!    the token; then [`identity`] reads the account for the git identity.
//!
//! The device code never leaves the backend: the UI only holds a random
//! flow id. Blocking (ureq): callers run it on a blocking thread.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use task_rs::{DEVICE_GRANT_TYPE, DevicePoll, GITHUB_SCOPES, GithubIdentity, SLOW_DOWN_STEP_SECS};

pub const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
pub const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
pub const USER_URL: &str = "https://api.github.com/user";
pub const EMAILS_URL: &str = "https://api.github.com/user/emails";
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// Used when GitHub names no lifetime / interval.
const EXPIRES_DEFAULT_SECS: u64 = 900;
const INTERVAL_DEFAULT_SECS: u64 = 5;
/// Started sign-ins kept at once (oldest dropped first).
pub const PENDING_MAX: usize = 32;
const FLOW_ID_BYTES: usize = 24;
const USER_AGENT: &str = "susutaku";
const ACCEPT_JSON: &str = "application/json";
const ACCEPT_GITHUB: &str = "application/vnd.github+json";

pub const NOTE_UNKNOWN_FLOW: &str =
    "this sign-in was not started here or has expired: press connect again";

/// What the UI shows while the user signs in.
#[derive(Debug, Clone)]
pub struct DeviceStart {
    pub flow_id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

struct Pending {
    agent_id: i64,
    client_id: String,
    device_code: String,
    interval: u64,
    expires: Instant,
}

static PENDING: Mutex<Option<HashMap<String, Pending>>> = Mutex::new(None);

fn with_pending<R>(f: impl FnOnce(&mut HashMap<String, Pending>) -> R) -> R {
    let mut guard = PENDING.lock().unwrap_or_else(|p| p.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    map.retain(|_, p| p.expires > now);
    f(map)
}

#[derive(Deserialize)]
struct DeviceCodeReply {
    #[serde(default)]
    device_code: String,
    #[serde(default)]
    user_code: String,
    #[serde(default)]
    verification_uri: String,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    interval: Option<u64>,
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

#[derive(Deserialize, Default)]
struct TokenReply {
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

#[derive(Deserialize)]
struct UserReply {
    id: u64,
    login: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Deserialize)]
struct EmailReply {
    email: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    verified: bool,
}

/// POST a form to a github.com OAuth endpoint and read its JSON reply.
/// GitHub answers OAuth errors with 200 + `error`, but a 4xx body is read too.
fn post_form<T: for<'de> Deserialize<'de>>(url: &str, form: &[(&str, &str)]) -> Result<T, String> {
    let reply = ureq::post(url)
        .timeout(HTTP_TIMEOUT)
        .set("Accept", ACCEPT_JSON)
        .set("User-Agent", USER_AGENT)
        .send_form(form);
    let body = match reply {
        Ok(resp) => resp.into_string(),
        Err(ureq::Error::Status(_, resp)) => resp.into_string(),
        Err(e) => return Err(format!("github.com: {e}")),
    }
    .map_err(|e| format!("github.com: read reply: {e}"))?;
    serde_json::from_str(&body).map_err(|e| format!("github.com: unexpected reply: {e}"))
}

fn get_api<T: for<'de> Deserialize<'de>>(url: &str, token: &str) -> Result<T, String> {
    let resp = ureq::get(url)
        .timeout(HTTP_TIMEOUT)
        .set("Accept", ACCEPT_GITHUB)
        .set("User-Agent", USER_AGENT)
        .set("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| format!("api.github.com: {e}"))?;
    resp.into_json()
        .map_err(|e| format!("api.github.com: unexpected reply: {e}"))
}

fn new_flow_id() -> String {
    let mut bytes = [0u8; FLOW_ID_BYTES];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Ask GitHub for a device code for `agent_id`.
pub fn start(client_id: &str, agent_id: i64) -> Result<DeviceStart, String> {
    let reply: DeviceCodeReply = post_form(
        DEVICE_CODE_URL,
        &[("client_id", client_id), ("scope", GITHUB_SCOPES)],
    )?;
    if reply.device_code.is_empty() {
        let why = format!("{} {}", reply.error, reply.error_description);
        return Err(format!("GitHub refused the sign-in: {}", why.trim()));
    }
    let interval = reply.interval.unwrap_or(INTERVAL_DEFAULT_SECS);
    let expires_in = reply.expires_in.unwrap_or(EXPIRES_DEFAULT_SECS);
    let flow_id = new_flow_id();
    with_pending(|map| {
        if map.len() >= PENDING_MAX
            && let Some(oldest) = map
                .iter()
                .min_by_key(|(_, p)| p.expires)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
        map.insert(
            flow_id.clone(),
            Pending {
                agent_id,
                client_id: client_id.to_owned(),
                device_code: reply.device_code,
                interval,
                expires: Instant::now() + Duration::from_secs(expires_in),
            },
        );
    });
    Ok(DeviceStart {
        flow_id,
        user_code: reply.user_code,
        verification_uri: reply.verification_uri,
        interval,
        expires_in,
    })
}

/// One poll of a started flow. The flow is dropped once the result is
/// final; `slow_down` raises its interval. Returns the outcome and the
/// interval to wait before the next poll.
pub fn poll(flow_id: &str, agent_id: i64) -> Result<(DevicePoll, u64), String> {
    let (client_id, device_code) = with_pending(|map| {
        map.get(flow_id)
            .filter(|p| p.agent_id == agent_id)
            .map(|p| (p.client_id.clone(), p.device_code.clone()))
    })
    .ok_or_else(|| NOTE_UNKNOWN_FLOW.to_owned())?;
    let reply: TokenReply = post_form(
        TOKEN_URL,
        &[
            ("client_id", &client_id),
            ("device_code", &device_code),
            ("grant_type", DEVICE_GRANT_TYPE),
        ],
    )?;
    let outcome = DevicePoll::from_reply(&reply.access_token, &reply.error, &reply.error_description);
    let interval = with_pending(|map| {
        if outcome.is_final() {
            map.remove(flow_id).map(|p| p.interval)
        } else {
            map.get_mut(flow_id).map(|p| {
                if outcome == DevicePoll::SlowDown {
                    p.interval += SLOW_DOWN_STEP_SECS;
                }
                p.interval
            })
        }
    })
    .unwrap_or(INTERVAL_DEFAULT_SECS);
    Ok((outcome, interval))
}

/// The account behind `token`, with its primary verified email when the
/// token may read it (otherwise git uses the noreply address).
pub fn identity(token: &str) -> Result<GithubIdentity, String> {
    let user: UserReply = get_api(USER_URL, token)?;
    let email = user.email.filter(|e| !e.is_empty()).or_else(|| {
        get_api::<Vec<EmailReply>>(EMAILS_URL, token)
            .ok()?
            .into_iter()
            .find(|e| e.primary && e.verified)
            .map(|e| e.email)
    });
    Ok(GithubIdentity {
        id: user.id,
        login: user.login,
        name: user.name.unwrap_or_default(),
        email: email.unwrap_or_default(),
    })
}
