//! Run beliefs and card drives: the numbers behind the Experience page.

use modelless::belief::Belief;
use modelless::drive::{CardFacts, Drive, EXPECTED_UNKNOWN, Urgency, rank, score};

const SEED: u64 = 7;
const CLEARLY: f32 = 0.95;
const EVEN_LOW: f32 = 0.4;
const EVEN_HIGH: f32 = 0.6;

fn runs(ok: usize, failed: usize) -> Vec<bool> {
    let mut all = vec![true; ok];
    all.extend(vec![false; failed]);
    all
}

#[test]
fn no_runs_expects_a_coin_flip() {
    let belief = Belief::default();
    assert_eq!(belief.expected(), EXPECTED_UNKNOWN);
    assert_eq!(belief.evidence(), 0.0);
}

#[test]
fn successes_raise_and_failures_lower_the_expectation() {
    assert!(Belief::of(runs(8, 2)).expected() > 0.7);
    assert!(Belief::of(runs(2, 8)).expected() < 0.4);
}

#[test]
fn newer_runs_count_more_than_older_ones() {
    let mut got_better = vec![false; 10];
    got_better.extend(vec![true; 10]);
    let mut got_worse = vec![true; 10];
    got_worse.extend(vec![false; 10]);
    assert!(Belief::of(got_better).expected() > Belief::of(got_worse).expected());
}

#[test]
fn evidence_grows_with_runs_but_fades() {
    let few = Belief::of(runs(3, 0)).evidence();
    let many = Belief::of(runs(30, 0)).evidence();
    assert!(few < many);
    assert!(many < 30.0, "faded runs count less than one each");
}

#[test]
fn a_clearly_better_arm_beats_the_other() {
    let good = Belief::of(runs(18, 2));
    let bad = Belief::of(runs(5, 15));
    assert!(good.beats(&bad, SEED) > CLEARLY);
    assert!(bad.beats(&good, SEED) < 1.0 - CLEARLY);
}

#[test]
fn equal_arms_do_not_beat_each_other() {
    let a = Belief::of(runs(6, 4));
    let chance = a.beats(&a, SEED);
    assert!((EVEN_LOW..EVEN_HIGH).contains(&chance), "got {chance}");
}

#[test]
fn the_same_seed_gives_the_same_comparison() {
    let a = Belief::of(runs(7, 3));
    let b = Belief::of(runs(6, 4));
    assert_eq!(a.beats(&b, SEED), a.beats(&b, SEED));
}

#[test]
fn a_plain_card_scores_between_the_extremes() {
    let plain = score(&CardFacts::default()).score;
    let urgent = score(&CardFacts {
        urgency: Urgency::Critical,
        days_left: Some(-1.0),
        ..CardFacts::default()
    })
    .score;
    let idle = score(&CardFacts {
        urgency: Urgency::Low,
        position: 40,
        expected: 0.1,
        ..CardFacts::default()
    })
    .score;
    assert!(idle < plain && plain < urgent, "{idle} {plain} {urgent}");
}

#[test]
fn a_near_deadline_pulls_harder_than_a_far_one() {
    let at = |days| {
        Drive::Deadline.value(&CardFacts {
            days_left: Some(days),
            ..CardFacts::default()
        })
    };
    assert!(at(-2.0) > at(1.0));
    assert!(at(1.0) > at(30.0));
    assert!(at(30.0) < 0.01);
    assert_eq!(Drive::Deadline.value(&CardFacts::default()), 0.0);
}

#[test]
fn an_agent_that_fails_often_is_asked_later() {
    let with = |expected| {
        score(&CardFacts {
            expected,
            ..CardFacts::default()
        })
        .score
    };
    assert!(with(0.9) > with(EXPECTED_UNKNOWN));
    assert!(with(EXPECTED_UNKNOWN) > with(0.1));
}

#[test]
fn pulls_follow_the_order_of_the_drives() {
    let card = CardFacts {
        urgency: Urgency::High,
        days_left: Some(0.0),
        position: 1,
        expected: 0.8,
    };
    let scored = score(&card);
    for (drive, pull) in Drive::ALL.iter().zip(scored.pulls) {
        assert_eq!(pull, drive.pull(&card), "{}", drive.name());
    }
}

#[test]
fn rank_puts_the_best_first_and_breaks_ties_by_id() {
    let urgent = CardFacts {
        urgency: Urgency::Critical,
        ..CardFacts::default()
    };
    let ranked = rank(&[
        (9, CardFacts::default()),
        (3, CardFacts::default()),
        (5, urgent),
    ]);
    let ids: Vec<i64> = ranked.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [5, 3, 9]);
}
