#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! The permission gate: hard denies no rule can lift, the policy verdict for
//! each tool call, and which tools are offered to the model.

use backend::domain::service::permission::{
    NOTE_NEEDS_APPROVAL, NOTE_SKIPPED, REASON_PATH_ESCAPE, REASON_SCHEME, REASON_SSRF,
};
use backend::domain::{PermissionGate, ToolCall, ToolKind, ToolSet};
use task_rs::{Decision, Permissions, PermissionsDoc};

fn policy(mode: &str, allow: &[&str], deny: &[&str]) -> Permissions {
    Permissions::from_doc(&PermissionsDoc {
        mode: mode.into(),
        allow: allow.iter().map(|s| s.to_string()).collect(),
        ask: Vec::new(),
        deny: deny.iter().map(|s| s.to_string()).collect(),
    })
    .unwrap()
}

fn bypass() -> Permissions {
    policy("bypassPermissions", &[], &[])
}

#[test]
fn internal_fetch_is_denied_even_in_bypass_mode() {
    for url in [
        "http://localhost:8991/api/auth/users",
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.5/",
        "http://user@127.0.0.1/",
        "http://postgres:5432/",
    ] {
        let v = PermissionGate::check(&bypass(), &ToolCall::Fetch(url.into()), false);
        assert_eq!(v.decision, Decision::Deny, "{url}");
        assert_eq!(v.reason, REASON_SSRF, "{url}");
    }
    let v = PermissionGate::check(
        &bypass(),
        &ToolCall::Fetch("file:///etc/passwd".into()),
        false,
    );
    assert_eq!(v.reason, REASON_SCHEME);
}

#[test]
fn auto_mode_cannot_lift_a_hard_deny() {
    let auto = policy("auto", &[], &[]);
    let fetch = |url: &str| PermissionGate::check(&auto, &ToolCall::Fetch(url.into()), true);
    assert_eq!(fetch("http://127.0.0.1:8991/").reason, REASON_SSRF);
    assert_eq!(fetch("https://docs.rs/serde").decision, Decision::Allow);
}

#[test]
fn a_skipped_call_tells_the_model_to_go_on() {
    let p = policy("autoSkip", &[], &[]);
    let call = ToolCall::Shell("git push --force".into());
    let v = PermissionGate::check(&p, &call, true);
    assert_eq!(v.decision, Decision::Deny);
    assert!(PermissionGate::note(&v).starts_with(NOTE_SKIPPED));
}

#[test]
fn coding_outside_the_work_tree_is_denied_even_when_allowed() {
    let p = policy("default", &["Coding"], &[]);
    for path in ["/etc/cron.d/x", "../escape.sh", "src/../../x"] {
        let call = ToolCall::Coding {
            path: path.into(),
            code: String::new(),
        };
        let v = PermissionGate::check(&p, &call, false);
        assert_eq!(v.decision, Decision::Deny, "{path}");
        assert_eq!(v.reason, REASON_PATH_ESCAPE);
    }
    let ok = ToolCall::Coding {
        path: "src/main.rs".into(),
        code: String::new(),
    };
    assert_eq!(
        PermissionGate::check(&p, &ok, false).decision,
        Decision::Allow
    );
}

#[test]
fn public_fetch_follows_the_policy() {
    let p = policy("default", &["Fetch(domain:docs.rs)"], &[]);
    let docs = ToolCall::Fetch("https://docs.rs/serde".into());
    let other = ToolCall::Fetch("https://example.com/".into());
    assert_eq!(
        PermissionGate::check(&p, &docs, false).decision,
        Decision::Allow
    );
    assert_eq!(
        PermissionGate::check(&p, &other, false).decision,
        Decision::Ask
    );
}

#[test]
fn board_ops_map_to_board_card_and_routine_rules() {
    let p = policy("default", &["Card(CARD_CREATE)"], &["Routine"]);
    assert!(PermissionGate::allows(&p, &ToolCall::BoardList, false));
    let create = ToolCall::CardCreate {
        project_id: 1,
        title: "t".into(),
        description: None,
    };
    assert!(PermissionGate::allows(&p, &create, false));
    assert!(!PermissionGate::allows(
        &p,
        &ToolCall::CardRun { card_id: 1 },
        false
    ));
    let sched = ToolCall::RoutineCreate {
        cron: "0 * * * *".into(),
        agent: "default".into(),
        name: "n".into(),
        instruction: "i".into(),
    };
    assert_eq!(
        PermissionGate::check(&p, &sched, false).decision,
        Decision::Deny
    );
}

#[test]
fn unattended_runs_never_get_bypass() {
    let shell = ToolCall::Shell("ls".into());
    assert!(PermissionGate::allows(&bypass(), &shell, false));
    assert!(!PermissionGate::allows(&bypass(), &shell, true));
}

#[test]
fn refusal_note_tells_the_model_what_happened() {
    let v = PermissionGate::check(&Permissions::default(), &ToolCall::Shell("ls".into()), true);
    let note = PermissionGate::note(&v);
    assert!(note.starts_with(NOTE_NEEDS_APPROVAL), "{note}");
    assert!(note.contains("mode:default"), "{note}");
}

#[test]
fn offered_tools_drop_fully_denied_and_plan_blocked_kinds() {
    let p = policy("default", &[], &["Shell"]);
    let offered = PermissionGate::offered(&ToolSet::all(), &p);
    assert!(!offered.allows(ToolKind::Shell));
    assert!(offered.allows(ToolKind::Fetch));

    let plan = policy("plan", &[], &[]);
    let offered = PermissionGate::offered(&ToolSet::all(), &plan);
    assert!(offered.allows(ToolKind::Search));
    assert!(!offered.allows(ToolKind::Coding));

    // the agent's own tool list still limits what is offered
    let only_search = ToolSet::from_names(&["search".to_string()]).unwrap();
    let offered = PermissionGate::offered(&only_search, &Permissions::default());
    assert!(!offered.allows(ToolKind::Fetch));
}

#[test]
fn check_raw_and_why_explain_a_bare_probe() {
    use task_rs::PermTool;
    let p = policy("default", &["Shell(cargo *)"], &["Shell(rm *)"]);
    let v = PermissionGate::check_raw(&p, PermTool::Shell, "cargo test", false);
    assert_eq!(v.decision, Decision::Allow);
    assert_eq!(
        PermissionGate::why(&v, PermTool::Shell),
        "Allowed by the rule Shell(cargo *)."
    );
    let v = PermissionGate::check_raw(&p, PermTool::Fetch, "http://localhost/", false);
    assert_eq!(v.decision, Decision::Deny);
    assert!(PermissionGate::why(&v, PermTool::Fetch).contains("internal"));
    let pending = PermissionGate::pending(
        &ToolCall::Shell("ls".into()),
        &PermissionGate::check(&p, &ToolCall::Shell("ls".into()), false),
        Some("dev"),
    );
    assert!(
        pending.why.contains("No rule allows Shell"),
        "{}",
        pending.why
    );
}
