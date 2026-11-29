#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Web search engine setting: default, validation, persistence through
//! `setting.json` (pointed at a temp file).

use backend::infra::settings::search::{self, SEARCH_SECTION};
use core_agent::toolcall::web_search::SearchEngine;

#[test]
fn missing_or_bad_section_means_duckduckgo() {
    assert_eq!(
        search::read(&serde_json::json!({})),
        SearchEngine::DuckDuckGo
    );
    assert_eq!(
        search::read(&serde_json::json!({ SEARCH_SECTION: { "engine": "bing" } })),
        SearchEngine::DuckDuckGo
    );
}

#[test]
fn validation_needs_key_or_url() {
    assert!(search::validate(&SearchEngine::DuckDuckGo).is_ok());
    assert!(
        search::validate(&SearchEngine::Brave {
            api_key: " ".into()
        })
        .is_err()
    );
    assert!(
        search::validate(&SearchEngine::Brave {
            api_key: "k".into()
        })
        .is_ok()
    );
    assert!(
        search::validate(&SearchEngine::Searxng {
            url: "searx.local".into()
        })
        .is_err()
    );
    assert!(
        search::validate(&SearchEngine::Searxng {
            url: "http://searx.local".into()
        })
        .is_ok()
    );
}

#[test]
fn saved_engine_round_trips_and_keeps_other_sections() {
    let path = std::env::temp_dir().join(format!("susutaku-search-{}.json", std::process::id()));
    std::fs::write(&path, r#"{"local":{"endpoint":"http://x"}}"#).unwrap();
    // SAFETY: this test binary sets the variable once, before any reader.
    unsafe { std::env::set_var("SUSUTAKU_SETTINGS", &path) };
    let brave = SearchEngine::Brave {
        api_key: "secret".into(),
    };
    search::save(&brave).unwrap();
    assert_eq!(search::engine(), brave);
    assert!(search::save(&SearchEngine::Searxng { url: "nope".into() }).is_err());
    assert_eq!(search::engine(), brave, "a rejected save changes nothing");
    let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(doc["local"]["endpoint"], "http://x");
    let _ = std::fs::remove_file(path);
}
