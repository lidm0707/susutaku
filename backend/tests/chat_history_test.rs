//! Chat continuity: every model call is one-shot, so a thread's earlier
//! turns must reach the prompt — and only that thread's turns.

use std::sync::{Arc, RwLock};

use backend::app::ChatUseCase;
use backend::domain::{BoardResult, ChatCmd, GenReply, GenStats, SearchMode, SearchResult, TOOL_DENIED};
use backend::infra::postgres::Store;
use backend::port::inbound::ChatHandling;
use backend::port::outbound::{BoardOps, Fetcher, Inference, ModelSwitch, Runner, Searcher};
use task_rs::{HISTORY_HEADER, HISTORY_MAX_CHARS, ROLE_ASSISTANT, ROLE_USER, history_block};

const NO_TOOL: &str = "not used in this test";
const NEW_MESSAGE: &str = "what is my name?";

struct NoSearch;
impl Searcher for NoSearch {
    fn search(&self, _query: &str) -> Result<Vec<SearchResult>, String> {
        Err(NO_TOOL.to_owned())
    }
}

struct NoFetch;
impl Fetcher for NoFetch {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        Err(NO_TOOL.to_owned())
    }
}

struct NoShell;
impl Runner for NoShell {
    fn run(&self, _cmd: &str) -> Result<String, String> {
        Err(NO_TOOL.to_owned())
    }
    fn write_file(&self, _path: &str, _content: &str) -> Result<(), String> {
        Err(NO_TOOL.to_owned())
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

struct DenyBoard;
#[async_trait::async_trait]
impl BoardOps for DenyBoard {
    async fn exec(&self, _req: backend::domain::BoardRequest) -> BoardResult {
        Err(TOOL_DENIED.to_owned())
    }
    async fn card_context(&self, _card_id: i64) -> Option<String> {
        None
    }
}

/// Answers "ok" and keeps every prompt it was given.
#[derive(Default)]
struct RecordingEngine {
    prompts: Arc<RwLock<Vec<String>>>,
}

impl Inference for RecordingEngine {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        self.prompts.write().expect("prompts lock").push(prompt);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(GenReply {
            model: "fake".to_owned(),
            text: "ok".to_owned(),
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

fn cmd(history: String) -> ChatCmd {
    ChatCmd {
        message: NEW_MESSAGE.to_owned(),
        mode: SearchMode::Off,
        max_tokens: 64,
        think: false,
        board_token: None,
        agent: None,
        model: None,
        image: None,
        thread_id: None,
        history,
        card_id: None,
        project_id: None,
    }
}

#[tokio::test]
async fn earlier_turns_of_the_thread_reach_the_model_and_other_threads_do_not() {
    let store = Store::connect(Store::default_url()).await.expect("connect");
    let mine = store.create_chat_thread("chat", "mine", None).await.expect("thread").id;
    let other = store.create_chat_thread("chat", "other", None).await.expect("thread").id;
    store.add_chat_message(mine, ROLE_USER, "my name is Moo").await.expect("msg");
    store.add_chat_message(mine, ROLE_ASSISTANT, "hi Moo").await.expect("msg");
    store.add_chat_message(other, ROLE_USER, "my name is Somebody Else").await.expect("msg");

    let msgs = store.list_chat_messages(mine).await.expect("list");
    let history = history_block(&msgs, HISTORY_MAX_CHARS);
    store.delete_chat_thread(mine).await.expect("cleanup");
    store.delete_chat_thread(other).await.expect("cleanup");

    let engine = RecordingEngine::default();
    let prompts = Arc::clone(&engine.prompts);
    let use_case = ChatUseCase::new(
        Arc::new(NoSearch),
        Arc::new(NoFetch),
        Arc::new(NoShell),
        Arc::new(engine),
        Arc::new(NoModels),
        Arc::new(DenyBoard),
        Arc::new(backend::port::outbound::MockAgentConfigRepo::new()),
    );

    // With history: the model sees the thread's turns before the new message.
    let outcome = use_case.execute(cmd(history)).await.expect("turn");
    assert_eq!(outcome.text, "ok");
    // Without history (first turn / no thread): no block at all.
    use_case.execute(cmd(String::new())).await.expect("turn");

    let prompts = prompts.read().expect("prompts lock");
    let (with, without) = (&prompts[0], &prompts[prompts.len() - 1]);
    assert!(with.contains(HISTORY_HEADER));
    assert!(with.contains("user: my name is Moo\nassistant: hi Moo\n"));
    assert!(with.contains(NEW_MESSAGE));
    assert!(!with.contains("Somebody Else"));
    assert!(!without.contains(HISTORY_HEADER));
}
