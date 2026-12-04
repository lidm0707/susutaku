#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! The MEMORY tool: parsing (TOOL line + XML block), the permission gate
//! mapping (own → `Memory`, share → `MemoryShare`) and the prompt offer.

use backend::domain::valueobject::{MemName, MemScope};
use backend::domain::{PermissionGate, Prompt, ToolCall, ToolKind, ToolSet};
use task_rs::{Decision, PermTool, Permissions, PermissionsDoc};

fn memory(scope: MemScope, name: &str, text: &str) -> ToolCall {
    ToolCall::Memory {
        scope,
        name: MemName::parse(name).unwrap(),
        text: text.to_owned(),
    }
}

#[test]
fn tool_line_parses_scope_name_and_text() {
    assert_eq!(
        ToolCall::parse("TOOL: MEMORY share build | run cargo check first"),
        Some(memory(MemScope::Share, "build", "run cargo check first"))
    );
    assert_eq!(
        ToolCall::parse("ok. TOOL: memory OWN todo|fix the test"),
        Some(memory(MemScope::Own, "todo", "fix the test"))
    );
}

#[test]
fn xml_block_carries_multi_line_markdown() {
    let reply = "<invoke name=\"memory\"><parameter name=\"scope\">share</parameter>\
<parameter name=\"name\">deploy</parameter>\
<parameter name=\"text\"># Deploy\n- make deploy\n- check health</parameter></invoke>";
    assert_eq!(
        ToolCall::parse(reply),
        Some(memory(MemScope::Share, "deploy", "# Deploy\n- make deploy\n- check health"))
    );
}

#[test]
fn bad_memory_calls_do_not_parse() {
    for reply in [
        "TOOL: MEMORY global build | x",   // unknown scope
        "TOOL: MEMORY share ../etc | x",   // path in the name
        "TOOL: MEMORY share build |   ",   // empty body
        "TOOL: MEMORY share build",        // no body at all
    ] {
        assert_eq!(ToolCall::parse(reply), None, "{reply:?} should not parse");
    }
}

#[test]
fn gate_maps_each_scope_to_its_own_rule_tool() {
    let (tool, subject) = PermissionGate::request(&memory(MemScope::Own, "todo", "x"));
    assert_eq!((tool, subject.as_str()), (PermTool::Memory, "todo"));
    let (tool, subject) = PermissionGate::request(&memory(MemScope::Share, "build", "x"));
    assert_eq!((tool, subject.as_str()), (PermTool::MemoryShare, "build"));
    assert_eq!(PermissionGate::tool_kind(PermTool::MemoryShare), ToolKind::Memory);

    let accept = Permissions::from_doc(&PermissionsDoc {
        mode: "acceptEdits".into(),
        allow: Vec::new(),
        ask: Vec::new(),
        deny: Vec::new(),
    })
    .unwrap();
    let own = PermissionGate::check(&accept, &memory(MemScope::Own, "todo", "x"), true);
    assert_eq!(own.decision, Decision::Allow);
    let share = PermissionGate::check(&accept, &memory(MemScope::Share, "build", "x"), true);
    assert_eq!(share.decision, Decision::Ask);
}

#[test]
fn prompt_offers_memory_only_when_the_agent_has_it() {
    let mut tools = ToolSet::default();
    let without = Prompt::build("hi", "", true, false, &tools);
    assert!(!without.contains("name=\\\"memory\\\"") && !without.contains("<invoke name=\"memory\""));
    tools.grant(ToolKind::Memory);
    let with = Prompt::build("hi", "", true, false, &tools);
    assert!(with.contains("<invoke name=\"memory\""));
    assert!(with.contains("mem_share"));
}
