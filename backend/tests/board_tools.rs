#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

use async_trait::async_trait;
use backend::domain::{BareBoard, BoardOp, BoardRequest, BoardResult, ToolCall, ToolKind, ToolSet};
use backend::port::outbound::BoardOps;

#[test]
fn malformed_tool_line_is_still_an_offer() {
    // the screenshot bug: a non-numeric project id must not dead-end silently
    let line = "TOOL: CARD_CREATE project Sandbox quick echo test | echo hello";
    assert!(ToolCall::offers(line));
    assert_eq!(ToolCall::parse(line), None);
    assert!(ToolCall::offers("blah\nTOOL: BOARD_LIST"));
    assert!(ToolCall::offers("</think>TOOL: CARD_RUN"));
    assert!(!ToolCall::offers("just an answer, no tool"));
    assert!(!ToolCall::offers("<think>TOOL: SEARCH x</think>done"));
}

#[test]
fn routine_agent_parses_line_and_xml() {
    let want = Some(ToolCall::RoutineAgent {
        routine_id: 5,
        agent: "boss".into(),
    });
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_AGENT 5 boss"), want);
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"routine_agent\"><parameter name=\"routine_id\">5</parameter><parameter name=\"agent\">boss</parameter></invoke>"
        ),
        want
    );
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_AGENT 5"), None);
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_AGENT x boss"), None);
}

#[test]
fn board_tool_permissions_are_per_kind() {
    // each board-family name grants only its own kind
    let set = ToolSet::from_names(&["board".to_string()]).unwrap();
    assert!(set.allows(ToolKind::Board));
    assert!(!set.allows(ToolKind::Card));
    assert!(!set.allows(ToolKind::Routine));

    let set = ToolSet::from_names(&["card".to_string(), "routine".to_string()]).unwrap();
    assert!(!set.allows(ToolKind::Board));
    assert!(set.allows(ToolKind::Card));
    assert!(set.allows(ToolKind::Routine));
    assert!(set.any_board());

    let set = ToolSet::from_names(&["search".to_string()]).unwrap();
    assert!(!set.any_board());
    assert!(ToolSet::from_names(&["task".to_string()]).is_err());
}

#[test]
fn legacy_pipeline_tool_name_is_ignored() {
    let set = ToolSet::from_names(&["card".to_string(), "pipeline".to_string()]).unwrap();
    assert!(set.allows(ToolKind::Card));
    assert!(!set.allows(ToolKind::Routine));
}

#[test]
fn parses_board_tool_calls() {
    assert_eq!(
        ToolCall::parse("TOOL: BOARD_LIST"),
        Some(ToolCall::BoardList)
    );
    assert_eq!(
        ToolCall::parse("TOOL: CARD_CREATE 3 run backups"),
        Some(ToolCall::CardCreate {
            project_id: 3,
            title: "run backups".into(),
            description: None
        })
    );
    assert_eq!(
        ToolCall::parse(
            "TOOL: CARD_CREATE 3 quota research | YouTube: 10k units/day; TikTok ~1k/day"
        ),
        Some(ToolCall::CardCreate {
            project_id: 3,
            title: "quota research".into(),
            description: Some("YouTube: 10k units/day; TikTok ~1k/day".into())
        })
    );
    assert_eq!(
        ToolCall::parse("TOOL: CARD_AGENT 7 nightly"),
        Some(ToolCall::CardAgent {
            card_id: 7,
            agent: "nightly".into()
        })
    );
    assert_eq!(ToolCall::parse("TOOL: CARD_AGENT 7"), None);
    assert_eq!(ToolCall::parse("TOOL: CARD_AGENT 7  "), None);
    assert_eq!(
        ToolCall::parse("TOOL: CARD_IMAGE 7 debian-slim"),
        Some(ToolCall::CardImage {
            card_id: 7,
            image: Some("debian-slim".into())
        })
    );
    assert_eq!(
        ToolCall::parse("TOOL: CARD_IMAGE 7 clear"),
        Some(ToolCall::CardImage {
            card_id: 7,
            image: None
        })
    );
    assert_eq!(
        ToolCall::parse("TOOL: ROUTINE_CRON 7 0 */5 * * *"),
        Some(ToolCall::RoutineCron {
            routine_id: 7,
            cron: "0 */5 * * *".into()
        })
    );

    assert_eq!(
        ToolCall::parse("TOOL: CARD_FIND quota research"),
        Some(ToolCall::CardFind {
            query: "quota research".into()
        })
    );
    assert_eq!(ToolCall::parse("TOOL: CARD_FIND"), None);
    assert_eq!(
        ToolCall::parse("TOOL: CARD_RUN 7"),
        Some(ToolCall::CardRun { card_id: 7 })
    );
    assert_eq!(
        ToolCall::parse("TOOL: ROUTINE_DELETE 7"),
        Some(ToolCall::RoutineDelete { routine_id: 7 })
    );
    assert_eq!(ToolCall::parse("TOOL: CARD_RUN"), None);
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_DELETE x"), None);
    // card-built routines are gone: routines are never made from a card
    assert_eq!(ToolCall::parse("TOOL: CARD_ROUTINE 7 0 */5 * * *"), None);
    assert_eq!(ToolCall::parse("TOOL: CARD_ROUTINE_CLEAR 7"), None);
    assert_eq!(ToolCall::parse("TOOL: PIPELINE_CREATE nightly"), None);
    assert_eq!(ToolCall::parse("TOOL: CARD_LINK 7 2"), None);
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"card_run\"><parameter name=\"card_id\">6</parameter></invoke>"
        ),
        Some(ToolCall::CardRun { card_id: 6 })
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"card_agent\"><parameter name=\"card_id\">6</parameter><parameter name=\"agent\">nightly</parameter></invoke>"
        ),
        Some(ToolCall::CardAgent {
            card_id: 6,
            agent: "nightly".into()
        })
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"card_image\"><parameter name=\"card_id\">6</parameter><parameter name=\"image\">debian-slim</parameter></invoke>"
        ),
        Some(ToolCall::CardImage {
            card_id: 6,
            image: Some("debian-slim".into())
        })
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"routine_delete\"><parameter name=\"routine_id\">6</parameter></invoke>"
        ),
        Some(ToolCall::RoutineDelete { routine_id: 6 })
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"find_card\"><parameter name=\"query\">quota</parameter></invoke>"
        ),
        Some(ToolCall::CardFind {
            query: "quota".into()
        })
    );
}

#[test]
fn malformed_board_tool_call_is_none() {
    assert_eq!(ToolCall::parse("TOOL: CARD_CREATE oops no number"), None);
    assert_eq!(ToolCall::parse("TOOL: CARD_CREATE 3"), None);
    assert_eq!(ToolCall::parse("TOOL: CARD_CREATE 3  | desc"), None);
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_CRON 7"), None);
    // cron needs all five fields before the agent and name
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_CREATE 0 9 * * boss news"), None);
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_CREATE 0 9 * * * boss"), None);
}

#[test]
fn routine_create_parses_line_and_xml() {
    assert_eq!(
        ToolCall::parse("TOOL: ROUTINE_CREATE 0 */5 * * * researcher rust news | summarize rust news"),
        Some(ToolCall::RoutineCreate {
            cron: "0 */5 * * *".into(),
            agent: "researcher".into(),
            name: "rust news".into(),
            instruction: "summarize rust news".into(),
        })
    );
    // no instruction: the name is the instruction
    assert_eq!(
        ToolCall::parse("TOOL: ROUTINE_CREATE 0 9 * * 1 default weekly report"),
        Some(ToolCall::RoutineCreate {
            cron: "0 9 * * 1".into(),
            agent: "default".into(),
            name: "weekly report".into(),
            instruction: "weekly report".into(),
        })
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"routine_create\"><parameter name=\"cron\">0 * * * *</parameter><parameter name=\"agent\">boss</parameter><parameter name=\"name\">ping</parameter><parameter name=\"instruction\">say hi</parameter></invoke>"
        ),
        Some(ToolCall::RoutineCreate {
            cron: "0 * * * *".into(),
            agent: "boss".into(),
            name: "ping".into(),
            instruction: "say hi".into(),
        })
    );
}

#[test]
fn parses_xml_invoke_fallback() {
    let xml = "<invoke name=\"routine_cron\">\n<parameter name=\"routine_id\">6</parameter>\n<parameter name=\"cron\">0 * * * *</parameter>\n</invoke>";
    assert_eq!(
        ToolCall::parse(xml),
        Some(ToolCall::RoutineCron {
            routine_id: 6,
            cron: "0 * * * *".into()
        })
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"search\"><parameter name=\"query\">mlx rust</parameter></invoke>"
        ),
        Some(ToolCall::Search("mlx rust".into()))
    );
    assert_eq!(
        ToolCall::parse("<invoke name=\"board_list\"></invoke>"),
        Some(ToolCall::BoardList)
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"pipeline_create\"><parameter name=\"name\">nightly</parameter></invoke>"
        ),
        None
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"create_card\"><parameter name=\"project_id\">1</parameter><parameter name=\"name\">dancing with my code new content</parameter></invoke>"
        ),
        Some(ToolCall::CardCreate {
            project_id: 1,
            title: "dancing with my code new content".into(),
            description: None
        })
    );
    assert_eq!(
        ToolCall::parse("<invoke name=\"routine_cron\"></invoke>"),
        None
    );
}

struct FakeBoard;

#[async_trait]
impl BoardOps for FakeBoard {
    async fn exec(&self, req: BoardRequest) -> BoardResult {
        if req.token.is_none() {
            return Err("forbidden: editor role required".into());
        }
        match req.op {
            BoardOp::AssignAgent { card_id, agent } => {
                Ok(format!("agent {agent} assigned to card {card_id}"))
            }
            _ => Ok("ok".into()),
        }
    }

    async fn card_context(&self, _card_id: i64) -> Option<String> {
        None
    }
}

#[tokio::test]
async fn board_port_denies_missing_token() {
    let board = FakeBoard;
    let out = board
        .exec(BoardRequest {
            token: None,
            op: BoardOp::Summary,
            thread_id: None,
        })
        .await;
    assert!(out.is_err());
}

#[tokio::test]
async fn board_port_executes_with_token() {
    let board = FakeBoard;
    let out = board
        .exec(BoardRequest {
            token: Some("tok".into()),
            op: BoardOp::AssignAgent {
                card_id: 3,
                agent: "nightly".into(),
            },
            thread_id: None,
        })
        .await;
    assert_eq!(out.unwrap(), "agent nightly assigned to card 3");
}

/// Routines get their own show / run / edit tools so an agent never has to
/// fake them with a card.
#[test]
fn routine_show_run_edit_parse_line_and_xml() {
    assert_eq!(
        ToolCall::parse("TOOL: ROUTINE_SHOW 26"),
        Some(ToolCall::RoutineShow { routine_id: 26 })
    );
    assert_eq!(
        ToolCall::parse("TOOL: ROUTINE_RUN 26"),
        Some(ToolCall::RoutineRun { routine_id: 26 })
    );
    let edit = Some(ToolCall::RoutineEdit {
        routine_id: 26,
        instruction: "fetch TH and US trends | two sections".to_string(),
    });
    assert_eq!(
        ToolCall::parse("TOOL: ROUTINE_EDIT 26 | fetch TH and US trends | two sections"),
        edit
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"routine_edit\"><parameter name=\"routine_id\">26</parameter><parameter name=\"instruction\">fetch TH and US trends | two sections</parameter></invoke>"
        ),
        edit
    );
    assert_eq!(
        ToolCall::parse(
            "<invoke name=\"routine_run\"><parameter name=\"routine_id\">26</parameter></invoke>"
        ),
        Some(ToolCall::RoutineRun { routine_id: 26 })
    );
    // a missing id or an empty instruction is not a call
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_RUN digest"), None);
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_SHOW"), None);
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_EDIT 26 |  "), None);
    assert_eq!(ToolCall::parse("TOOL: ROUTINE_EDIT 26 new text"), None);
}

fn bare(reply: &str) -> Option<BareBoard> {
    ToolCall::bare_board(reply)
}

fn runs(call: ToolCall, more: bool) -> Option<BareBoard> {
    Some(BareBoard::Call { call, more })
}

#[test]
fn board_calls_without_the_marker() {
    let run = || ToolCall::CardRun { card_id: 7 };
    assert_eq!(bare("Now:\n\nCARD_RUN 7"), runs(run(), false));
    assert_eq!(bare("**CARD_RUN 7**"), runs(run(), false));
    assert_eq!(bare("```\nCARD_RUN 7\n```"), runs(run(), false));
    assert_eq!(bare("BOARD_LIST\n\nCARD_RUN 7"), runs(ToolCall::BoardList, true));
    // prose about a command, and what the strict parser already handles
    assert_eq!(bare("BOARD_LIST shows no such card."), None);
    assert_eq!(bare("Use CARD_RUN 7"), None);
    assert_eq!(bare("CARD_RUN 7\nstarts the card again."), None);
    assert_eq!(bare("card_run 7"), None);
    assert_eq!(bare("SHELL ls"), None);
    assert_eq!(bare("TOOL: CARD_RUN 7"), None);
    assert_eq!(bare("<think>CARD_RUN 7</think>Done."), None);
    // a call that would otherwise be lost silently
    assert_eq!(bare("CARD_CREATE Snake | goal"), Some(BareBoard::Unreadable));
    assert_eq!(
        bare("CARD_CREATE 1 Snake | goal:\n1) build\n2) push"),
        Some(BareBoard::Unreadable)
    );
}
