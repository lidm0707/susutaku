//! Web adapters: search (the engine chosen in Settings — DuckDuckGo,
//! Brave or SearXNG, all pure Rust in `core_agent::toolcall::web_search`)
//! and page fetch, behind outbound ports.

use crate::domain::SearchResult;
use crate::port::outbound::{Fetcher, Searcher};

/// Searches with the saved engine; re-read per call so Settings changes
/// apply without a restart.
pub struct WebSearch;

impl From<core_agent::toolcall::web_search::SearchResult> for SearchResult {
    fn from(r: core_agent::toolcall::web_search::SearchResult) -> Self {
        Self {
            title: r.title,
            url: r.url,
            snippet: r.snippet,
        }
    }
}

impl Searcher for WebSearch {
    fn search(&self, query: &str) -> Result<Vec<SearchResult>, String> {
        crate::infra::settings::search::engine()
            .search(query)
            .map(|hits| hits.into_iter().map(Into::into).collect())
    }
}

pub struct PageFetcher;

impl Fetcher for PageFetcher {
    fn fetch(&self, url: &str) -> Result<String, String> {
        ureq::get(url)
            .call()
            .map_err(|e| e.to_string())?
            .into_string()
            .map_err(|e| e.to_string())
    }
}
