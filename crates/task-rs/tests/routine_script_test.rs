//! Script routines: kind + language names, what each kind runs, the
//! command a language runs with, and draft validation.

use task_rs::{
    ROUTINE_SCRIPT_MAX_BYTES, RoutineDraft, RoutineKind, SCRIPT_RUST_BIN, ScriptLang,
    validate_routine_script,
};

#[test]
fn kind_names_round_trip_and_unknown_is_agent() {
    for kind in RoutineKind::ALL {
        assert_eq!(RoutineKind::parse(kind.as_str()), kind);
    }
    assert_eq!(RoutineKind::parse("???"), RoutineKind::Agent);
    assert_eq!(RoutineKind::default(), RoutineKind::Agent);
}

#[test]
fn each_kind_knows_what_it_runs() {
    assert!(!RoutineKind::Agent.runs_script() && RoutineKind::Agent.runs_agent());
    assert!(RoutineKind::Script.runs_script() && !RoutineKind::Script.runs_agent());
    assert!(RoutineKind::ScriptAgent.runs_script() && RoutineKind::ScriptAgent.runs_agent());
}

#[test]
fn rust_is_the_default_language() {
    assert_eq!(ScriptLang::default(), ScriptLang::Rust);
    assert_eq!(ScriptLang::parse("python"), ScriptLang::Rust);
    for lang in ScriptLang::ALL {
        assert_eq!(ScriptLang::parse(lang.as_str()), lang);
    }
}

#[test]
fn rust_script_compiles_then_runs_bash_script_is_run_by_bash() {
    let rust = ScriptLang::Rust.command();
    assert!(rust.starts_with("rustc "));
    assert!(rust.contains(ScriptLang::Rust.file_name()));
    // the binary only runs when the compile succeeded
    assert!(rust.contains(&format!("&& ./{SCRIPT_RUST_BIN}")));
    assert_eq!(ScriptLang::Bash.command(), "bash ./routine_script.sh 2>&1");
}

#[test]
fn script_kinds_need_a_script_within_the_size_cap() {
    assert!(validate_routine_script(RoutineKind::Agent, "").is_ok());
    assert!(validate_routine_script(RoutineKind::Script, "  \n").is_err());
    assert!(validate_routine_script(RoutineKind::ScriptAgent, "").is_err());
    assert!(validate_routine_script(RoutineKind::Script, "fn main() {}").is_ok());
    let huge = "x".repeat(ROUTINE_SCRIPT_MAX_BYTES + 1);
    assert!(validate_routine_script(RoutineKind::Script, &huge).is_err());
}

#[test]
fn request_without_script_fields_is_an_agent_routine() {
    let draft: RoutineDraft = serde_json::from_str(
        r#"{"name":"n","cron":"* * * * *","agent":"","instruction":"i",
            "enabled":true,"discord_notify":false,"discord_mention":""}"#,
    )
    .expect("draft");
    assert_eq!(draft.kind, RoutineKind::Agent);
    assert_eq!(draft.script_lang, ScriptLang::Rust);
    assert!(draft.script.is_empty() && !draft.network);
}

#[test]
fn script_is_written_through_a_quoted_heredoc_then_run() {
    let script = "fn main() { println!(\"$HOME\"); }";
    let cmd = ScriptLang::Rust.write_and_run(script);
    let end = task_rs::SCRIPT_HEREDOC_END;
    // quoted delimiter: the shell expands nothing inside the script
    assert!(cmd.starts_with(&format!("cat > routine_script.rs <<'{end}'\n{script}\n{end}\n")));
    assert!(cmd.ends_with(&ScriptLang::Rust.command()));
    // a script that would close the heredoc early is refused on save
    let breaking = format!("echo a\n{end}\nrm -rf x");
    assert!(validate_routine_script(RoutineKind::Script, &breaking).is_err());
}
