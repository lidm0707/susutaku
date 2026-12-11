//! GitHub OAuth App for agent sign-in, persisted in `setting.json` under
//! `github` (`{"client_id":"Iv1.…"}`). Device flow needs only the client
//! id — no secret, no redirect URL — so it works on a private server.
//! `SUSUTAKU_GITHUB_CLIENT_ID` is used when nothing is saved.

use serde::{Deserialize, Serialize};

use crate::infra::zai::settings::{read_doc, write_doc};

pub const GITHUB_SECTION: &str = "github";
pub const GITHUB_CLIENT_ID_ENV: &str = "SUSUTAKU_GITHUB_CLIENT_ID";
/// GitHub client ids are short (`Iv1.` + 16 hex, or 20 chars).
const CLIENT_ID_MAX_LEN: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubApp {
    #[serde(default)]
    pub client_id: String,
}

pub fn read(doc: &serde_json::Value) -> GithubApp {
    doc.get(GITHUB_SECTION)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The client id to sign in with: saved, else the env var; `None` = not set up.
pub fn client_id() -> Option<String> {
    let saved = read(&read_doc()).client_id;
    Some(saved)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var(GITHUB_CLIENT_ID_ENV).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub fn validate(app: &GithubApp) -> Result<(), String> {
    let id = app.client_id.trim();
    if id.len() > CLIENT_ID_MAX_LEN {
        return Err(format!("client id is longer than {CLIENT_ID_MAX_LEN} characters"));
    }
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-') {
        return Err("client id has characters GitHub never uses".to_owned());
    }
    Ok(())
}

/// Save the app; a blank client id clears it.
pub fn save(app: &GithubApp) -> Result<(), String> {
    validate(app)?;
    let mut doc = read_doc();
    let id = app.client_id.trim();
    match (id.is_empty(), doc.as_object_mut()) {
        (false, _) => {
            doc[GITHUB_SECTION] = serde_json::to_value(GithubApp {
                client_id: id.to_owned(),
            })
            .map_err(|e| e.to_string())?;
        }
        (true, Some(obj)) => {
            obj.remove(GITHUB_SECTION);
        }
        (true, None) => {}
    }
    write_doc(&doc)
}
