//! Routine runs: the context block that tells the model it is an unattended
//! routine (and where its output goes), and the gated web tool loop
//! (SEARCH / FETCH). No database: scripted engine + fake web adapters.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use backend::app::routine_run::{
    CONTEXT_DISCORD_ON, CONTEXT_NO_WEB, CONTEXT_WEB, FINAL_NOW, NOTE_ROUNDS_OUT,
    NOTE_TOOL_UNAVAILABLE, ROUTINE_TOOL_ROUNDS, RoutineRunStatus, RunFacts, WebOffer, WebTools,
    offered_web, routine_context, run_with_tools,
};
use backend::domain::service::permission::NOTE_NEEDS_APPROVAL;
use backend::domain::{GenReply, GenStats, SearchResult, ToolSet};
use backend::port::outbound::{Fetcher, Inference, Searcher};
use task_rs::Permissions;

const SNIPPET: &str = "BTC trades at 99,000 USD";
const PAGE: &str = "page body: ETH 4,000 USD";
const URL: &str = "https://example.com/prices";
const ANSWER: &str = "digest: BTC 99,000";
const ALLOW_FETCH: &str = r#"{"mode":"default","allow":["Fetch"]}"#;
const SEARCH_LINE: &str = "TOOL: SEARCH btc price today";

/// Replies in order (the last one repeats); every prompt is recorded.
struct Scripted {
    replies: Mutex<VecDeque<String>>,
    prompts: Mutex<Vec<String>>,
}

impl Scripted {
    fn engine(replies: &[&str]) -> (Arc<Self>, Arc<dyn Inference>) {
        let me = Arc::new(Self {
            replies: Mutex::new(replies.iter().map(|r| (*r).to_owned()).collect()),
            prompts: Mutex::new(Vec::new()),
        });
        let engine: Arc<dyn Inference> = me.clone();
        (me, engine)
    }

    fn prompt(&self, n: usize) -> String {
        self.prompts.lock().expect("prompts")[n].clone()
    }

    fn calls(&self) -> usize {
        self.prompts.lock().expect("prompts").len()
    }
}

impl Inference for Scripted {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        self.prompts.lock().expect("prompts").push(prompt);
        let mut replies = self.replies.lock().expect("replies");
        let text = match replies.len() {
            1 => replies[0].clone(),
            _ => replies.pop_front().expect("scripted reply"),
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(GenReply {
            model: "fake".to_owned(),
            text,
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

#[derive(Default)]
struct CountingWeb {
    searches: AtomicUsize,
    fetches: AtomicUsize,
}

impl Searcher for CountingWeb {
    fn search(&self, _query: &str) -> Result<Vec<SearchResult>, String> {
        self.searches.fetch_add(1, Ordering::SeqCst);
        Ok(vec![SearchResult {
            title: "prices".to_owned(),
            url: URL.to_owned(),
            snippet: SNIPPET.to_owned(),
        }])
    }
}

impl Fetcher for CountingWeb {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        Ok(PAGE.to_owned())
    }
}

fn web() -> (Arc<CountingWeb>, WebTools) {
    let counting = Arc::new(CountingWeb::default());
    let tools = WebTools::new(counting.clone(), counting.clone());
    (counting, tools)
}

fn facts(discord: bool, web: bool) -> RunFacts<'static> {
    RunFacts {
        name: "Daily crypto market digest",
        trigger: "cron",
        now: "2026-12-08T06:00:00+00:00",
        discord,
        web,
    }
}

#[test]
fn context_says_what_a_routine_run_is() {
    let text = routine_context(&facts(true, true));
    assert!(text.contains("Daily crypto market digest"));
    assert!(text.contains("2026-12-08T06:00:00+00:00"));
    assert!(text.contains("run history"));
    assert!(text.contains("inbox"));
    assert!(text.contains(CONTEXT_DISCORD_ON));
    assert!(text.contains(CONTEXT_WEB));
    assert!(!text.contains(CONTEXT_NO_WEB));

    let plain = routine_context(&facts(false, false));
    assert!(!plain.contains(CONTEXT_DISCORD_ON));
    assert!(plain.contains(CONTEXT_NO_WEB));
}

#[test]
fn nothing_is_offered_without_web_tools() {
    let offer = offered_web(None, &ToolSet::all(), &Permissions::default());
    assert_eq!(offer, WebOffer::default());
    let (_, tools) = web();
    let offer = offered_web(Some(&tools), &ToolSet::all(), &Permissions::default());
    assert!(offer.search && offer.fetch);
}

#[tokio::test]
async fn search_result_reaches_the_model_then_it_answers() {
    let (script, engine) = Scripted::engine(&[SEARCH_LINE, ANSWER]);
    let (counting, tools) = web();
    let policy = Permissions::default();
    let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);

    let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;

    assert_eq!(run.status, RoutineRunStatus::Ok);
    assert_eq!(run.output, ANSWER);
    assert_eq!(counting.searches.load(Ordering::SeqCst), 1);
    assert_eq!(script.calls(), 2);
    assert!(script.prompt(1).contains(SNIPPET), "result fed back");
}

#[tokio::test]
async fn fetch_needs_an_allow_rule_when_unattended() {
    let line = format!("TOOL: FETCH {URL}");

    // default policy: Fetch asks, nobody is there to answer → not run
    let (script, engine) = Scripted::engine(&[&line, ANSWER]);
    let (counting, tools) = web();
    let policy = Permissions::default();
    let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);
    let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;
    assert_eq!(run.output, ANSWER);
    assert_eq!(counting.fetches.load(Ordering::SeqCst), 0);
    assert!(script.prompt(1).contains(NOTE_NEEDS_APPROVAL));

    // allow rule: the page is read and fed back
    let (script, engine) = Scripted::engine(&[&line, ANSWER]);
    let (counting, tools) = web();
    let policy = Permissions::from_stored(Some(ALLOW_FETCH));
    let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);
    let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;
    assert_eq!(run.output, ANSWER);
    assert_eq!(counting.fetches.load(Ordering::SeqCst), 1);
    assert!(script.prompt(1).contains(PAGE));
}

#[tokio::test]
async fn other_tools_are_refused_not_run() {
    let (script, engine) = Scripted::engine(&["TOOL: SHELL rm -rf work", ANSWER]);
    let (counting, tools) = web();
    let policy = Permissions::default();
    let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);

    let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;

    assert_eq!(run.output, ANSWER);
    assert_eq!(counting.searches.load(Ordering::SeqCst), 0);
    assert!(script.prompt(1).contains(NOTE_TOOL_UNAVAILABLE));
}

#[tokio::test]
async fn a_run_that_never_answers_fails() {
    let (script, engine) = Scripted::engine(&[SEARCH_LINE]);
    let (counting, tools) = web();
    let policy = Permissions::default();
    let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);

    let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;

    assert_eq!(run.status, RoutineRunStatus::Failed);
    assert_eq!(run.output, NOTE_ROUNDS_OUT);
    assert_eq!(
        counting.searches.load(Ordering::SeqCst),
        ROUTINE_TOOL_ROUNDS
    );
    assert_eq!(script.calls(), ROUTINE_TOOL_ROUNDS + 1);
    assert!(script.prompt(ROUTINE_TOOL_ROUNDS).ends_with(FINAL_NOW));
}

#[tokio::test]
async fn text_only_run_returns_the_reply_untouched() {
    let (script, engine) = Scripted::engine(&[ANSWER]);
    let policy = Permissions::default();

    let run = run_with_tools(
        &engine,
        None,
        &WebOffer::default(),
        &policy,
        "task".to_owned(),
    )
    .await;

    assert_eq!(run.status, RoutineRunStatus::Ok);
    assert_eq!(run.output, ANSWER);
    assert_eq!(script.calls(), 1);
}
