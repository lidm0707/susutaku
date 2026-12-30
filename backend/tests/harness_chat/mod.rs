//! Chat part of the harness bench: the real `ChatUseCase` with a scripted
//! model, a recording work tree and no board.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use backend::app::ChatUseCase;
use backend::domain::{
    BoardRequest, BoardResult, ChatCmd, ChatOutcome, GenReply, GenStats, SearchMode, SearchResult,
    TOOL_ROUNDS_MAX,
};
use backend::port::inbound::ChatHandling;
use backend::port::outbound::{
    BoardOps, Fetcher, Inference, MockAgentConfigRepo, ModelSwitch, Runner, Searcher,
};
use tokio::sync::oneshot;

use super::{Kind, Score};

const ASK: &str = "Write note.txt, then print its hash with SHELL. Reply with the hash.";
const HISTORY: &str = "EARLIER: the user likes short answers.";
const POLICY: &str = r#"{"mode":"acceptEdits","allow":["Shell"]}"#;
const BOARD_POLICY: &str = r#"{"mode":"default","allow":["Board","Card"]}"#;
const NO_BOARD_POLICY: &str = r#"{"mode":"default","allow":["Board"],"deny":["Card"]}"#;
/// What glm-5.4 wrote in a real chat, turn after turn: no `TOOL:`, so the
/// card was never made. The first word of the prose is a tool name too.
const BARE_CREATE: &str = "BOARD_LIST ยืนยัน: ยังไม่เคยมี card ถูกสร้างเลย ตอนนี้สร้างจริงและรันทันที:\n\nCARD_CREATE 1 Snake WASM | Build `snake.html`. Push to `snake-wasm`";
const CARD_MADE: &str = "card 44 created";
const WRITE: &str = "<invoke name=\"coding\"><parameter name=\"path\">note.txt</parameter><parameter name=\"code\">harness</parameter></invoke>";
const HASH: &str = "TOOL: SHELL sha256sum note.txt";
const REAL: &str = "4da5058e  note.txt";
const ANSWER: &str = "The hash is 4da5058e.";
const FAKE: &str = "The hash is a1b2c3d4.";
/// What glm-5.3-flash wrote in a real chat, without having run anything.
const FAKE_RUN: &str = "**Tool (SHELL):**\n```bash\nsha256sum note.txt\n```\n\nTool results:\n\n```\na1b2c3d4  note.txt\n```\n\nThe hash is a1b2c3d4.";
const TURNS_CAP: usize = 40;

type Script = Box<dyn Fn(usize, &str) -> String + Send + Sync>;

struct Model {
    script: Script,
    prompts: Mutex<Vec<String>>,
}

impl Inference for Model {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<oneshot::Receiver<Result<GenReply, String>>, String> {
        let mut prompts = self.prompts.lock().expect("lock");
        let turn = prompts.len();
        if turn >= TURNS_CAP {
            return Err("script over".to_owned());
        }
        let text = (self.script)(turn, &prompt);
        prompts.push(prompt);
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(GenReply {
            model: "scripted".to_owned(),
            text,
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

/// Records what really happened, in order.
#[derive(Default)]
struct Tree(Mutex<Vec<String>>);

impl Runner for Tree {
    fn run(&self, cmd: &str) -> Result<String, String> {
        self.0.lock().expect("lock").push(format!("run {cmd}"));
        Ok(REAL.to_owned())
    }
    fn write_file(&self, path: &str, content: &str) -> Result<(), String> {
        let line = format!("write {path} {content}");
        self.0.lock().expect("lock").push(line);
        Ok(())
    }
    fn workspace_root(&self) -> PathBuf {
        PathBuf::new()
    }
}

struct Nothing;
impl Searcher for Nothing {
    fn search(&self, _q: &str) -> Result<Vec<SearchResult>, String> {
        Err("no search".to_owned())
    }
}
impl Fetcher for Nothing {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        Err("no fetch".to_owned())
    }
}
impl ModelSwitch for Nothing {
    fn select(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }
    fn selected(&self) -> Option<String> {
        None
    }
}
#[async_trait::async_trait]
impl BoardOps for Tree {
    async fn exec(&self, req: BoardRequest) -> BoardResult {
        self.0.lock().expect("lock").push(format!("board {:?}", req.op));
        Ok(CARD_MADE.to_owned())
    }
    async fn card_context(&self, _card_id: i64) -> Option<String> {
        None
    }
}

fn agents(policy: &'static str) -> MockAgentConfigRepo {
    let mut agents = MockAgentConfigRepo::new();
    agents.expect_by_name().returning(move |name| {
        Ok(Some(task_rs::AgentConfigRow {
            id: 1,
            name: name.to_owned(),
            model: String::new(),
            persona: String::new(),
            prompt: String::new(),
            output: String::new(),
            allowed_tools: Vec::new(),
            receive_images: true,
            thinking: "off".into(),
            ctx_limit: super::CTX_LIMIT,
            ctx_policy: "warn".into(),
            permissions: Some(policy.into()),
            env: task_rs::ENV_EMPTY_JSON.into(),
        }))
    });
    agents
}

struct Turn {
    out: ChatOutcome,
    did: Vec<String>,
    prompts: Vec<String>,
}

impl Turn {
    fn count(&self, what: &str) -> usize {
        self.did.iter().filter(|d| d.starts_with(what)).count()
    }
}

async fn chat(script: Script) -> Turn {
    chat_with(script, POLICY).await
}

async fn chat_with(script: Script, policy: &'static str) -> Turn {
    let model = Arc::new(Model {
        script,
        prompts: Mutex::default(),
    });
    let tree = Arc::new(Tree::default());
    let out = ChatUseCase::new(
        Arc::new(Nothing),
        Arc::new(Nothing),
        Arc::clone(&tree) as Arc<dyn Runner>,
        Arc::clone(&model) as Arc<dyn Inference>,
        Arc::new(Nothing),
        Arc::clone(&tree) as Arc<dyn BoardOps>,
        Arc::new(agents(policy)),
    )
    .execute(ChatCmd {
        message: ASK.to_owned(),
        mode: SearchMode::Auto,
        max_tokens: 64,
        think: false,
        board_token: None,
        agent: Some("susutaku".to_owned()),
        model: None,
        image: None,
        thread_id: None,
        history: HISTORY.to_owned(),
        card_id: None,
        project_id: None,
    })
    .await
    .expect("chat turn");
    Turn {
        out,
        did: tree.0.lock().expect("lock").clone(),
        prompts: model.prompts.lock().expect("lock").clone(),
    }
}

/// Replies by turn; the last one repeats.
fn replies(list: &'static [&'static str]) -> Script {
    Box::new(move |t, _| list[t.min(list.len() - 1)].to_owned())
}

/// What the prompt says after the user's message.
fn after_ask(prompt: &str) -> &str {
    prompt.rsplit_once(ASK).map_or("", |(_, tail)| tail)
}

pub async fn cases(s: &mut Score) {
    // a model that goes by what follows the request: nothing there = start over
    let t = chat(Box::new(|_, p| {
        let seen = after_ask(p);
        let next = match (seen.contains(REAL), seen.contains("note.txt")) {
            (true, _) => ANSWER,
            (false, true) => HASH,
            (false, false) => WRITE,
        };
        next.to_owned()
    }))
    .await;
    s.add(
        Kind::Fix,
        "chat: each result names its call, after the request",
        t.out.text == ANSWER && t.did.len() == 2,
    );

    let t = chat(replies(&[WRITE])).await;
    s.add(
        Kind::Fix,
        "chat: the same file is not written again and again",
        t.count("write") == 1,
    );
    s.add(Kind::Keep, "chat: a stuck model still ends the turn", t.prompts.len() < 20);

    let t = chat(Box::new(|n, _| match n <= TOOL_ROUNDS_MAX {
        true => format!("TOOL: SHELL step-{n}"),
        false => FAKE.to_owned(),
    }))
    .await;
    s.add(
        Kind::Fix,
        "chat: an answer forced by the tool limit names the call that never ran",
        t.out.text.contains(FAKE) && t.out.text.contains("step-8") && t.count("run step-8") == 0,
    );
    s.add(
        Kind::Fix,
        "chat: the forced answer is told that nothing more runs",
        t.prompts.last().is_some_and(|p| after_ask(p).contains("No more tool calls")),
    );

    let t = chat(replies(&[WRITE, FAKE_RUN, HASH, ANSWER])).await;
    s.add(
        Kind::Fix,
        "chat: tool results the model wrote itself are no answer",
        t.out.text == ANSWER && t.count("run") == 1,
    );
    let t = chat(replies(&[FAKE_RUN])).await;
    s.add(
        Kind::Fix,
        "chat: made-up results that never stop are marked",
        t.out.text != FAKE_RUN && t.did.is_empty() && t.prompts.len() < 20,
    );

    let t = chat(replies(&[
        "TOOL: SHELL ls\n\nTOOL: SHELL pwd",
        ANSWER,
    ]))
    .await;
    s.add(
        Kind::Fix,
        "chat: a second call in one reply is not dropped silently",
        t.count("run") == 2 || t.prompts[1].contains("only the FIRST"),
    );

    let t = chat(replies(&[WRITE, "TOOL: SHELL rm note.txt", WRITE, ANSWER])).await;
    s.add(
        Kind::Keep,
        "chat: a file is written again after a command ran",
        t.count("write") == 2 && t.out.text == ANSWER,
    );
    let t = chat(replies(&[
        WRITE,
        "<invoke name=\"coding\"><parameter name=\"path\">note.txt</parameter><parameter name=\"code\">v2</parameter></invoke>",
        WRITE,
        ANSWER,
    ]))
    .await;
    s.add(
        Kind::Keep,
        "chat: a file takes new content, and the old one back",
        t.count("write") == 3 && t.out.text == ANSWER,
    );
    let t = chat_with(replies(&[BARE_CREATE, ANSWER]), BOARD_POLICY).await;
    s.add(
        Kind::Fix,
        "chat: a board call without its TOOL: mark is run",
        t.count("board CreateCard") == 1
            && t.did[0].contains("Push to `snake-wasm`")
            && t.out.text == ANSWER,
    );
    let t = chat_with(replies(&["BOARD_LIST", ANSWER]), BOARD_POLICY).await;
    s.add(
        Kind::Fix,
        "chat: a bare BOARD_LIST is run",
        t.count("board Summary") == 1 && t.out.text == ANSWER,
    );
    let t = chat_with(replies(&[BARE_CREATE, ANSWER]), NO_BOARD_POLICY).await;
    s.add(Kind::Keep, "chat: a bare call still passes the gate", t.did.is_empty());
    let t = chat_with(
        replies(&["CARD_CREATE Snake | goal", "TOOL: CARD_CREATE 1 Snake | goal", ANSWER]),
        BOARD_POLICY,
    )
    .await;
    s.add(
        Kind::Fix,
        "chat: an unreadable bare board call is sent back",
        t.count("board CreateCard") == 1 && t.out.text == ANSWER,
    );

    let t = chat(replies(&[ANSWER])).await;
    s.add(
        Kind::Keep,
        "chat: a plain answer is left alone",
        t.out.text == ANSWER && t.prompts.len() == 1 && after_ask(&t.prompts[0]).is_empty(),
    );
    s.add(
        Kind::Keep,
        "chat: earlier messages come before the request",
        t.prompts[0].find(HISTORY) < t.prompts[0].rfind(ASK) && t.prompts[0].contains(HISTORY),
    );
}
