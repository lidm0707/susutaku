//! Script routines: the script fields survive the store, and a script run
//! without a sandbox manager is recorded as a failed run (never an agent run).

use std::sync::Arc;

use backend::app::routine_run::{self, NOTE_NO_SANDBOX, RoutineRunStatus, RoutineRunners};
use backend::app::task::TaskApp;
use backend::infra::postgres::Store;
use backend::port::outbound::{
    MockAgentConfigRepo, MockCardRepo, MockCommentRepo, MockProjectRepo, MockResourceRepo,
    MockSkillRepo, MockWorkspaceRepo,
};
use task_rs::{RoutineDraft, RoutineKind, ScriptLang};

const SCRIPT: &str = "fn main() { println!(\"hello from rust\"); }";
const IMAGE: &str = "localhost/custom:latest";

fn app(store: Arc<Store>) -> TaskApp {
    TaskApp::new(
        store,
        Arc::new(MockCardRepo::new()),
        Arc::new(MockCommentRepo::new()),
        Arc::new(MockResourceRepo::new()),
        Arc::new(MockAgentConfigRepo::new()),
        Arc::new(MockSkillRepo::new()),
        Arc::new(MockWorkspaceRepo::new()),
        Arc::new(MockProjectRepo::new()),
    )
}

#[tokio::test]
async fn script_routine_is_stored_and_fails_without_a_sandbox() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("connect"));
    let draft = RoutineDraft {
        name: "rust script".into(),
        cron: "0 0 1 1 *".into(),
        enabled: false,
        kind: RoutineKind::Script,
        script: SCRIPT.into(),
        image: IMAGE.into(),
        network: true,
        ..Default::default()
    };
    let id = store.add_routine(&draft).await.expect("add");
    let row = store.get_routine(id).await.expect("get").expect("row");
    assert_eq!(row.kind, RoutineKind::Script);
    assert_eq!(row.script_lang, ScriptLang::Rust);
    assert_eq!(row.script, SCRIPT);
    assert_eq!(row.image, IMAGE);
    assert!(row.network);

    // An update can switch the language and kind.
    let changed = RoutineDraft {
        kind: RoutineKind::ScriptAgent,
        script_lang: ScriptLang::Bash,
        ..RoutineDraft::from(&row)
    };
    store.update_routine(id, &changed).await.expect("update");
    let row = store.get_routine(id).await.expect("get").expect("row");
    assert_eq!(row.kind, RoutineKind::ScriptAgent);
    assert_eq!(row.script_lang, ScriptLang::Bash);

    // Script kind with no sandbox manager wired: a failed run is recorded.
    store
        .update_routine(
            id,
            &RoutineDraft {
                kind: RoutineKind::Script,
                ..changed
            },
        )
        .await
        .expect("back to script");
    let row = store.get_routine(id).await.expect("get").expect("row");
    let app = app(Arc::clone(&store));
    let (run, stored) =
        routine_run::run_routine_manual(&app, &store, RoutineRunners::default(), &row, None)
            .await
            .expect("run");
    assert_eq!(run.status, RoutineRunStatus::Failed);
    assert_eq!(run.output, NOTE_NO_SANDBOX);
    let stored = stored.expect("a finished run is recorded");
    assert!(!stored.ok);
    assert_eq!(stored.output, NOTE_NO_SANDBOX);

    store.remove_routine(id).await.expect("cleanup");
}

const FAILING_SCRIPT: &str = "fn main() { println!(\"before exit\"); std::process::exit(3); }";
const BASH_SCRIPT: &str = "echo \"bash says $((40 + 2))\"";
const RUST_STDOUT: &str = "hello from rust";

/// Real sandbox: needs podman + the default sandbox image
/// (`cargo test -p backend --test routine_script_test -- --ignored`).
#[tokio::test]
#[ignore = "needs podman and the sandbox image"]
async fn scripts_run_in_the_podman_sandbox() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("connect"));
    let app = app(Arc::clone(&store));
    let wt = backend::app::card_run::WorkTree::new(manager_rs::manager::Manager::new());
    let runners = RoutineRunners {
        wt: Some(&wt),
        ..Default::default()
    };
    let cases = [
        (ScriptLang::Rust, SCRIPT, true, RUST_STDOUT),
        (ScriptLang::Rust, FAILING_SCRIPT, false, "before exit"),
        (ScriptLang::Rust, "fn main() { nope }", false, "error"),
        (ScriptLang::Bash, BASH_SCRIPT, true, "bash says 42"),
    ];
    for (script_lang, script, ok, expect) in cases {
        let draft = RoutineDraft {
            name: "sandbox script".into(),
            cron: "0 0 1 1 *".into(),
            enabled: false,
            kind: RoutineKind::Script,
            script: script.into(),
            script_lang,
            ..Default::default()
        };
        let id = store.add_routine(&draft).await.expect("add");
        let row = store.get_routine(id).await.expect("get").expect("row");
        let (run, stored) = routine_run::run_routine_manual(&app, &store, runners, &row, None)
            .await
            .expect("run");
        let stored = stored.expect("a finished run is recorded");
        store.remove_routine(id).await.expect("cleanup");
        assert_eq!(stored.ok, ok, "{script}: {}", run.output);
        assert!(run.output.contains(expect), "{script}: {}", run.output);
    }
}
