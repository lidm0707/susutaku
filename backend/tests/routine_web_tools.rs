//! Routine runs: the context block that tells the model it is an unattended
//! routine (and where its output goes), and the gated web tool loop
//! (SEARCH / FETCH). No database: scripted engine + fake web adapters.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use backend::app::routine_run::{
    CONTEXT_DISCORD_ON, CONTEXT_NO_WEB, CONTEXT_TOOLS, CONTEXT_WEB, CONTINUE_MAX,
    EARLIER_RUN_CHARS, EARLIER_RUNS_HEAD, FILES_WRITTEN_HEAD, FINAL_NOW, FOLDER_LIST_HEAD,
    INFER_MAX_TOKENS, NOTE_CALL_CUT, NOTE_CUT, NOTE_FILE_WRITTEN, NOTE_NO_BOARD, NOTE_ROUNDS_OUT,
    NOTE_TOOL_MALFORMED, NOTE_TOOL_UNAVAILABLE, ROUTINE_TOOL_ROUNDS, RoutineRunStatus, RunFacts, RunTools, WebOffer,
    WebTools, earlier_runs_block, folder_block, folder_files, is_whole_page, offered_web,
    routine_context, run_loop, run_with_tools,
};
use backend::domain::service::permission::NOTE_NEEDS_APPROVAL;
use backend::domain::{GenReply, GenStats, SearchResult, ToolSet};
use backend::infra::mem_notes::MemNotes;
use backend::port::outbound::MemNoteStore;
use backend::port::outbound::{Fetcher, Inference, Searcher};
use std::path::{Path, PathBuf};
use task_rs::Permissions;

const SNIPPET: &str = "BTC trades at 99,000 USD";
const PAGE: &str = "page body: ETH 4,000 USD";
const URL: &str = "https://example.com/prices";
const ANSWER: &str = "digest: BTC 99,000";
const ALLOW_FETCH: &str = r#"{"mode":"default","allow":["Fetch"]}"#;
const SEARCH_LINE: &str = "TOOL: SEARCH btc price today";
const CUT: &str = "CUT:";
const FILE_PATH: &str = "tools/monitor.rs";
const FILE_BODY: &str = "fn main() {}";
const FILE_BLOCK: &str = r#"<invoke name="coding"><parameter name="path">tools/monitor.rs</parameter><parameter name="code">fn main() {}</parameter></invoke>"#;
const ESCAPE_BLOCK: &str = r#"<invoke name="coding"><parameter name="path">../outside.rs</parameter><parameter name="code">x</parameter></invoke>"#;
const NOTE_LINE: &str = "TOOL: MEMORY own progress | round 3 done; next: check deadlines";
const ALLOW_LOCAL: &str = r#"{"mode":"default","allow":["Coding","Memory"]}"#;
const MCP_LINE: &str = r#"TOOL: MCP gmail.search_threads {"query": "newer_than:1d"}"#;
const ALLOW_MCP: &str = r#"{"mode":"default","allow":["Mcp(gmail:search_threads)"]}"#;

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
        // a reply scripted as `CUT:<text>` ran into the length limit
        let (text, decode_tokens) = match text.strip_prefix(CUT) {
            Some(rest) => (rest.to_owned(), INFER_MAX_TOKENS),
            None => (text, 0),
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(GenReply {
            model: "fake".to_owned(),
            text,
            stats: GenStats {
                decode_tokens,
                ..GenStats::default()
            },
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

#[test]
fn context_says_no_other_tools_exist() {
    let text = routine_context(&facts(false, true));
    assert!(text.contains(CONTEXT_TOOLS));
    assert!(CONTEXT_TOOLS.contains("no browser and no shell"));
}

#[tokio::test]
async fn an_mcp_call_without_an_allow_rule_is_not_run() {
    let (script, engine) = Scripted::engine(&[MCP_LINE, ANSWER]);
    let policy = Permissions::default();
    let offer = WebOffer {
        mcp: true,
        ..WebOffer::default()
    };
    assert!(offer.any() && !offer.web());

    let run = run_with_tools(&engine, None, &offer, &policy, "task".to_owned()).await;

    assert_eq!(run.output, ANSWER);
    // unattended: an ask is fed back, never run
    assert!(script.prompt(1).contains(NOTE_NEEDS_APPROVAL));
}

#[tokio::test]
async fn an_allowed_mcp_call_reaches_the_mcp_port() {
    let (script, engine) = Scripted::engine(&[MCP_LINE, ANSWER]);
    let policy = Permissions::from_stored(Some(ALLOW_MCP));
    let offer = WebOffer {
        mcp: true,
        ..WebOffer::default()
    };

    let run = run_with_tools(&engine, None, &offer, &policy, "task".to_owned()).await;

    assert_eq!(run.output, ANSWER);
    // no registry is installed in this test binary: the call got past the
    // gate and the port answered
    assert!(script.prompt(1).contains("no MCP servers are connected"));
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

// ── kept folder, notes, board reads, cut-off replies ──

/// A fresh routine folder under the temp dir, removed on drop.
struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("susutaku-routine-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("folder");
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn local<'a>(policy: &'a Permissions, folder: Option<&'a Path>) -> RunTools<'a> {
    RunTools {
        web: None,
        offer: WebOffer::default().with_local(folder.is_some(), true, &ToolSet::all(), policy),
        policy,
        folder,
        store: None,
        park: None,
        approved: None,
    }
}

#[tokio::test]
async fn a_file_is_written_to_the_folder_and_listed_under_the_answer() {
    let folder = Folder::new("write");
    let (script, engine) = Scripted::engine(&[FILE_BLOCK, ANSWER]);
    let policy = Permissions::from_stored(Some(ALLOW_LOCAL));
    let tools = local(&policy, Some(&folder.0));
    assert!(tools.offer.files && tools.offer.memory && tools.offer.board);

    let run = run_loop(&engine, &tools, "task".to_owned()).await;

    assert_eq!(
        std::fs::read_to_string(folder.0.join(FILE_PATH)).expect("file"),
        FILE_BODY
    );
    assert!(script.prompt(1).contains(NOTE_FILE_WRITTEN));
    assert!(run.output.starts_with(ANSWER));
    assert!(run.output.contains(FILES_WRITTEN_HEAD));
    assert!(run.output.contains(&format!("- {FILE_PATH}")));
    assert_eq!(folder_files(&folder.0), vec![FILE_PATH.to_owned()]);
}

#[tokio::test]
async fn without_an_allow_rule_nothing_is_written_or_claimed() {
    let folder = Folder::new("ask");
    let (script, engine) = Scripted::engine(&[FILE_BLOCK, ANSWER]);
    let policy = Permissions::default();
    let tools = local(&policy, Some(&folder.0));

    let run = run_loop(&engine, &tools, "task".to_owned()).await;

    assert!(folder_files(&folder.0).is_empty());
    assert!(script.prompt(1).contains(NOTE_NEEDS_APPROVAL));
    assert_eq!(run.output, ANSWER, "no file list when nothing was written");
}

#[tokio::test]
async fn a_path_outside_the_folder_is_refused() {
    let folder = Folder::new("escape");
    let (_, engine) = Scripted::engine(&[ESCAPE_BLOCK, ANSWER]);
    let policy = Permissions::from_stored(Some(ALLOW_LOCAL));

    let run = run_loop(&engine, &local(&policy, Some(&folder.0)), "task".to_owned()).await;

    assert_eq!(run.output, ANSWER);
    assert!(
        !folder
            .0
            .parent()
            .expect("parent")
            .join("outside.rs")
            .exists()
    );
}

#[tokio::test]
async fn an_own_note_is_kept_for_the_next_run() {
    let folder = Folder::new("note");
    let (_, engine) = Scripted::engine(&[NOTE_LINE, ANSWER]);
    let policy = Permissions::from_stored(Some(ALLOW_LOCAL));

    let run = run_loop(&engine, &local(&policy, Some(&folder.0)), "task".to_owned()).await;

    assert_eq!(run.output, ANSWER, "a note is not a written file");
    let next = MemNotes::new().prompt_context(None, Some(&folder.0));
    assert!(next.contains("round 3 done"), "{next}");
    assert!(
        folder_files(&folder.0).is_empty(),
        "notes are not listed as files"
    );
}

#[tokio::test]
async fn board_reads_need_a_store() {
    let (script, engine) = Scripted::engine(&["TOOL: BOARD_LIST", ANSWER]);
    let policy = Permissions::default();

    let run = run_loop(&engine, &local(&policy, None), "task".to_owned()).await;

    assert_eq!(run.output, ANSWER);
    assert!(script.prompt(1).contains(NOTE_NO_BOARD));
    // changing the board stays unavailable
    let (script, engine) = Scripted::engine(&["TOOL: ROUTINE_DELETE 3", ANSWER]);
    run_loop(&engine, &local(&policy, None), "task".to_owned()).await;
    assert!(script.prompt(1).contains(NOTE_TOOL_UNAVAILABLE));
}

#[tokio::test]
async fn a_cut_off_answer_is_continued() {
    let (script, engine) = Scripted::engine(&["CUT:part one, ", "part two."]);
    let run = run_with_tools(
        &engine,
        None,
        &WebOffer::default(),
        &Permissions::default(),
        "task".to_owned(),
    )
    .await;
    assert_eq!(run.output, "part one, part two.");
    assert_eq!(script.calls(), 2);
    assert!(script.prompt(1).contains("part one, "));
}

#[tokio::test]
async fn an_answer_still_cut_says_so() {
    let (script, engine) = Scripted::engine(&["CUT:more "]);
    let run = run_with_tools(
        &engine,
        None,
        &WebOffer::default(),
        &Permissions::default(),
        "task".to_owned(),
    )
    .await;
    assert!(run.output.ends_with(NOTE_CUT), "{}", run.output);
    assert_eq!(script.calls(), 1 + CONTINUE_MAX);
}

#[tokio::test]
async fn a_whole_page_at_the_limit_is_not_continued() {
    let page = "<!doctype html>\n<html><body>quiz</body></HTML>\n";
    let cut = format!("CUT:{page}");
    let (script, engine) = Scripted::engine(&[cut.as_str(), "(nothing was missing)"]);
    let run = run_with_tools(
        &engine,
        None,
        &WebOffer::default(),
        &Permissions::default(),
        "task".to_owned(),
    )
    .await;
    assert_eq!(run.output, page);
    assert_eq!(script.calls(), 1);
}

#[test]
fn whole_page_needs_the_closing_tag() {
    assert!(is_whole_page("<html></html>  \n"));
    assert!(!is_whole_page("<html><body>half"));
    assert!(!is_whole_page("ok"));
    assert!(!is_whole_page("ทดสอบ"));
}

#[tokio::test]
async fn a_tool_call_still_cut_after_every_continue_is_not_run() {
    // the first reply and each of the CONTINUE_MAX continues hit the limit
    let cut = "CUT:TOOL: SEARCH btc price";
    let mut replies = vec![cut; CONTINUE_MAX + 1];
    replies.push(ANSWER);
    let (script, engine) = Scripted::engine(&replies);
    let (counting, tools) = web();
    let policy = Permissions::default();
    let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);

    let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;

    assert_eq!(run.output, ANSWER);
    assert_eq!(counting.searches.load(Ordering::SeqCst), 0);
    assert!(script.prompt(CONTINUE_MAX + 1).contains(NOTE_CALL_CUT));
}

/// Routine #27 lost every file it wrote: the coding block ran into the
/// length limit and a cut call was dropped. It is now continued, joined
/// and written.
#[tokio::test]
async fn a_file_block_cut_in_half_is_continued_and_written() {
    let folder = Folder::new("cut-write");
    let (first, rest) = FILE_BLOCK.split_at(FILE_BLOCK.len() / 2);
    let first = format!("{CUT}{first}");
    let (script, engine) = Scripted::engine(&[first.as_str(), rest, ANSWER]);
    let policy = Permissions::from_stored(Some(ALLOW_LOCAL));
    let tools = local(&policy, Some(&folder.0));

    let run = run_loop(&engine, &tools, "task".to_owned()).await;

    assert_eq!(
        std::fs::read_to_string(folder.0.join(FILE_PATH)).expect("file"),
        FILE_BODY
    );
    assert!(script.prompt(2).contains(NOTE_FILE_WRITTEN));
    assert!(run.output.starts_with(ANSWER));
}

fn earlier(output: &str, ok: bool) -> task_rs::RoutineRunRow {
    task_rs::RoutineRunRow {
        id: 1,
        routine_id: 28,
        trigger: "cron".to_owned(),
        started_at: "2026-12-10T13:30:00Z".to_owned(),
        finished_at: None,
        ok,
        summary: String::new(),
        output: output.to_owned(),
    }
}

#[test]
fn earlier_runs_and_folder_files_are_shown_to_the_next_run() {
    assert_eq!(earlier_runs_block(&[]), "");
    let long = "x".repeat(EARLIER_RUN_CHARS + 50);
    let block = earlier_runs_block(&[
        earlier("picked Superteam Earn", true),
        earlier(&long, false),
    ]);
    assert!(block.starts_with(EARLIER_RUNS_HEAD));
    assert!(block.contains("picked Superteam Earn"));
    assert!(block.contains("2026-12-10T13:30:00Z"));
    assert!(block.contains("failed"));
    assert!(!block.contains(&long), "each run is clipped");

    assert_eq!(folder_block(&[]), "");
    let listed = folder_block(&[FILE_PATH.to_owned()]);
    assert!(listed.starts_with(FOLDER_LIST_HEAD));
    assert!(listed.contains(FILE_PATH));
}

/// Routine #27 posted a broken `<invoke>` block to Discord as its answer:
/// a call that does not parse now gets the malformed note and the run goes
/// on to a real answer.
#[tokio::test]
async fn a_broken_invoke_block_is_never_the_output() {
    let broken = "<invoke name=\"coding\"><parameter name=\"file\">a.py</parameter></invoke>";
    let (script, engine) = Scripted::engine(&[broken, ANSWER]);
    let (_counting, tools) = web();
    let policy = Permissions::default();
    let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);

    let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;

    assert_eq!(run.output, ANSWER);
    assert!(script.prompt(1).contains(NOTE_TOOL_MALFORMED));
}

/// Seen in real runs of a daily job hunt (GLM): a plan, then the call
/// without its `TOOL:` marker. Ten runs in a row "finished" with this text.
const BARE_AFTER_PLAN: &str = "**Goal:** daily job hunt\n\nPlan: 1) check the RSS 2) write the report\n\nFETCH https://rust.dev/jobs/rss";

#[tokio::test]
async fn a_call_without_its_marker_is_run() {
    let policy = Permissions::from_stored(Some(ALLOW_FETCH));
    for (reply, searches, fetches) in [
        (BARE_AFTER_PLAN, 0, 1),
        ("FETCH https://quantum.jobs/rss", 0, 1),
        ("`FETCH https://quantum.jobs/rss`", 0, 1),
        ("```\nFETCH https://quantum.jobs/rss\n```", 0, 1),
        ("SEARCH Rust developer salary Thailand 2026", 1, 0),
    ] {
        let (script, engine) = Scripted::engine(&[reply, ANSWER]);
        let (counting, tools) = web();
        let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);
        let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;
        assert_eq!(run.output, ANSWER, "{reply}");
        assert_eq!(
            counting.searches.load(Ordering::SeqCst),
            searches,
            "{reply}"
        );
        assert_eq!(counting.fetches.load(Ordering::SeqCst), fetches, "{reply}");
        assert_eq!(script.calls(), 2, "{reply}");
    }
}

#[tokio::test]
async fn a_call_without_its_marker_still_passes_the_gate() {
    let (script, engine) = Scripted::engine(&[BARE_AFTER_PLAN, ANSWER]);
    let (counting, tools) = web();
    let offer = offered_web(
        Some(&tools),
        &ToolSet::all(),
        &Permissions::from_stored(Some(ALLOW_FETCH)),
    );
    let run = run_with_tools(
        &engine,
        Some(&tools),
        &offer,
        &Permissions::default(),
        "task".to_owned(),
    )
    .await;
    assert_eq!(run.output, ANSWER);
    assert_eq!(counting.fetches.load(Ordering::SeqCst), 0);
    assert!(script.prompt(1).contains(NOTE_NEEDS_APPROVAL));
}

#[tokio::test]
async fn an_answer_that_only_names_a_tool_stays_the_answer() {
    let policy = Permissions::from_stored(Some(ALLOW_FETCH));
    for reply in [
        "FETCH https://rust.dev/jobs/rss returned 3 jobs:\n- A\n- B",
        "Two jobs found.\nFETCH failed on the third page",
        "Next step: search for quantum jobs",
        "Search the board tomorrow",
        "Sources used:\nSEARCH",
    ] {
        let (script, engine) = Scripted::engine(&[reply]);
        let (counting, tools) = web();
        let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);
        let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;
        assert_eq!(run.output, reply);
        assert_eq!(script.calls(), 1, "{reply}");
        assert_eq!(counting.fetches.load(Ordering::SeqCst), 0, "{reply}");
    }
}

#[tokio::test]
async fn a_run_that_ends_on_a_call_without_its_marker_fails() {
    let (script, engine) = Scripted::engine(&[BARE_AFTER_PLAN]);
    let (_, tools) = web();
    let policy = Permissions::from_stored(Some(ALLOW_FETCH));
    let offer = offered_web(Some(&tools), &ToolSet::all(), &policy);
    let run = run_with_tools(&engine, Some(&tools), &offer, &policy, "task".to_owned()).await;
    assert_eq!(run.status, RoutineRunStatus::Failed);
    assert_eq!(run.output, NOTE_ROUNDS_OUT);
    assert_eq!(script.calls(), ROUTINE_TOOL_ROUNDS + 1);
}
