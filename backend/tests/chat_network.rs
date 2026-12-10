#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Chat SHELL internet follows the agent's `Network` allow rule, like
//! sandbox card runs: with the rule the command runs online, without it
//! offline — and the prompt tells the model which one it has and how the
//! rule is turned on.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use backend::app::ChatUseCase;
use backend::app::chat::{CHAT_NETWORK_OFF, CHAT_NETWORK_ON};
use backend::domain::{
    ApprovalAnswer, BoardResult, ChatCmd, GenReply, GenStats, PendingCall, SearchMode,
    SearchResult, TOOL_DENIED,
};
use backend::port::inbound::ChatHandling;
use backend::port::outbound::{
    Approvals, BoardOps, Fetcher, Inference, MockAgentConfigRepo, ModelSwitch, Runner, Searcher,
};
use task_rs::AgentConfigRow;

const AGENT: &str = "dev";
const SHELL_LINE: &str = "TOOL: SHELL curl https://example.com";
const RULES_ONLINE: &str = r#"{"mode":"default","allow":["Shell(*)","Network"]}"#;
const RULES_OFFLINE: &str = r#"{"mode":"default","allow":["Shell(*)"]}"#;
/// Every mode leaves the network off without the rule — bypass included.
const RULES_BYPASS: &str = r#"{"mode":"bypassPermissions"}"#;

/// Which path each command took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Net {
    Offline,
    Online,
}

#[derive(Default)]
struct NetRunner(Mutex<Vec<Net>>);
impl Runner for NetRunner {
    fn run(&self, _cmd: &str) -> Result<String, String> {
        self.0.lock().unwrap().push(Net::Offline);
        Ok("ran".to_owned())
    }
    fn run_online(&self, _cmd: &str) -> Result<String, String> {
        self.0.lock().unwrap().push(Net::Online);
        Ok("ran".to_owned())
    }
    fn write_file(&self, _path: &str, _content: &str) -> Result<(), String> {
        Ok(())
    }
    fn workspace_root(&self) -> PathBuf {
        std::env::temp_dir().join("susutaku-chat-network-test")
    }
}

/// Replies with each scripted line in turn, then "done"; keeps every prompt.
struct Script {
    lines: Vec<&'static str>,
    at: AtomicUsize,
    prompts: Arc<Mutex<Vec<String>>>,
}
impl Inference for Script {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        self.prompts.lock().unwrap().push(prompt);
        let i = self.at.fetch_add(1, Ordering::SeqCst);
        let text = self.lines.get(i).copied().unwrap_or("done").to_owned();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(GenReply {
            model: "fake".to_owned(),
            text,
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

struct AllowAll;
#[async_trait::async_trait]
impl Approvals for AllowAll {
    async fn ask(&self, _call: PendingCall) -> ApprovalAnswer {
        ApprovalAnswer::AllowOnce
    }
}

struct NoSearch;
impl Searcher for NoSearch {
    fn search(&self, _q: &str) -> Result<Vec<SearchResult>, String> {
        Err("no search".to_owned())
    }
}
impl Fetcher for NoSearch {
    fn fetch(&self, _u: &str) -> Result<String, String> {
        Err("no fetch".to_owned())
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

fn agent_row(permissions: &str) -> AgentConfigRow {
    AgentConfigRow {
        id: 7,
        name: AGENT.into(),
        model: String::new(),
        persona: String::new(),
        prompt: String::new(),
        output: String::new(),
        allowed_tools: Vec::new(),
        receive_images: true,
        thinking: "off".into(),
        ctx_limit: 128_000,
        ctx_policy: "warn".into(),
        permissions: Some(permissions.into()),
        env: task_rs::ENV_EMPTY_JSON.into(),
    }
}

struct Harness {
    chat: ChatUseCase,
    runner: Arc<NetRunner>,
    prompts: Arc<Mutex<Vec<String>>>,
}

/// A chat bound to an agent with `permissions`; the model asks for one
/// shell command.
fn harness(permissions: &'static str) -> Harness {
    let runner = Arc::new(NetRunner::default());
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let mut agents = MockAgentConfigRepo::new();
    agents
        .expect_by_name()
        .returning(move |_| Ok(Some(agent_row(permissions))));
    let chat = ChatUseCase::new(
        Arc::new(NoSearch),
        Arc::new(NoSearch),
        runner.clone(),
        Arc::new(Script {
            lines: vec![SHELL_LINE],
            at: AtomicUsize::new(0),
            prompts: prompts.clone(),
        }),
        Arc::new(NoModels),
        Arc::new(DenyBoard),
        Arc::new(agents),
    )
    .with_approvals(Arc::new(AllowAll));
    Harness {
        chat,
        runner,
        prompts,
    }
}

fn cmd() -> ChatCmd {
    ChatCmd {
        message: "get the page".to_owned(),
        mode: SearchMode::Auto,
        max_tokens: 64,
        think: false,
        board_token: None,
        agent: Some(AGENT.to_owned()),
        model: None,
        image: None,
        thread_id: None,
        history: String::new(),
        card_id: None,
        project_id: None,
    }
}

/// Runs the turn; returns the path the shell command took and the first
/// prompt the model saw.
async fn shell_turn(permissions: &'static str) -> (Vec<Net>, String) {
    let h = harness(permissions);
    let out = h.chat.execute(cmd()).await.unwrap();
    assert!(out.tools.iter().all(|t| t.ok), "shell ran: {:?}", out.tools);
    let ran = h.runner.0.lock().unwrap().clone();
    let first_prompt = h.prompts.lock().unwrap().first().cloned().unwrap();
    (ran, first_prompt)
}

#[tokio::test]
async fn network_rule_runs_chat_shell_online_and_says_so() {
    let (ran, prompt) = shell_turn(RULES_ONLINE).await;
    assert_eq!(ran, vec![Net::Online]);
    assert!(prompt.contains(CHAT_NETWORK_ON));
    assert!(!prompt.contains(CHAT_NETWORK_OFF));
}

#[tokio::test]
async fn without_the_rule_chat_shell_stays_offline_and_the_prompt_says_how_to_enable() {
    let (ran, prompt) = shell_turn(RULES_OFFLINE).await;
    assert_eq!(ran, vec![Net::Offline]);
    assert!(prompt.contains(CHAT_NETWORK_OFF));
    assert!(!prompt.contains(CHAT_NETWORK_ON));
}

#[tokio::test]
async fn bypass_mode_alone_does_not_open_the_network() {
    let (ran, _) = shell_turn(RULES_BYPASS).await;
    assert_eq!(ran, vec![Net::Offline]);
}
