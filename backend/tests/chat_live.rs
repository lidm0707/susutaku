//! Live chat check: a real local model answers a chat turn that needs two
//! tool calls in order (write a file, then hash it) in a real podman sandbox.
//! The hash cannot be guessed, so a made-up answer fails.
//!
//! Needs podman and an OpenAI-compatible server, so it is opt-in:
//! HARNESS_MODEL=qwen/qwen4-35b-a3b HARNESS_URL=http://127.0.0.1:1234 \
//!   cargo test -p backend --test chat_live -- --ignored --nocapture

use std::sync::Arc;

use backend::app::ChatUseCase;
use backend::domain::{BoardRequest, BoardResult, ChatCmd, SearchMode, SearchResult};
use backend::infra::model_client::RemoteModel;
use backend::infra::podman::AgentSandbox;
use backend::port::inbound::ChatHandling;
use backend::port::outbound::{
    BoardOps, Fetcher, Inference, MockAgentConfigRepo, ModelSwitch, Runner, Searcher,
};

const DEFAULT_URL: &str = "http://127.0.0.1:1234";
const ROUNDS: usize = 5;
const MAX_TOKENS: usize = 4096;
const POLICY: &str = r#"{"mode":"acceptEdits","allow":["Shell"]}"#;
const ASK: &str = "Use the coding tool to write note.txt containing exactly: harness-chat-66\nThen with SHELL run: sha256sum note.txt; wc -c note.txt\nReply with only the hash and the byte count the command really printed.";
/// sha256 of the text without and with a newline at its end.
const HASHES: [&str; 2] = [
    "4da5058ebdd179295c6e100fe15307a5ef2703ec1ae0ae330e378705504dba4e",
    "269c570727c58dca8bd4ebaf83a188daf4228c9dcb77cf4b4ed83d0ae565c39f",
];

struct Nothing;
impl Searcher for Nothing {
    fn search(&self, _q: &str) -> Result<Vec<SearchResult>, String> {
        Err("no search in test".to_owned())
    }
}
impl Fetcher for Nothing {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        Err("no fetch in test".to_owned())
    }
}
#[async_trait::async_trait]
impl BoardOps for Nothing {
    async fn exec(&self, _req: BoardRequest) -> BoardResult {
        Err("no board in test".to_owned())
    }
    async fn card_context(&self, _card_id: i64) -> Option<String> {
        None
    }
}

fn agents() -> MockAgentConfigRepo {
    let mut agents = MockAgentConfigRepo::new();
    agents.expect_by_name().returning(|name| {
        Ok(Some(task_rs::AgentConfigRow {
            id: 1,
            name: name.to_owned(),
            model: String::new(),
            persona: String::new(),
            prompt: String::new(),
            output: String::new(),
            allowed_tools: Vec::new(),
            receive_images: false,
            thinking: "off".into(),
            ctx_limit: 128_000,
            ctx_policy: "compact".into(),
            permissions: Some(POLICY.into()),
            env: task_rs::ENV_EMPTY_JSON.into(),
        }))
    });
    agents
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs podman and a local model server"]
async fn a_real_model_reports_the_real_hash() {
    let name = std::env::var("HARNESS_MODEL").expect("set HARNESS_MODEL");
    let url = std::env::var("HARNESS_URL").unwrap_or_else(|_| DEFAULT_URL.to_owned());
    let model = Arc::new(RemoteModel::new(&url));
    model.select(&name).expect("select model");
    let mut passed = 0;
    for round in 0..ROUNDS {
        let dir = std::env::temp_dir().join(format!("chat-live-{}-{round}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("work tree");
        let sandbox = AgentSandbox::for_work_tree(&dir, "chat-live").expect("sandbox");
        let out = ChatUseCase::new(
            Arc::new(Nothing),
            Arc::new(Nothing),
            Arc::new(sandbox) as Arc<dyn Runner>,
            Arc::clone(&model) as Arc<dyn Inference>,
            Arc::clone(&model) as Arc<dyn ModelSwitch>,
            Arc::new(Nothing),
            Arc::new(agents()),
        )
        .execute(ChatCmd {
            message: ASK.to_owned(),
            mode: SearchMode::Auto,
            max_tokens: MAX_TOKENS,
            think: false,
            board_token: None,
            agent: Some("chat-live".to_owned()),
            model: None,
            image: None,
            thread_id: None,
            history: String::new(),
            card_id: None,
            project_id: None,
        })
        .await
        .expect("chat turn");
        let _ = std::fs::remove_dir_all(&dir);
        let ok = HASHES.iter().any(|h| out.text.contains(h));
        passed += usize::from(ok);
        let calls: Vec<String> = out.tools.iter().map(|t| format!("{:?} {}", t.kind, t.input)).collect();
        println!("  {} calls: {calls:?}\n    answer: {}", if ok { "pass" } else { "FAIL" }, out.text);
    }
    println!("live chat score ({name}): {passed}/{ROUNDS}");
    assert_eq!(passed, ROUNDS);
}
