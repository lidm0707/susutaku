//! A model that fetches the same page again and again (a bot wall that
//! returns the same HTML) must not burn its tool rounds on it: the URL is
//! fetched once, later asks get TOOL_REPEATED, and the turn still answers.
//! Same for a shell command repeated right after it succeeded.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use backend::app::ChatUseCase;
use backend::app::chat::TOOL_REPEATED;
use backend::domain::{
    BoardRequest, BoardResult, ChatCmd, GenReply, GenStats, SearchMode, SearchResult,
};
use backend::port::inbound::ChatHandling;
use backend::port::outbound::{BoardOps, Fetcher, Inference, ModelSwitch, Runner, Searcher};

const FETCH_LINE: &str = "TOOL: FETCH https://example.org/scholarships";
const SHELL_LINE: &str = "TOOL: SHELL ./det";
const FINAL_ANSWER: &str = "answered without the page";
const POLICY: &str = r#"{"mode":"default","allow":["Fetch","Shell"]}"#;

fn agents() -> backend::port::outbound::MockAgentConfigRepo {
    let mut agents = backend::port::outbound::MockAgentConfigRepo::new();
    agents.expect_by_name().returning(|name| {
        Ok(Some(task_rs::AgentConfigRow {
            id: 1,
            name: name.to_string(),
            model: String::new(),
            persona: String::new(),
            prompt: String::new(),
            output: String::new(),
            allowed_tools: Vec::new(),
            receive_images: true,
            thinking: "off".into(),
            ctx_limit: 128000,
            ctx_policy: "warn".into(),
            permissions: Some(POLICY.into()),
            env: task_rs::ENV_EMPTY_JSON.into(),
        }))
    });
    agents
}

struct NoSearch;
impl Searcher for NoSearch {
    fn search(&self, _q: &str) -> Result<Vec<SearchResult>, String> {
        Err("no search in test".to_string())
    }
}

struct CountingFetch(AtomicUsize);
impl Fetcher for CountingFetch {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok("<html>bot wall</html>".to_string())
    }
}

struct CountingShell(AtomicUsize);
impl Runner for CountingShell {
    fn run(&self, _cmd: &str) -> Result<String, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok("det = 0".to_string())
    }
    fn write_file(&self, _path: &str, _content: &str) -> Result<(), String> {
        Ok(())
    }
    fn workspace_root(&self) -> std::path::PathBuf {
        std::path::PathBuf::new()
    }
}

struct NoModels;
impl ModelSwitch for NoModels {
    fn select(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }
    fn selected(&self) -> Option<String> {
        None
    }
}

struct NoBoard;
#[async_trait::async_trait]
impl BoardOps for NoBoard {
    async fn exec(&self, _req: BoardRequest) -> BoardResult {
        Ok("ok".to_string())
    }
    async fn card_context(&self, _card_id: i64) -> Option<String> {
        None
    }
}

/// Sends `line` until it is told the call was a repeat, then answers.
struct StuckEngine {
    line: &'static str,
    prompts: Mutex<Vec<String>>,
}
impl Inference for StuckEngine {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let text = if prompt.contains(TOOL_REPEATED) {
            FINAL_ANSWER
        } else {
            self.line
        };
        self.prompts.lock().expect("prompts lock").push(prompt);
        let _ = tx.send(Ok(GenReply {
            model: "fake".to_string(),
            text: text.to_string(),
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

async fn turn(line: &'static str, fetch: Arc<CountingFetch>, shell: Arc<CountingShell>) -> String {
    let use_case = ChatUseCase::new(
        Arc::new(NoSearch),
        fetch as Arc<dyn Fetcher>,
        shell as Arc<dyn Runner>,
        Arc::new(StuckEngine {
            line,
            prompts: Mutex::new(Vec::new()),
        }) as Arc<dyn Inference>,
        Arc::new(NoModels),
        Arc::new(NoBoard) as Arc<dyn BoardOps>,
        Arc::new(agents()),
    );
    use_case
        .execute(ChatCmd {
            message: "find scholarships".to_string(),
            mode: SearchMode::Auto,
            max_tokens: 64,
            think: false,
            board_token: None,
            agent: Some("susutaku".to_string()),
            model: None,
            image: None,
            thread_id: None,
            history: String::new(),
            card_id: None,
            project_id: None,
        })
        .await
        .expect("chat turn")
        .text
}

#[tokio::test]
async fn the_same_url_is_fetched_once() {
    let fetch = Arc::new(CountingFetch(AtomicUsize::new(0)));
    let shell = Arc::new(CountingShell(AtomicUsize::new(0)));
    let text = turn(FETCH_LINE, Arc::clone(&fetch), shell).await;
    assert_eq!(fetch.0.load(Ordering::SeqCst), 1);
    assert_eq!(text, FINAL_ANSWER);
}

#[tokio::test]
async fn the_same_shell_command_runs_once_in_a_row() {
    let fetch = Arc::new(CountingFetch(AtomicUsize::new(0)));
    let shell = Arc::new(CountingShell(AtomicUsize::new(0)));
    let text = turn(SHELL_LINE, fetch, Arc::clone(&shell)).await;
    assert_eq!(shell.0.load(Ordering::SeqCst), 1);
    assert_eq!(text, FINAL_ANSWER);
}
