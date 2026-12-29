#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

use task_rs::{CardLoop, LoopScoreRow, LoopStep, LoopType, LoopTypeDraft, clean_refs, read_score};

fn card_loop(scored: i32) -> CardLoop {
    CardLoop {
        kind: LoopType {
            id: 1,
            name: "docs".into(),
            criteria: "has an example".into(),
            pass_score: 80,
            max_rounds: 3,
            judge: None,
            refs: vec!["docs/style.md".into()],
        },
        refs: vec!["https://x.dev/spec".into()],
        scored,
    }
}

fn draft() -> LoopTypeDraft {
    LoopTypeDraft {
        name: " docs ".into(),
        criteria: "clear".into(),
        pass_score: 80,
        max_rounds: 3,
        judge: Some("  ".into()),
        refs: vec![" a.md ".into(), "".into()],
    }
}

#[test]
fn score_is_read_from_the_last_score_line() {
    let s = read_score("no example: add one\nSCORE: 72").unwrap();
    assert_eq!((s.score, s.feedback.as_str()), (72, "no example: add one"));
    assert_eq!(read_score("SCORE: 10\nbetter\n**Score: 82/100**").unwrap().score, 82);
    assert_eq!(read_score("ดีแล้ว\nSCORE: 100").unwrap().score, 100);
}

#[test]
fn a_reply_without_a_clear_score_is_not_guessed() {
    for reply in ["looks good", "SCORE: high", "SCORE: 101", "SCORE: -1", "SCORE: 8/10", "SCORE:", ""] {
        assert_eq!(read_score(reply), None, "{reply:?}");
    }
}

#[test]
fn rounds_end_at_the_limit() {
    assert_eq!(card_loop(0).step(80), LoopStep::Passed);
    assert_eq!(card_loop(0).step(79), LoopStep::Again);
    assert_eq!(card_loop(1).step(79), LoopStep::Again);
    assert_eq!(card_loop(2).step(79), LoopStep::OutOfRounds);
    // the limit was lowered while the loop went on
    assert_eq!(card_loop(7).step(79), LoopStep::OutOfRounds);
}

#[test]
fn worker_and_judge_see_the_criteria_and_every_reference() {
    let l = card_loop(0);
    for text in [l.brief(None), l.judge_task("write docs", "w", "done")] {
        for part in ["has an example", "docs/style.md", "https://x.dev/spec", "80"] {
            assert!(text.contains(part), "{part} in {text}");
        }
    }
}

#[test]
fn feedback_belongs_to_its_own_attempt() {
    let last = LoopScoreRow {
        id: 1,
        card_id: 1,
        round: 1,
        score: 60,
        pass_score: 80,
        judge: "j".into(),
        feedback: "add an example".into(),
        created_at: chrono::Utc::now(),
    };
    assert!(card_loop(1).brief(Some(&last)).contains("add an example"));
    assert!(!card_loop(0).brief(Some(&last)).contains("add an example"));
}

#[test]
fn drafts_are_trimmed_and_limited() {
    let ok = draft().checked().unwrap();
    assert_eq!((ok.name.as_str(), ok.judge, ok.refs), ("docs", None, vec!["a.md".to_owned()]));
    for bad in [
        LoopTypeDraft { name: " ".into(), ..draft() },
        LoopTypeDraft { criteria: "".into(), ..draft() },
        LoopTypeDraft { pass_score: 0, ..draft() },
        LoopTypeDraft { pass_score: 101, ..draft() },
        LoopTypeDraft { max_rounds: 11, ..draft() },
    ] {
        assert!(bad.checked().is_err());
    }
    assert!(clean_refs(vec!["x".into(); 21]).is_err());
}
