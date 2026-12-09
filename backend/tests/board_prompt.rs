//! The board tool instructions must teach the agent to resolve existing
//! cards via BOARD_LIST before modifying routines or agents — otherwise it
//! invents new cards when asked to change an existing card's schedule.

use backend::domain::service::prompt::BOARD_TOOL_INSTRUCTION;

#[test]
fn board_instruction_covers_modify_existing_card_flow() {
    assert!(BOARD_TOOL_INSTRUCTION.contains("BOARD_LIST"));
    assert!(BOARD_TOOL_INSTRUCTION.contains("do NOT create anything"));
    assert!(BOARD_TOOL_INSTRUCTION.contains("ROUTINE_CREATE"));
    // routines are separate: no card-built routine tools any more
    assert!(!BOARD_TOOL_INSTRUCTION.contains("CARD_ROUTINE"));
}

/// Routines are checked, run and edited with their own tools: without them
/// the agent made a card to "test" a routine and ran the card instead.
#[test]
fn board_instruction_keeps_routine_work_off_cards() {
    for tool in ["ROUTINE_SHOW", "ROUTINE_RUN", "ROUTINE_EDIT"] {
        assert!(BOARD_TOOL_INSTRUCTION.contains(tool), "{tool}");
    }
    assert!(BOARD_TOOL_INSTRUCTION.contains("NEVER create or run a card to test"));
}
