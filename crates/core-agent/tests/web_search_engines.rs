#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Search engines: DuckDuckGo results-page parsing (ads skipped, redirect
//! links decoded), Brave and SearXNG JSON, engine config serde, and a
//! SearXNG round trip against a local stub.

use std::io::{Read, Write};
use std::net::TcpListener;

use core_agent::toolcall::web_search::{
    MAX_RESULTS, NO_RESULTS_NOTE, SearchEngine, html_url, parse_brave, parse_html, parse_searxng,
};

/// Trimmed from a real html.duckduckgo.com page, plus one ad result.
const DDG_PAGE: &str = r#"<html><body><div class="results">
<div class="result results_links results_links_deep result--ad">
  <h2 class="result__title"><a class="result__a" href="https://duckduckgo.com/y.js?ad_domain=x.com&amp;u3=1">Buy Rust Now</a></h2>
  <a class="result__snippet" href="https://duckduckgo.com/y.js?x">sponsored</a>
</div>
<div class="result results_links results_links_deep web-result ">
  <div class="links_main links_deep result__body">
    <h2 class="result__title">
      <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Frust%2Dlang.github.io%2Fasync%2Dbook%2F08_ecosystem%2F00_chapter.html&amp;rut=0dc1">The Async Ecosystem - Asynchronous Programming in Rust</a>
    </h2>
    <a class="result__snippet" href="//duckduckgo.com/l/?uddg=x">The <b>Async</b> Ecosystem <b>Rust</b> currently provides
       only the bare essentials for writing <b>async</b> code.</a>
  </div>
</div>
<div class="result results_links results_links_deep web-result ">
  <h2 class="result__title"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Ftokio.rs%2F%3Fq%3Da%2Bb&amp;rut=1">Tokio - An asynchronous Rust runtime</a></h2>
</div>
</div></body></html>"#;

#[test]
fn duckduckgo_page_yields_organic_results_with_real_urls() {
    let hits = parse_html(DDG_PAGE);
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert_eq!(
        hits[0].title,
        "The Async Ecosystem - Asynchronous Programming in Rust"
    );
    assert_eq!(
        hits[0].url,
        "https://rust-lang.github.io/async-book/08_ecosystem/00_chapter.html"
    );
    assert_eq!(
        hits[0].snippet,
        "The Async Ecosystem Rust currently provides only the bare essentials for writing async code."
    );
    // `+` inside the encoded target survives; a missing snippet is empty
    assert_eq!(hits[1].url, "https://tokio.rs/?q=a+b");
    assert_eq!(hits[1].snippet, "");
    assert!(parse_html("<html>blocked</html>").is_empty());
}

#[test]
fn results_page_url_is_encoded() {
    assert_eq!(
        html_url("rust async & más"),
        "https://html.duckduckgo.com/html/?q=rust+async+%26+m%C3%A1s"
    );
}

#[test]
fn brave_and_searxng_json_parse() {
    let brave = r#"{"web":{"results":[
        {"title":"Tokio","url":"https://tokio.rs","description":"An <strong>async</strong> runtime"},
        {"title":"no url"}
    ]}}"#;
    let hits = parse_brave(brave);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].snippet, "An async runtime");
    let searx = r#"{"results":[{"title":"A","url":"https://a.example","content":"aa"}]}"#;
    assert_eq!(parse_searxng(searx)[0].url, "https://a.example");
    assert!(parse_brave("not json").is_empty());
}

#[test]
fn engine_config_round_trips() {
    for (json, engine) in [
        (r#"{"engine":"duckduckgo"}"#, SearchEngine::DuckDuckGo),
        (
            r#"{"engine":"brave","api_key":"k"}"#,
            SearchEngine::Brave {
                api_key: "k".into(),
            },
        ),
        (
            r#"{"engine":"searxng","url":"http://s"}"#,
            SearchEngine::Searxng {
                url: "http://s".into(),
            },
        ),
    ] {
        let parsed: SearchEngine = serde_json::from_str(json).unwrap();
        assert_eq!(parsed, engine);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
    }
    assert_eq!(SearchEngine::default().id(), "duckduckgo");
}

/// SearXNG stub: answers `/search?q=…&format=json` with N results.
fn searxng_stub(n: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let read = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..read]).to_string();
            let ok = req.starts_with("GET /search?q=rust+tokio&format=json ");
            let results: Vec<_> = (0..if ok { n } else { 0 })
                .map(|i| serde_json::json!({ "title": format!("r{i}"), "url": format!("https://r{i}.example"), "content": "c" }))
                .collect();
            let body = serde_json::json!({ "results": results }).to_string();
            let _ = s.write_all(
                format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes(),
            );
        }
    });
    format!("http://{addr}/")
}

#[test]
fn searxng_engine_searches_and_caps_results() {
    let engine = SearchEngine::Searxng {
        url: searxng_stub(8),
    };
    let hits = engine.search("rust tokio").unwrap();
    assert_eq!(hits.len(), MAX_RESULTS);
    assert_eq!(hits[0].title, "r0");
    let empty = SearchEngine::Searxng {
        url: searxng_stub(0),
    };
    assert_eq!(
        empty.search("rust tokio").unwrap_err(),
        format!("{NO_RESULTS_NOTE}rust tokio")
    );
}

/// Live check against DuckDuckGo: `cargo test -p core-agent -- --ignored`.
#[test]
#[ignore = "needs internet"]
fn duckduckgo_live_returns_real_results() {
    let hits = SearchEngine::DuckDuckGo
        .search("rust async runtime")
        .unwrap();
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|h| h.url.starts_with("http")), "{hits:?}");
    println!(
        "{}",
        core_agent::toolcall::web_search::SearchResult::summarize(&hits)
    );
}
