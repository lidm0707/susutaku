//! Web search, pure Rust. One [`SearchEngine`] enum, each variant fetches
//! and parses its own results:
//!
//! - `DuckDuckGo` (default, no key): the `html.duckduckgo.com` results page
//!   parsed with `scraper`; when it yields nothing (rate limit, odd query)
//!   it falls back to the Instant Answer API.
//! - `Brave`: Brave Search API (`X-Subscription-Token`).
//! - `Searxng`: a SearXNG instance's JSON API (`format=json` enabled).

use std::fmt::Display;

use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const API_URL: &str = "https://api.duckduckgo.com/";
pub const HTML_URL: &str = "https://html.duckduckgo.com/html/";
pub const BRAVE_URL: &str = "https://api.search.brave.com/res/v1/web/search";
pub const SEARXNG_PATH: &str = "/search";
pub const PARAM_QUERY: &str = "q";
pub const PARAM_FORMAT: &str = "format";
pub const FORMAT_PARAM: &str = "json";
pub const PARAM_NO_HTML: &str = "no_html";
pub const BRAVE_TOKEN_HEADER: &str = "X-Subscription-Token";
/// DuckDuckGo serves its HTML results to browser-like clients.
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) susutaku";

/// Hard cap on returned results (prompt size guard).
pub const MAX_RESULTS: usize = 5;
/// Shown when an engine yields nothing useful.
pub const NO_RESULTS_NOTE: &str = "No web results were found for: ";
/// Snippets longer than this are truncated.
pub const SNIPPET_MAX: usize = 300;

// DuckDuckGo results page markup
const SEL_RESULT: &str = "div.result";
const SEL_TITLE: &str = "a.result__a";
const SEL_SNIPPET: &str = ".result__snippet";
const AD_CLASS: &str = "result--ad";
/// Result links go through DDG's redirect; the target is in `uddg`.
const REDIRECT_PARAM: &str = "uddg=";
const AD_REDIRECT: &str = "duckduckgo.com/y.js";
const SCHEME_RELATIVE: &str = "//";
const HTTPS: &str = "https:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

impl Display for SearchResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} | {} | {}", self.title, self.url, self.snippet)
    }
}

impl SearchResult {
    pub fn summarize(items: &[Self]) -> String {
        items
            .iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Which search backend runs `SEARCH` calls. Stored as
/// `{"engine":"duckduckgo"}`, `{"engine":"brave","api_key":"…"}` or
/// `{"engine":"searxng","url":"http://…"}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "engine", rename_all = "lowercase")]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Brave {
        api_key: String,
    },
    Searxng {
        url: String,
    },
}

impl SearchEngine {
    pub const fn id(&self) -> &'static str {
        match self {
            Self::DuckDuckGo => "duckduckgo",
            Self::Brave { .. } => "brave",
            Self::Searxng { .. } => "searxng",
        }
    }

    /// Up to [`MAX_RESULTS`] results; `Err` when the engine fails or finds
    /// nothing.
    pub fn search(&self, query: &str) -> Result<Vec<SearchResult>, String> {
        let mut results = match self {
            Self::DuckDuckGo => {
                let page = get(&html_url(query), &[])?;
                let hits = parse_html(&page);
                if hits.is_empty() {
                    parse(&get(&build_url(query), &[])?)
                } else {
                    hits
                }
            }
            Self::Brave { api_key } => parse_brave(&get(
                &format!("{BRAVE_URL}?{PARAM_QUERY}={}", encode_query(query)),
                &[(BRAVE_TOKEN_HEADER, api_key.as_str())],
            )?),
            Self::Searxng { url } => parse_searxng(&get(
                &format!(
                    "{}{SEARXNG_PATH}?{PARAM_QUERY}={}&{PARAM_FORMAT}={FORMAT_PARAM}",
                    url.trim_end_matches('/'),
                    encode_query(query)
                ),
                &[],
            )?),
        };
        results.truncate(MAX_RESULTS);
        if results.is_empty() {
            return Err(format!("{NO_RESULTS_NOTE}{query}"));
        }
        Ok(results)
    }
}

/// Search with the default engine (DuckDuckGo).
pub fn search(query: &str) -> Result<Vec<SearchResult>, String> {
    SearchEngine::default().search(query)
}

fn get(url: &str, headers: &[(&str, &str)]) -> Result<String, String> {
    let mut req = crate::toolcall::http()
        .get(url)
        .set("User-Agent", USER_AGENT);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    req.call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())
}

/// Instant Answer API results for `url` (kept for callers that use it
/// directly).
pub fn request(url: &str) -> Result<Vec<SearchResult>, String> {
    Ok(parse(&get(url, &[])?))
}

pub fn build_url(query: &str) -> String {
    let encoded = encode_query(query);
    format!("{API_URL}?{PARAM_QUERY}={encoded}&{PARAM_FORMAT}={FORMAT_PARAM}&{PARAM_NO_HTML}=1")
}

pub fn html_url(query: &str) -> String {
    format!("{HTML_URL}?{PARAM_QUERY}={}", encode_query(query))
}

/// Form-style percent-encoding: spaces as `+`, unreserved bytes as-is,
/// everything else percent-encoded over the raw UTF-8 bytes.
fn encode_query(query: &str) -> String {
    const UNRESERVED: &str = "-._~";
    let mut out = String::with_capacity(query.len());
    for &b in query.as_bytes() {
        match b {
            b' ' => out.push('+'),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => out.push(b as char),
            b if UNRESERVED.as_bytes().contains(&b) => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Percent-decoding (`+` stays as-is: `uddg` is component-encoded).
fn decode_percent(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The real target of a DuckDuckGo result link; `None` for ads.
fn result_url(href: &str) -> Option<String> {
    let url = match href.split_once(REDIRECT_PARAM) {
        Some((_, rest)) => decode_percent(rest.split('&').next().unwrap_or(rest)),
        None if href.starts_with(SCHEME_RELATIVE) => format!("{HTTPS}{href}"),
        None => href.to_owned(),
    };
    (!url.contains(AD_REDIRECT) && url.starts_with("http")).then_some(url)
}

fn text_of(el: scraper::ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Organic results from a DuckDuckGo HTML results page (ads skipped).
pub fn parse_html(body: &str) -> Vec<SearchResult> {
    let (Ok(result), Ok(title), Ok(snippet)) = (
        Selector::parse(SEL_RESULT),
        Selector::parse(SEL_TITLE),
        Selector::parse(SEL_SNIPPET),
    ) else {
        return Vec::new();
    };
    Html::parse_document(body)
        .select(&result)
        .filter(|r| !r.value().classes().any(|c| c == AD_CLASS))
        .filter_map(|r| {
            let a = r.select(&title).next()?;
            let url = result_url(a.value().attr("href")?)?;
            Some(SearchResult {
                title: text_of(a),
                url,
                snippet: truncate(&r.select(&snippet).next().map(text_of).unwrap_or_default()),
            })
        })
        .filter(|r| !r.title.is_empty())
        .take(MAX_RESULTS)
        .collect()
}

fn json_hits(items: Option<&Vec<Value>>, snippet_key: &str) -> Vec<SearchResult> {
    items
        .map(|items| {
            items
                .iter()
                .filter_map(|r| {
                    Some(SearchResult {
                        title: crate::toolcall::fetch::strip_tags(r["title"].as_str()?),
                        url: r["url"].as_str()?.to_owned(),
                        snippet: truncate(&crate::toolcall::fetch::strip_tags(
                            r[snippet_key].as_str().unwrap_or_default(),
                        )),
                    })
                })
                .take(MAX_RESULTS)
                .collect()
        })
        .unwrap_or_default()
}

/// Brave Search API: `web.results[].{title,url,description}`.
pub fn parse_brave(body: &str) -> Vec<SearchResult> {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    json_hits(v["web"]["results"].as_array(), "description")
}

/// SearXNG JSON API: `results[].{title,url,content}`.
pub fn parse_searxng(body: &str) -> Vec<SearchResult> {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    json_hits(v["results"].as_array(), "content")
}

/// DuckDuckGo Instant Answer API JSON (answer box, definition, abstract,
/// related topics) — the fallback when the results page yields nothing.
pub fn parse(body: &str) -> Vec<SearchResult> {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    // Direct answer box (typed queries like "42 km to miles").
    if let Some(answer) = clean(v["Answer"].as_str()) {
        out.push(SearchResult {
            title: format!("Answer: {}", v["Heading"].as_str().unwrap_or_default()),
            url: v["AbstractURL"].as_str().unwrap_or_default().to_string(),
            snippet: answer,
        });
    }

    // Definition (dictionary/encyclopedia style queries).
    if let (Some(def), Some(url)) = (clean(v["Definition"].as_str()), v["DefinitionURL"].as_str()) {
        out.push(SearchResult {
            title: format!("Definition: {}", v["Heading"].as_str().unwrap_or_default()),
            url: url.to_string(),
            snippet: def,
        });
    }

    // Main abstract for the query.
    if let (Some(text), Some(first_url)) =
        (clean(v["AbstractText"].as_str()), v["AbstractURL"].as_str())
    {
        out.push(SearchResult {
            title: v["Heading"].as_str().unwrap_or_default().to_string(),
            url: first_url.to_string(),
            snippet: text,
        });
    }

    // Official/top links ("Results" array).
    collect_topics(v["Results"].as_array().unwrap_or(&Vec::new()), &mut out);

    // Related topics, one level of nesting.
    collect_topics(
        v["RelatedTopics"].as_array().unwrap_or(&Vec::new()),
        &mut out,
    );

    out.truncate(MAX_RESULTS);
    out
}

fn collect_topics(topics: &[Value], out: &mut Vec<SearchResult>) {
    for topic in topics {
        let item = if topic["Topics"].is_array() {
            &topic["Topics"][0]
        } else {
            topic
        };
        if let (Some(text), Some(url)) = (clean(item["Text"].as_str()), item["FirstURL"].as_str()) {
            let title = text.split(" - ").next().unwrap_or(&text).to_string();
            let snippet = truncate(&text);
            out.push(SearchResult {
                title,
                url: url.to_string(),
                snippet,
            });
        }
    }
}

/// Clean an optional API text field: skip empties, strip HTML tags, unescape entities.
fn clean(value: Option<&str>) -> Option<String> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    Some(crate::toolcall::fetch::strip_tags(text))
}

/// Char-boundary-safe truncation to `SNIPPET_MAX` chars.
fn truncate(text: &str) -> String {
    if text.chars().count() <= SNIPPET_MAX {
        return text.to_string();
    }
    let head: String = text.chars().take(SNIPPET_MAX).collect();
    format!("{head}\u{2026}")
}
