#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! OAuth sign-in for HTTP MCP servers: the consent URL (PKCE), reading the
//! provider's redirect, secret handling, and the registry signing in and
//! connecting with a refreshed bearer token against stub servers.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use backend::infra::mcp::{McpRegistry, NOTE_NOT_SIGNED_IN};
use backend::infra::mcp_oauth::{
    Callback, NOTE_NO_CODE, NOTE_UNKNOWN_STATE, authorize_url, challenge, parse_callback,
};
use backend::infra::settings::mcp::{McpOAuth, McpServer, SECRET_MASK};
use backend::port::outbound::McpTools;
use mcp_client::Transport;
use serde_json::json;
use url::Url;

const CLIENT_ID: &str = "client-1.apps.example";
const CLIENT_SECRET: &str = "s3cret";
const REDIRECT: &str = "http://localhost:8991/api/mcp/oauth/callback";
const SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const CODE: &str = "code-1";
const REFRESH: &str = "refresh-1";
const ACCESS: &str = "access-1";
/// RFC 7636 appendix B.
const RFC_VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const RFC_CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

fn oauth(token_url: &str, refresh_token: &str) -> McpOAuth {
    McpOAuth {
        client_id: CLIENT_ID.into(),
        client_secret: CLIENT_SECRET.into(),
        auth_url: "https://accounts.example/auth".into(),
        token_url: token_url.into(),
        scopes: vec![SCOPE.into()],
        redirect_uri: REDIRECT.into(),
        refresh_token: refresh_token.into(),
    }
}

fn server(name: &str, url: &str, oauth: McpOAuth) -> McpServer {
    McpServer {
        name: name.into(),
        enabled: true,
        transport: Transport::Http {
            url: url.into(),
            headers: BTreeMap::new(),
        },
        oauth: Some(oauth),
    }
}

fn query(url: &str) -> BTreeMap<String, String> {
    Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

#[test]
fn consent_url_carries_the_client_scope_state_and_pkce() {
    let url = authorize_url(
        &oauth("https://t.example/token", ""),
        "state-1",
        RFC_VERIFIER,
    )
    .unwrap();
    assert!(url.starts_with("https://accounts.example/auth?"));
    let q = query(&url);
    assert_eq!(q["client_id"], CLIENT_ID);
    assert_eq!(q["redirect_uri"], REDIRECT);
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["scope"], SCOPE);
    assert_eq!(q["state"], "state-1");
    assert_eq!(q["code_challenge"], RFC_CHALLENGE);
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["access_type"], "offline");
    assert!(
        !url.contains(CLIENT_SECRET),
        "the secret never goes to the browser"
    );
    assert_eq!(challenge(RFC_VERIFIER), RFC_CHALLENGE);
}

#[test]
fn redirect_is_read_from_a_pasted_address_or_a_bare_query() {
    let want = Callback {
        code: "4/abc".into(),
        state: "st".into(),
    };
    let pasted = format!("  {REDIRECT}?state=st&code=4%2Fabc&scope=x \n");
    assert_eq!(parse_callback(&pasted).unwrap(), want);
    assert_eq!(parse_callback("code=4%2Fabc&state=st").unwrap(), want);
    assert_eq!(parse_callback("?code=4%2Fabc&state=st").unwrap(), want);
    assert_eq!(parse_callback(REDIRECT).unwrap_err(), NOTE_NO_CODE);
    assert_eq!(parse_callback("code=only").unwrap_err(), NOTE_NO_CODE);
    let refused = parse_callback("error=access_denied&state=st").unwrap_err();
    assert!(refused.contains("access_denied"), "{refused}");
}

#[test]
fn oauth_secrets_are_masked_and_the_api_cannot_set_the_refresh_token() {
    let stored = server(
        "gmail",
        "https://x.dev/mcp",
        oauth("https://t.example/token", REFRESH),
    );
    let masked = stored.masked();
    let shown = masked.oauth.as_ref().unwrap();
    assert_eq!(shown.client_secret, SECRET_MASK);
    assert_eq!(shown.refresh_token, SECRET_MASK);
    assert_eq!(shown.client_id, CLIENT_ID);
    // a masked echo keeps both stored secrets
    assert_eq!(masked.unmask_from(&stored), stored);

    // a value sent for the refresh token is ignored
    let mut forged = stored.masked();
    forged.oauth.as_mut().unwrap().refresh_token = "attacker".into();
    assert_eq!(forged.unmask_from(&stored), stored);
    let fresh = server(
        "new",
        "https://x.dev/mcp",
        oauth("https://t.example/token", "attacker"),
    );
    assert!(!fresh.without_sign_in().oauth.unwrap().signed_in());

    // another client: the stored sign-in no longer fits
    let mut other = stored.masked();
    other.oauth.as_mut().unwrap().client_id = "client-2".into();
    assert!(!other.unmask_from(&stored).oauth.unwrap().signed_in());

    // a server never signed in shows no mask
    let signed_out = server(
        "gmail",
        "https://x.dev/mcp",
        oauth("https://t.example/token", ""),
    );
    assert_eq!(signed_out.masked().oauth.unwrap().refresh_token, "");
}

#[test]
fn oauth_config_is_validated() {
    let ok = server(
        "gmail",
        "https://x.dev/mcp",
        oauth("https://t.example/token", ""),
    );
    assert!(ok.validate().is_ok());
    let mut no_id = ok.clone();
    no_id.oauth.as_mut().unwrap().client_id = " ".into();
    assert!(no_id.validate().is_err());
    let mut bad_url = ok.clone();
    bad_url.oauth.as_mut().unwrap().token_url = "t.example/token".into();
    assert!(bad_url.validate().is_err());
    let mut stdio = ok;
    stdio.transport = Transport::Stdio {
        command: "uvx".into(),
        args: Vec::new(),
        env: BTreeMap::new(),
    };
    assert!(stdio.validate().is_err(), "oauth is for http servers");
    // a server saved before OAuth existed still loads
    let old: McpServer =
        serde_json::from_value(json!({ "name": "a", "transport": "http", "url": "https://x" }))
            .unwrap();
    assert_eq!(old.oauth, None);
    assert!(!serde_json::to_string(&old).unwrap().contains("oauth"));
}

// ── stubs: a token endpoint and an MCP server that wants `Bearer access-1` ──

#[derive(Default)]
struct TokenStub {
    /// Request bodies (form-encoded), in order.
    forms: Mutex<Vec<String>>,
    hits: AtomicUsize,
}

fn spawn<F: Fn(String) -> (u16, String) + Send + 'static>(path: &str, answer: F) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (status, body) = answer(read_request(&mut stream));
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    format!("http://{addr}{path}")
}

fn spawn_token_stub() -> (Arc<TokenStub>, String) {
    let stub = Arc::new(TokenStub::default());
    let seen = Arc::clone(&stub);
    let url = spawn("/token", move |req| {
        let form = req.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned();
        let pairs: BTreeMap<String, String> = url::form_urlencoded::parse(form.as_bytes())
            .into_owned()
            .collect();
        seen.forms.lock().unwrap().push(form);
        seen.hits.fetch_add(1, Ordering::SeqCst);
        let get = |k: &str| pairs.get(k).map(String::as_str).unwrap_or_default();
        let client_ok = get("client_id") == CLIENT_ID && get("client_secret") == CLIENT_SECRET;
        match (client_ok, get("grant_type")) {
            (true, "authorization_code")
                if get("code") == CODE
                    && get("redirect_uri") == REDIRECT
                    && !get("code_verifier").is_empty() =>
            {
                (
                    200,
                    json!({ "access_token": ACCESS, "expires_in": 3600, "refresh_token": REFRESH })
                        .to_string(),
                )
            }
            (true, "refresh_token") if get("refresh_token") == REFRESH => (
                200,
                json!({ "access_token": ACCESS, "expires_in": 3600 }).to_string(),
            ),
            _ => (
                400,
                json!({ "error": "invalid_grant", "error_description": "bad code" }).to_string(),
            ),
        }
    });
    (stub, url)
}

fn spawn_mcp_stub() -> String {
    spawn("/mcp", |req| {
        let authed = req
            .to_ascii_lowercase()
            .contains(&format!("authorization: bearer {ACCESS}"));
        let body: serde_json::Value =
            serde_json::from_str(req.split("\r\n\r\n").nth(1).unwrap_or("{}")).unwrap_or_default();
        let mut reply = match (authed, body["method"].as_str()) {
            (false, _) => json!({ "error": { "message": "unauthorized" } }),
            (_, Some("initialize")) => json!({ "result": { "protocolVersion": "2025-03-26" } }),
            (_, Some("tools/list")) => {
                json!({ "result": { "tools": [{ "name": "search_threads" }] } })
            }
            (_, Some("tools/call")) => {
                json!({ "result": { "content": [{ "type": "text", "text": "3 threads" }] } })
            }
            _ => return (200, String::new()),
        };
        reply["jsonrpc"] = json!("2.0");
        reply["id"] = body["id"].clone();
        (200, reply.to_string())
    })
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&data).to_string();
        let Some(head) = text.find("\r\n\r\n") else {
            continue;
        };
        let len = text
            .lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            })
            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if data.len() >= head + 4 + len {
            break;
        }
    }
    String::from_utf8_lossy(&data).to_string()
}

#[test]
fn a_signed_in_server_connects_with_a_refreshed_bearer_token() {
    let (tokens, token_url) = spawn_token_stub();
    let reg = McpRegistry::with_servers(vec![server(
        "gmail",
        &spawn_mcp_stub(),
        oauth(&token_url, REFRESH),
    )]);

    let st = reg.refresh("gmail").unwrap();
    assert!(st.connected, "{:?}", st.error);
    assert_eq!(
        reg.call("gmail", "search_threads", "{}").unwrap(),
        "3 threads"
    );
    // one refresh: the access token is cached and the session reused
    reg.refresh("gmail").unwrap();
    assert_eq!(tokens.hits.load(Ordering::SeqCst), 1);
    assert!(tokens.forms.lock().unwrap()[0].contains("grant_type=refresh_token"));
}

#[test]
fn a_server_not_signed_in_says_so_instead_of_connecting() {
    let (tokens, token_url) = spawn_token_stub();
    let reg = McpRegistry::with_servers(vec![server(
        "gmail",
        &spawn_mcp_stub(),
        oauth(&token_url, ""),
    )]);
    let st = reg.refresh("gmail").unwrap();
    assert!(!st.connected);
    assert_eq!(st.error.as_deref(), Some(NOTE_NOT_SIGNED_IN));
    assert_eq!(tokens.hits.load(Ordering::SeqCst), 0);
}

#[test]
fn a_refused_refresh_token_is_reported() {
    let (_, token_url) = spawn_token_stub();
    let reg = McpRegistry::with_servers(vec![server(
        "gmail",
        &spawn_mcp_stub(),
        oauth(&token_url, "revoked"),
    )]);
    let err = reg.refresh("gmail").unwrap().error.unwrap();
    assert!(err.contains("invalid_grant"), "{err}");
}

/// The whole sign-in: begin → the provider's redirect → tokens stored →
/// connected. Writes the settings file, so it gets its own.
#[test]
fn sign_in_stores_the_refresh_token_and_connects() {
    let path = std::env::temp_dir().join(format!("susutaku-mcp-oauth-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    // SAFETY: the only test in this binary that reads the settings file.
    unsafe { std::env::set_var("SUSUTAKU_SETTINGS", &path) };

    let (tokens, token_url) = spawn_token_stub();
    let reg = McpRegistry::with_servers(vec![server(
        "gmail",
        &spawn_mcp_stub(),
        oauth(&token_url, ""),
    )]);

    let consent = reg.oauth_begin("gmail").unwrap();
    let state = query(&consent)["state"].clone();
    assert!(reg.oauth_begin("nope").is_err());

    // a state nobody started is refused before any token request
    let forged = Callback {
        code: CODE.into(),
        state: "forged".into(),
    };
    assert_eq!(reg.oauth_finish(&forged).unwrap_err(), NOTE_UNKNOWN_STATE);
    assert_eq!(tokens.hits.load(Ordering::SeqCst), 0);

    let callback = parse_callback(&format!("{REDIRECT}?code={CODE}&state={state}")).unwrap();
    assert_eq!(reg.oauth_finish(&callback).unwrap(), "gmail");
    // single use
    assert_eq!(reg.oauth_finish(&callback).unwrap_err(), NOTE_UNKNOWN_STATE);

    let saved = reg.servers().remove(0).oauth.unwrap();
    assert_eq!(saved.refresh_token, REFRESH);
    assert!(reg.status("gmail").connected);
    // the exchange's access token is reused: no refresh request followed
    assert_eq!(tokens.hits.load(Ordering::SeqCst), 1);
    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert!(on_disk.contains(REFRESH), "kept across restarts");

    reg.oauth_disconnect("gmail").unwrap();
    assert!(!reg.servers().remove(0).oauth.unwrap().signed_in());
    assert_eq!(
        reg.refresh("gmail").unwrap().error.as_deref(),
        Some(NOTE_NOT_SIGNED_IN)
    );
    let _ = std::fs::remove_file(&path);
}
