//! The card work loop keeps going by itself: legs of `CARD_TOOL_ROUNDS`
//! rounds with a checkpoint between them, and a guard against a model that
//! repeats one call forever.

use backend::app::card_run::{
    CARD_LEGS_MAX, CARD_ROUNDS_TOTAL, CARD_TOOL_ROUNDS, CHECKPOINT_LABEL, REPEAT_MAX, REPEAT_WARN,
    RepeatGuard, RepeatVerdict, RoundKind, checkpoint_block,
};

const CALL: &str = "SHELL gh run view 7";
const OUT_PENDING: &str = "status: in_progress";
const OUT_DONE: &str = "status: completed";
const NOTE: &str = "DONE: cloned repo. LEFT: open PR. NEXT: gh pr create";

#[test]
fn checkpoint_falls_between_legs_only() {
    assert_eq!(RoundKind::of(0), RoundKind::Work);
    assert_eq!(RoundKind::of(CARD_TOOL_ROUNDS - 1), RoundKind::Work);
    assert_eq!(RoundKind::of(CARD_TOOL_ROUNDS), RoundKind::Checkpoint);
    assert_eq!(RoundKind::of(CARD_TOOL_ROUNDS + 1), RoundKind::Work);
    let checkpoints = (0..CARD_ROUNDS_TOTAL)
        .filter(|r| RoundKind::of(*r) == RoundKind::Checkpoint)
        .count();
    assert_eq!(checkpoints, CARD_LEGS_MAX - 1);
}

#[test]
fn repeat_guard_warns_once_then_calls_it_stuck() {
    let mut guard = RepeatGuard::default();
    let verdicts: Vec<RepeatVerdict> = (0..REPEAT_MAX)
        .map(|_| guard.observe(CALL, OUT_PENDING))
        .collect();
    let warns = verdicts.iter().filter(|v| **v == RepeatVerdict::Warn).count();
    assert_eq!(warns, 1);
    assert_eq!(verdicts[REPEAT_WARN - 1], RepeatVerdict::Warn);
    assert_eq!(verdicts[REPEAT_MAX - 1], RepeatVerdict::Stuck);
    assert!(!verdicts[..REPEAT_MAX - 1].contains(&RepeatVerdict::Stuck));
}

#[test]
fn repeat_guard_resets_when_the_result_changes() {
    let mut guard = RepeatGuard::default();
    for _ in 0..REPEAT_MAX - 1 {
        guard.observe(CALL, OUT_PENDING);
    }
    // Polling that finally moves on is progress, not a loop.
    assert_eq!(guard.observe(CALL, OUT_DONE), RepeatVerdict::Fine);
    assert_eq!(guard.observe(CALL, OUT_PENDING), RepeatVerdict::Fine);
}

#[test]
fn checkpoint_block_is_empty_until_a_note_exists() {
    assert!(checkpoint_block("").is_empty());
    assert!(checkpoint_block("  \n").is_empty());
    let block = checkpoint_block(NOTE);
    assert!(block.starts_with(CHECKPOINT_LABEL));
    assert!(block.contains(NOTE));
}
