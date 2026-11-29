//! Web search engine choice, persisted in `setting.json` under `search`
//! (`{"engine":"duckduckgo"}` · `{"engine":"brave","api_key":"…"}` ·
//! `{"engine":"searxng","url":"…"}`). Missing or unreadable → DuckDuckGo.

use core_agent::toolcall::web_search::SearchEngine;

use crate::infra::zai::settings::{read_doc, write_doc};

pub const SEARCH_SECTION: &str = "search";
const HTTP_SCHEMES: [&str; 2] = ["http://", "https://"];

pub fn read(doc: &serde_json::Value) -> SearchEngine {
    doc.get(SEARCH_SECTION)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The saved engine (read per search, so a change applies at once).
pub fn engine() -> SearchEngine {
    read(&read_doc())
}

pub fn validate(engine: &SearchEngine) -> Result<(), String> {
    match engine {
        SearchEngine::DuckDuckGo => Ok(()),
        SearchEngine::Brave { api_key } if api_key.trim().is_empty() => {
            Err("Brave Search needs an API key".to_owned())
        }
        SearchEngine::Searxng { url } if !HTTP_SCHEMES.iter().any(|s| url.starts_with(s)) => {
            Err("SearXNG needs an http(s):// URL".to_owned())
        }
        _ => Ok(()),
    }
}

pub fn save(engine: &SearchEngine) -> Result<(), String> {
    validate(engine)?;
    let mut doc = read_doc();
    doc[SEARCH_SECTION] = serde_json::to_value(engine).map_err(|e| e.to_string())?;
    write_doc(&doc)
}
