//! A model that repeats the board call it just made (edit, edit again …)
//! must not burn its tool budget on it: the repeat is not run, the model is
//! told so, and the turn goes on to the next step (run the routine).

use std::sync::{Arc, Mutex};

use backend::app::ChatUseCase;
use backend::app::chat::TOOL_REPEATED;
use backend::domain::{
    BoardOp, BoardRequest, BoardResult, ChatCmd, GenReply, GenStats, SearchMode, SearchResult,
};
use backend::port::inbound::ChatHandling;
use backend::port::outbound::{BoardOps, Fetcher, Inference, ModelSwitch, Runner, Searcher};

const ROUTINE_ID: i64 = 26;
const MARK_TOOL_OFFER: &str = "TOOL:";
const MARK_EDITED: &str = "instruction updated";
const MARK_RAN: &str = "ran (run 7): ok";
const EDIT_LINE: &str = "TOOL: ROUTINE_EDIT 26 | daily digest without th";
const RUN_LINE: &str = "TOOL: ROUTINE_RUN 26";
const FINAL_ANSWER: &str = "edited and ran";
/// Named beside each result so a one-shot round knows what it already called.
const EDIT_LABEL: &str = "ROUTINE_EDIT: ";

const BOSS_POLICY: &str = r#"{"mode":"default","allow":["Board","Card","Routine"]}"#;

fn boss_agents() -> backend::port::outbound::MockAgentConfigRepo {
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
            permissions: Some(BOSS_POLICY.into()),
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

struct NoFetch;
impl Fetcher for NoFetch {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        Err("no fetch in test".to_string())
    }
}

struct NoShell;
impl Runner for NoShell {
    fn run(&self, _cmd: &str) -> Result<String, String> {
        Err("no shell in test".to_string())
    }
    fn write_file(&self, _path: &str, _content: &str) -> Result<(), String> {
        Err("no work tree in test".to_string())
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

/// Edits, then keeps sending the same edit until it is told the call was a
/// repeat; only then runs the routine and answers.
struct StuckOnEditEngine {
    prompts: Mutex<Vec<String>>,
}
impl Inference for StuckOnEditEngine {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let text = if prompt.contains(MARK_RAN) {
            FINAL_ANSWER
        } else if prompt.contains(TOOL_REPEATED) {
            RUN_LINE
        } else if prompt.contains(MARK_TOOL_OFFER) {
            EDIT_LINE
        } else {
            FINAL_ANSWER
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

struct RecordingBoard(Mutex<Vec<BoardOp>>);
#[async_trait::async_trait]
impl BoardOps for RecordingBoard {
    async fn exec(&self, req: BoardRequest) -> BoardResult {
        let out = match &req.op {
            BoardOp::SetRoutineInstruction { routine_id, .. } => {
                format!("routine {routine_id} `digest` {MARK_EDITED}")
            }
            BoardOp::RunRoutine { routine_id } => {
                format!("routine {routine_id} `digest` {MARK_RAN}")
            }
            _ => "ok".to_string(),
        };
        self.0.lock().expect("ops lock").push(req.op);
        Ok(out)
    }

    async fn card_context(&self, _card_id: i64) -> Option<String> {
        None
    }
}

#[tokio::test]
async fn repeated_edit_is_skipped_and_the_routine_still_runs() {
    let board = Arc::new(RecordingBoard(Mutex::new(Vec::new())));
    let engine = Arc::new(StuckOnEditEngine {
        prompts: Mutex::new(Vec::new()),
    });
    let use_case = ChatUseCase::new(
        Arc::new(NoSearch),
        Arc::new(NoFetch),
        Arc::new(NoShell),
        Arc::clone(&engine) as Arc<dyn Inference>,
        Arc::new(NoModels),
        Arc::clone(&board) as Arc<dyn BoardOps>,
        Arc::new(boss_agents()),
    );

    let outcome = use_case
        .execute(ChatCmd {
            message: "edit the digest routine to drop th, then run it".to_string(),
            mode: SearchMode::Auto,
            max_tokens: 64,
            think: false,
            board_token: Some("tok".to_string()),
            agent: Some("boss".to_string()),
            model: None,
            image: None,
            thread_id: None,
            history: String::new(),
            card_id: None,
            project_id: None,
        })
        .await
        .expect("chat turn");

    assert_eq!(outcome.text, FINAL_ANSWER);

    let ops = board.0.lock().expect("ops lock");
    let edits = ops
        .iter()
        .filter(|op| matches!(op, BoardOp::SetRoutineInstruction { .. }))
        .count();
    assert_eq!(edits, 1, "the repeated edit must not reach the board: {ops:?}");
    assert!(
        matches!(ops.last(), Some(BoardOp::RunRoutine { routine_id }) if *routine_id == ROUTINE_ID),
        "the turn must end by running the routine: {ops:?}"
    );

    let prompts = engine.prompts.lock().expect("prompts lock");
    assert!(
        prompts.iter().any(|p| p.contains(EDIT_LABEL)),
        "the edit result must name its call"
    );
}
