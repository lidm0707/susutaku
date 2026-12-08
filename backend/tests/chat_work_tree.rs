#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Every chat turn runs in its own work tree: a thread keeps its own, a
//! turn without a thread gets a one-turn work tree that is deleted when the
//! turn ends (own memory with it), and a work tree that cannot be created
//! never falls back to the shared sandbox. Shared memory outlives all of it.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use backend::app::ChatUseCase;
use backend::app::chat::{NOTE_NO_WORK_TREE, ONE_TURN_PREFIX};
use backend::domain::{
    ApprovalAnswer, BoardResult, ChatCmd, GenReply, GenStats, PendingCall, SearchMode,
    SearchResult, TOOL_DENIED,
};
use backend::infra::mem_notes::MemNotes;
use backend::port::inbound::ChatHandling;
use backend::port::outbound::{
    Approvals, BoardOps, Fetcher, Inference, ModelSwitch, Runner, Searcher, ThreadEnvs,
};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("susutaku-chatwt-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A work tree that is just a folder; shell echoes the command.
struct DirRunner(PathBuf);
impl Runner for DirRunner {
    fn run(&self, cmd: &str) -> Result<String, String> {
        Ok(format!("ran {cmd}"))
    }
    fn write_file(&self, path: &str, content: &str) -> Result<(), String> {
        fs::write(self.0.join(path), content).map_err(|e| e.to_string())
    }
    fn workspace_root(&self) -> PathBuf {
        self.0.clone()
    }
}

/// Thread environments under `root/<key>`, recording every request and
/// release; `fail` makes creation fail.
struct FakeEnvs {
    root: PathBuf,
    fail: bool,
    asked: Mutex<Vec<String>>,
    released: Mutex<Vec<String>>,
}
impl ThreadEnvs for FakeEnvs {
    fn runner_for(&self, key: &str, _agent: Option<&str>) -> Result<Arc<dyn Runner>, String> {
        self.asked.lock().unwrap().push(key.to_owned());
        if self.fail {
            return Err("podman unavailable".to_owned());
        }
        let dir = self.root.join(key);
        fs::create_dir_all(&dir).unwrap();
        Ok(Arc::new(DirRunner(dir)))
    }
    fn release(&self, key: &str) {
        self.released.lock().unwrap().push(key.to_owned());
        let _ = fs::remove_dir_all(self.root.join(key));
    }
}

/// The global sandbox: any use of it fails the test.
struct SharedSandbox;
impl Runner for SharedSandbox {
    fn run(&self, cmd: &str) -> Result<String, String> {
        panic!("shared sandbox used for {cmd:?}");
    }
    fn write_file(&self, path: &str, _content: &str) -> Result<(), String> {
        panic!("shared sandbox used for {path:?}");
    }
    fn workspace_root(&self) -> PathBuf {
        PathBuf::from("/shared-sandbox-must-not-be-used")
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

struct Harness {
    chat: ChatUseCase,
    envs: Arc<FakeEnvs>,
    prompts: Arc<Mutex<Vec<String>>>,
    share_root: PathBuf,
}

fn harness(tag: &str, fail_envs: bool, lines: Vec<&'static str>) -> Harness {
    let root = scratch(tag);
    let envs = Arc::new(FakeEnvs {
        root: root.join("envs"),
        fail: fail_envs,
        asked: Mutex::new(Vec::new()),
        released: Mutex::new(Vec::new()),
    });
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let share_root = root.join("mem_share");
    let chat = ChatUseCase::new(
        Arc::new(NoSearch),
        Arc::new(NoSearch),
        Arc::new(SharedSandbox),
        Arc::new(Script {
            lines,
            at: AtomicUsize::new(0),
            prompts: prompts.clone(),
        }),
        Arc::new(NoModels),
        Arc::new(DenyBoard),
        Arc::new(backend::port::outbound::MockAgentConfigRepo::new()),
    )
    .with_thread_envs(envs.clone())
    .with_mem_notes(Arc::new(MemNotes::at(&share_root)))
    .with_approvals(Arc::new(AllowAll));
    Harness {
        chat,
        envs,
        prompts,
        share_root,
    }
}

fn cmd(thread: Option<&str>, project: Option<i64>) -> ChatCmd {
    ChatCmd {
        message: "work on it".to_owned(),
        mode: SearchMode::Auto,
        max_tokens: 64,
        think: false,
        board_token: None,
        agent: None,
        model: None,
        image: None,
        thread_id: thread.map(str::to_owned),
        history: String::new(),
        card_id: None,
        project_id: project,
    }
}

#[tokio::test]
async fn turn_without_thread_gets_a_one_turn_work_tree_that_is_deleted() {
    let h = harness(
        "one-turn",
        false,
        vec![
            "TOOL: SHELL ls",
            "TOOL: MEMORY own scratch | half done",
            "TOOL: MEMORY share deploy | use make deploy",
        ],
    );
    let out = h.chat.execute(cmd(None, Some(4))).await.unwrap();
    assert_eq!(out.text, "done");
    assert!(out.tools.iter().all(|t| t.ok), "every tool ran: {:?}", out.tools);

    let asked = h.envs.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].starts_with(ONE_TURN_PREFIX), "{asked:?}");
    // released at the end of the turn: work tree + own memory are gone
    assert_eq!(*h.envs.released.lock().unwrap(), asked);
    assert!(!h.envs.root.join(&asked[0]).exists());
    // shared memory outlives the work tree
    let shared = fs::read_to_string(h.share_root.join("4/deploy.md")).unwrap();
    assert_eq!(shared.trim(), "use make deploy");
}

#[tokio::test]
async fn thread_keeps_its_work_tree_and_sees_its_memory_next_turn() {
    let h = harness("thread", false, vec!["TOOL: MEMORY own todo | fix login test"]);
    h.chat.execute(cmd(Some("55"), Some(4))).await.unwrap();
    assert_eq!(*h.envs.asked.lock().unwrap(), vec!["55".to_owned()]);
    assert!(h.envs.released.lock().unwrap().is_empty(), "thread envs are kept");
    assert!(h.envs.root.join("55/.mem/todo.md").exists());

    // next turn in the same thread: own memory is in the prompt
    h.chat.execute(cmd(Some("55"), Some(4))).await.unwrap();
    let prompts = h.prompts.lock().unwrap();
    assert!(
        prompts.last().unwrap().contains("## todo\nfix login test"),
        "own memory missing from the next turn's prompt"
    );
}

#[tokio::test]
async fn unavailable_work_tree_fails_file_tools_instead_of_sharing() {
    // SharedSandbox panics if the turn falls back to it
    let h = harness("unavailable", true, vec!["TOOL: SHELL ls"]);
    let out = h.chat.execute(cmd(Some("77"), None)).await.unwrap();
    let shell = out.tools.first().unwrap();
    assert!(!shell.ok);
    assert!(shell.summary.contains(NOTE_NO_WORK_TREE), "{}", shell.summary);
}
