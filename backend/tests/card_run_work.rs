//! Pure-helper tests for the card-run sandbox mode: the path-escape guard,
//! the slot key and the prompt build.

use backend::app::card_run::{
    GIT_FULL_HINT, GIT_LOCAL_HINT, GIT_READ_HINT, GITHUB_TOKEN_VAR, RunMode, WorkStep,
    resolve_in_tree, select_mode, slot_key, work_prompt, work_step,
};
use std::path::Path;
use task_rs::{AgentConfigRow, CardRow};

#[test]
fn resolve_in_tree_rejects_escape() {
    let root = Path::new("/tmp/work-tree-root");
    let rel = resolve_in_tree(root, "src/main.rs").expect("normal relative path");
    assert_eq!(rel, root.join("src/main.rs"));
    for bad in [
        "/etc/passwd",
        "../escape.txt",
        "a/../../escape.txt",
        ".",
        "./x",
    ] {
        assert!(resolve_in_tree(root, bad).is_err(), "must reject {bad}");
    }
}

#[test]
fn slot_key_joins_agent_and_card() {
    assert_eq!(slot_key("dev", 42), "dev#42");
}

fn work_cfg() -> AgentConfigRow {
    AgentConfigRow {
        id: 1,
        name: "dev".into(),
        model: String::new(),
        persona: "tester".into(),
        prompt: String::new(),
        output: String::new(),
        allowed_tools: Vec::new(),
        receive_images: false,
        thinking: "off".into(),
        ctx_limit: 128000,
        ctx_policy: "compact".into(),
        permissions: None,
        env: task_rs::ENV_EMPTY_JSON.into(),
    }
}

#[test]
fn work_prompt_carries_task_and_hint() {
    let cfg = work_cfg();
    let card = CardRow {
        id: 7,
        column_id: "todo".into(),
        project_id: Some(1),
        title: "fix the bug".into(),
        description: String::new(),
        priority: "normal".into(),
        position: 0,
        agent_name: Some("dev".into()),
        agent_state: None,
        run_status: String::new(),
        last_agent: None,
        last_run_id: None,
        assignee: None,
        cron: None,
        deadline: None,
        labels: None,
        checklist: None,
        estimate: None,
        image: None,
    };
    let prompt = work_prompt(
        &cfg,
        &card,
        "Tool results:\n- SHELL ls\n",
        &[],
        false,
        "",
        None,
    );
    assert!(prompt.contains("persona: tester"));
    assert!(prompt.contains("task:"));
    assert!(prompt.contains("fix the bug"));
    assert!(prompt.contains("Tool results:"));
    assert!(!prompt.contains("project skills:"));
    assert!(prompt.contains(backend::app::card_run::NETWORK_OFF));
}

#[test]
fn work_prompt_embeds_attached_skills() {
    let cfg = work_cfg();
    let card = CardRow {
        id: 7,
        column_id: "todo".into(),
        project_id: Some(1),
        title: "fix the bug".into(),
        description: String::new(),
        priority: "normal".into(),
        position: 0,
        agent_name: Some("dev".into()),
        agent_state: None,
        run_status: String::new(),
        last_agent: None,
        last_run_id: None,
        assignee: None,
        cron: None,
        deadline: None,
        labels: None,
        checklist: None,
        estimate: None,
        image: None,
    };
    let skills = vec![task_rs::SkillRow {
        id: 1,
        name: "susutaku-project".into(),
        body: "cargo check && cargo clippy".into(),
    }];
    let prompt = work_prompt(&cfg, &card, "", &skills, true, "", None);
    assert!(prompt.contains("project skills:"));
    assert!(prompt.contains("## susutaku-project"));
    assert!(prompt.contains(backend::app::card_run::NETWORK_ON));
    assert!(prompt.contains("cargo check && cargo clippy"));
    assert!(prompt.ends_with("cargo check && cargo clippy\n\n") || prompt.contains("clippy\n"));
}

#[test]
fn work_step_retries_malformed_tool_offer() {
    // well-formed tool call -> executed
    assert!(matches!(
        work_step("TOOL: SHELL ls".to_string()),
        WorkStep::Tool(_)
    ));
    // tool offered but malformed -> retry with repair hint, run continues
    assert!(matches!(
        work_step("TOOL: CARD_CREATE title only".to_string()),
        WorkStep::Retry
    ));
    // no tool offer -> final answer, run ends
    assert!(matches!(
        work_step("all done, tests pass".to_string()),
        WorkStep::Final(_)
    ));
}

fn plain_card(image: Option<&str>) -> CardRow {
    CardRow {
        id: 7,
        column_id: "todo".into(),
        project_id: Some(1),
        title: "fix the bug".into(),
        description: String::new(),
        priority: "normal".into(),
        position: 0,
        agent_name: Some("dev".into()),
        agent_state: None,
        run_status: String::new(),
        last_agent: None,
        last_run_id: None,
        assignee: None,
        cron: None,
        deadline: None,
        labels: None,
        checklist: None,
        estimate: None,
        image: image.map(str::to_owned),
    }
}

fn mode_image(mode: RunMode) -> Option<Option<String>> {
    match mode {
        RunMode::Text => None,
        RunMode::Work(run) => Some(run.image),
    }
}

#[test]
fn agent_with_a_shell_gets_a_sandbox_without_a_pinned_image() {
    let cfg = work_cfg();
    let auto = select_mode(true, &plain_card(None), Some(&cfg));
    assert_eq!(mode_image(auto), Some(None), "default sandbox image");
    let blank = select_mode(true, &plain_card(Some("  ")), Some(&cfg));
    assert_eq!(mode_image(blank), Some(None));
    let pinned = select_mode(true, &plain_card(Some("img:1")), Some(&cfg));
    assert_eq!(mode_image(pinned), Some(Some("img:1".to_owned())));
}

#[test]
fn github_alone_is_enough_for_a_sandbox() {
    let mut cfg = work_cfg();
    cfg.allowed_tools = vec!["search".into()];
    cfg.env = format!(r#"[{{"name":"{GITHUB_TOKEN_VAR}","value":"t","secret":true}}]"#);
    let mode = select_mode(true, &plain_card(None), Some(&cfg));
    assert_eq!(mode_image(mode), Some(None));
}

#[test]
fn agent_without_a_shell_stays_in_text_mode() {
    let mut no_tool = work_cfg();
    no_tool.allowed_tools = vec!["search".into()];
    let mut denied = work_cfg();
    denied.permissions = Some(r#"{"mode":"default","deny":["Shell"]}"#.into());
    let mut plan = work_cfg();
    plan.permissions = Some(r#"{"mode":"plan"}"#.into());
    for cfg in [&no_tool, &denied, &plan] {
        assert_eq!(
            select_mode(true, &plain_card(None), Some(cfg)),
            RunMode::Text
        );
    }
    assert_eq!(
        select_mode(false, &plain_card(None), Some(&work_cfg())),
        RunMode::Text
    );
    assert_eq!(select_mode(true, &plain_card(None), None), RunMode::Text);
}

#[test]
fn work_prompt_tells_the_agent_what_git_can_do() {
    let card = plain_card(None);
    let cfg = work_cfg();
    let mut signed_in = work_cfg();
    signed_in.env =
        format!(r#"[{{"name":"{GITHUB_TOKEN_VAR}","value":"t0ken-value","secret":true}}]"#);
    assert!(work_prompt(&signed_in, &card, "", &[], false, "", None).contains(GIT_LOCAL_HINT));
    assert!(work_prompt(&cfg, &card, "", &[], true, "", None).contains(GIT_READ_HINT));
    let full = work_prompt(&signed_in, &card, "", &[], true, "", None);
    assert!(full.contains(GIT_FULL_HINT));
    assert!(
        !full.contains("t0ken-value"),
        "the token never reaches the prompt"
    );
}

#[test]
fn work_prompt_names_the_cloned_project_repository() {
    let repo = task_rs::RepoUrl::parse("octocat/Hello-World").expect("repo");
    let card = plain_card(None);
    let prompt = work_prompt(&work_cfg(), &card, "", &[], true, "", Some(&repo));
    assert!(prompt.contains("https://github.com/octocat/Hello-World"));
    assert!(prompt.contains("ALREADY cloned in `Hello-World/`"));
}
/// Nothing ever reached the agents' GitHub account: every card ran as text
/// (no image pinned), where git and gh do not exist. An agent with GitHub
/// connected now runs its cards in its sandbox.
mod run_place {
    use backend::app::card_run::{RunPlace, run_place};
    use task_rs::AgentEnv;

    const PINNED: &str = "localhost/my-image:1";

    fn env(json: &str) -> AgentEnv {
        AgentEnv::from_stored(json)
    }

    fn github() -> AgentEnv {
        env(r#"[{"name":"GH_TOKEN","value":"x","secret":true},{"name":"GIT_AUTHOR_NAME","value":"bot"}]"#)
    }

    #[test]
    fn a_card_without_an_image_and_no_github_stays_text() {
        assert_eq!(run_place(None, &AgentEnv::default()), RunPlace::Text);
        assert_eq!(run_place(Some("  "), &env(r#"[{"name":"OTHER","value":"1"}]"#)), RunPlace::Text);
    }

    #[test]
    fn an_agent_with_github_runs_in_its_own_sandbox_image() {
        assert_eq!(run_place(None, &github()), RunPlace::Sandbox { image: None });
    }

    #[test]
    fn a_pinned_image_always_wins() {
        let want = RunPlace::Sandbox { image: Some(PINNED.to_owned()) };
        assert_eq!(run_place(Some(PINNED), &AgentEnv::default()), want);
        assert_eq!(run_place(Some(PINNED), &github()), want);
    }
}

#[test]
fn prose_ends_the_run_once_the_agent_has_acted() {
    use backend::app::card_run::is_final_answer;
    assert!(is_final_answer("The newest commit is 7fd1a60.", true));
    assert!(!is_final_answer("I would clone the repository.", false), "nothing was done yet");
    assert!(!is_final_answer("Now I will add the file:", true), "announces the next step");
    assert!(!is_final_answer("  ", true));
}
