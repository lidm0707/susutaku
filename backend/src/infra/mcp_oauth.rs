//! OAuth 2.0 sign-in for HTTP MCP servers: authorization code + PKCE.
//!
//! The provider never calls the backend — it redirects the owner's browser
//! to the registered redirect URI. So a private server without a domain
//! works: register a loopback redirect (`http://localhost:…`), and when the
//! browser cannot reach it, the owner pastes the redirected URL back.
//!
//! Blocking (ureq): callers run it on a blocking thread.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::infra::settings::mcp::McpOAuth;

/// A started sign-in must finish within this long.
pub const PENDING_TTL: Duration = Duration::from_secs(600);
/// Started sign-ins kept at once (oldest dropped first).
pub const PENDING_MAX: usize = 16;
/// An access token is replaced this long before it expires.
pub const EXPIRY_MARGIN: Duration = Duration::from_secs(60);
/// Lifetime assumed when the provider names none.
pub const EXPIRES_DEFAULT_SECS: u64 = 3600;
pub const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
/// Random bytes behind `state` and the PKCE verifier.
const RANDOM_BYTES: usize = 32;
const CHALLENGE_METHOD: &str = "S256";
const SCOPE_SEP: &str = " ";

pub const NOTE_NO_REFRESH_TOKEN: &str = "the provider returned no refresh token: remove this app's access in your account's third-party access page, then connect again";
pub const NOTE_UNKNOWN_STATE: &str =
    "this sign-in was not started here or has expired: press connect again";
pub const NOTE_NO_CODE: &str = "that URL has no authorization code";

/// Query parameters of the two requests.
#[derive(Debug, Clone, Copy)]
enum Param {
    ClientId,
    ClientSecret,
    RedirectUri,
    ResponseType,
    Scope,
    State,
    CodeChallenge,
    CodeChallengeMethod,
    AccessType,
    Prompt,
    GrantType,
    Code,
    CodeVerifier,
    RefreshToken,
    Error,
    ErrorDescription,
}

impl Param {
    const fn key(self) -> &'static str {
        match self {
            Self::ClientId => "client_id",
            Self::ClientSecret => "client_secret",
            Self::RedirectUri => "redirect_uri",
            Self::ResponseType => "response_type",
            Self::Scope => "scope",
            Self::State => "state",
            Self::CodeChallenge => "code_challenge",
            Self::CodeChallengeMethod => "code_challenge_method",
            Self::AccessType => "access_type",
            Self::Prompt => "prompt",
            Self::GrantType => "grant_type",
            Self::Code => "code",
            Self::CodeVerifier => "code_verifier",
            Self::RefreshToken => "refresh_token",
            Self::Error => "error",
            Self::ErrorDescription => "error_description",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Grant {
    AuthorizationCode,
    RefreshToken,
}

impl Grant {
    const fn as_str(self) -> &'static str {
        match self {
            Self::AuthorizationCode => "authorization_code",
            Self::RefreshToken => "refresh_token",
        }
    }
}

const RESPONSE_TYPE_CODE: &str = "code";
/// Asks for a refresh token (Google's spelling; others ignore it).
const ACCESS_TYPE_OFFLINE: &str = "offline";
/// Always show consent, so a repeat sign-in still returns a refresh token.
const PROMPT_CONSENT: &str = "consent";

/// One started sign-in, waiting for the browser to come back.
#[derive(Debug, Clone)]
pub struct Pending {
    pub server: String,
    pub verifier: String,
    at: Instant,
}

static PENDING: Mutex<Option<HashMap<String, Pending>>> = Mutex::new(None);

fn random_token() -> String {
    let mut bytes = [0u8; RANDOM_BYTES];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// PKCE `S256` challenge of a verifier.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The consent page URL for one sign-in.
pub fn authorize_url(oauth: &McpOAuth, state: &str, verifier: &str) -> Result<String, String> {
    let scope = oauth.scopes.join(SCOPE_SEP);
    let code_challenge = challenge(verifier);
    let params = [
        (Param::ClientId, oauth.client_id.as_str()),
        (Param::RedirectUri, oauth.redirect_uri.as_str()),
        (Param::ResponseType, RESPONSE_TYPE_CODE),
        (Param::Scope, scope.as_str()),
        (Param::State, state),
        (Param::CodeChallenge, code_challenge.as_str()),
        (Param::CodeChallengeMethod, CHALLENGE_METHOD),
        (Param::AccessType, ACCESS_TYPE_OFFLINE),
        (Param::Prompt, PROMPT_CONSENT),
    ];
    Url::parse_with_params(&oauth.auth_url, params.iter().map(|(p, v)| (p.key(), *v)))
        .map(String::from)
        .map_err(|e| format!("authorization URL: {e}"))
}

/// Start a sign-in for `server`: remember its state + verifier and return
/// the consent page URL.
pub fn begin(server: &str, oauth: &McpOAuth) -> Result<String, String> {
    let state = random_token();
    let verifier = random_token();
    let url = authorize_url(oauth, &state, &verifier)?;
    let mut guard = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let pending = guard.get_or_insert_with(HashMap::new);
    pending.retain(|_, p| p.at.elapsed() < PENDING_TTL);
    while pending.len() >= PENDING_MAX {
        let Some(oldest) = pending
            .iter()
            .max_by_key(|(_, p)| p.at.elapsed())
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        pending.remove(&oldest);
    }
    pending.insert(
        state,
        Pending {
            server: server.to_owned(),
            verifier,
            at: Instant::now(),
        },
    );
    Ok(url)
}

/// The sign-in a `state` belongs to; single use, gone after [`PENDING_TTL`].
pub fn take(state: &str) -> Result<Pending, String> {
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|pending| pending.remove(state))
        .filter(|p| p.at.elapsed() < PENDING_TTL)
        .ok_or_else(|| NOTE_UNKNOWN_STATE.to_owned())
}

/// What the provider put on the redirect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callback {
    pub code: String,
    pub state: String,
}

/// Read `code` + `state` from a redirected URL (the whole address the
/// browser landed on) or its bare query string. A provider error
/// (`error=access_denied`) becomes the error text.
pub fn parse_callback(pasted: &str) -> Result<Callback, String> {
    let pasted = pasted.trim();
    let query = match Url::parse(pasted) {
        Ok(url) => url.query().unwrap_or_default().to_owned(),
        Err(_) => pasted.trim_start_matches('?').to_owned(),
    };
    let pairs: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let get = |p: Param| pairs.get(p.key()).filter(|v| !v.is_empty()).cloned();
    if let Some(error) = get(Param::Error) {
        let detail = get(Param::ErrorDescription).unwrap_or_default();
        return Err(format!("the provider refused: {error} {detail}")
            .trim()
            .to_owned());
    }
    match (get(Param::Code), get(Param::State)) {
        (Some(code), Some(state)) => Ok(Callback { code, state }),
        _ => Err(NOTE_NO_CODE.to_owned()),
    }
}

/// A token endpoint reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub expires_in: Duration,
    /// Present on the first exchange, and when the provider rotates it.
    pub refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct TokenReply {
    #[serde(default)]
    access_token: String,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
}

#[derive(Deserialize, Default)]
struct TokenError {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

fn token_request(
    oauth: &McpOAuth,
    grant: Grant,
    extra: &[(Param, &str)],
) -> Result<Tokens, String> {
    let mut form: Vec<(&str, &str)> = vec![
        (Param::GrantType.key(), grant.as_str()),
        (Param::ClientId.key(), oauth.client_id.as_str()),
    ];
    if !oauth.client_secret.is_empty() {
        form.push((Param::ClientSecret.key(), oauth.client_secret.as_str()));
    }
    form.extend(extra.iter().map(|(p, v)| (p.key(), *v)));
    let reply = ureq::post(&oauth.token_url)
        .timeout(TOKEN_TIMEOUT)
        .set("Accept", "application/json")
        .send_form(&form);
    let body = match reply {
        Ok(resp) => resp
            .into_string()
            .map_err(|e| format!("token endpoint: read reply: {e}"))?,
        Err(ureq::Error::Status(code, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            let err: TokenError = serde_json::from_str(&text).unwrap_or_default();
            return Err(format!(
                "token endpoint refused ({code}): {} {}",
                err.error, err.error_description
            )
            .trim()
            .to_owned());
        }
        Err(e) => return Err(format!("token endpoint: {e}")),
    };
    let reply: TokenReply =
        serde_json::from_str(&body).map_err(|e| format!("token endpoint: bad reply: {e}"))?;
    if reply.access_token.is_empty() {
        return Err("token endpoint: reply without an access token".to_owned());
    }
    Ok(Tokens {
        access_token: reply.access_token,
        expires_in: Duration::from_secs(reply.expires_in.unwrap_or(EXPIRES_DEFAULT_SECS)),
        refresh_token: reply.refresh_token.filter(|t| !t.is_empty()),
    })
}

/// Trade the authorization code for tokens.
pub fn exchange(oauth: &McpOAuth, code: &str, verifier: &str) -> Result<Tokens, String> {
    token_request(
        oauth,
        Grant::AuthorizationCode,
        &[
            (Param::Code, code),
            (Param::RedirectUri, oauth.redirect_uri.as_str()),
            (Param::CodeVerifier, verifier),
        ],
    )
}

/// A fresh access token from the stored refresh token.
pub fn refresh(oauth: &McpOAuth) -> Result<Tokens, String> {
    token_request(
        oauth,
        Grant::RefreshToken,
        &[(Param::RefreshToken, oauth.refresh_token.as_str())],
    )
}
