//! Run ends and lessons: the pure part of the Experience page.

use chrono::{DateTime, Duration, TimeZone, Utc};
use task_rs::{
    AUTOPILOT_PAUSE_MINS, LESSON_MAX_CHARS, LessonRow, LessonStatus, RUN_END_UNKNOWN, RunEnd,
    RunTailRow, autopilot_resumes, clean_lesson, lessons_block,
};

#[test]
fn every_run_end_reads_back_from_its_name() {
    for end in RunEnd::ALL {
        assert_eq!(RunEnd::parse(end.as_str()), Some(end));
    }
    assert_eq!(RunEnd::parse(RUN_END_UNKNOWN), None);
    assert_eq!(RunEnd::parse(""), None);
}

#[test]
fn run_ends_keep_their_stored_names() {
    let json = serde_json::to_string(&RunEnd::RoundsOut).expect("json");
    assert_eq!(json, "\"rounds_out\"");
    assert_eq!(RunEnd::RoundsOut.as_str(), "rounds_out");
}

#[test]
fn only_the_agents_own_failures_count_against_it() {
    let own: Vec<RunEnd> = RunEnd::ALL.into_iter().filter(|e| e.own_fault()).collect();
    assert_eq!(
        own,
        [RunEnd::RoundsOut, RunEnd::Stuck, RunEnd::Malformed, RunEnd::NoAnswer]
    );
    let kinds = RunEnd::fault_kinds();
    assert!(kinds.contains(&RUN_END_UNKNOWN.to_owned()));
    assert!(!kinds.contains(&RunEnd::Infer.as_str().to_owned()));
    assert!(!kinds.contains(&RunEnd::Cancelled.as_str().to_owned()));
}

#[test]
fn a_lesson_is_the_first_lines_of_the_reply() {
    let reply = "\n  Run the tests before the summary.\n\nRead the error first.\nthree\nfour\n";
    assert_eq!(
        clean_lesson(reply).as_deref(),
        Some("Run the tests before the summary.\nRead the error first.\nthree")
    );
}

#[test]
fn no_lesson_when_the_agent_says_none_or_calls_a_tool() {
    assert_eq!(clean_lesson("NONE"), None);
    assert_eq!(clean_lesson(" none. "), None);
    assert_eq!(clean_lesson(""), None);
    assert_eq!(clean_lesson("TOOL: SHELL cargo test"), None);
    assert_eq!(clean_lesson("<invoke name=\"coding\">"), None);
}

#[test]
fn a_long_lesson_is_cut() {
    let long = "a".repeat(LESSON_MAX_CHARS * 2);
    assert_eq!(clean_lesson(&long).map(|l| l.chars().count()), Some(LESSON_MAX_CHARS));
}

fn lesson(text: &str) -> LessonRow {
    LessonRow {
        id: 1,
        agent: "boss".into(),
        card_id: None,
        text: text.into(),
        status: LessonStatus::Accepted,
        created_at: Utc::now(),
        answered_at: None,
    }
}

#[test]
fn the_prompt_block_lists_one_lesson_per_line() {
    assert_eq!(lessons_block(&[]), "");
    let block = lessons_block(&[lesson("Read the error first."), lesson("two\nlines")]);
    assert!(block.starts_with("LESSONS"));
    assert!(block.contains("\n- Read the error first.\n- two lines\n"));
    assert!(block.ends_with("\n\n"));
}

#[test]
fn lesson_statuses_read_back() {
    for status in [LessonStatus::Proposed, LessonStatus::Accepted, LessonStatus::Rejected] {
        assert_eq!(LessonStatus::parse(status.as_str()), Some(status));
    }
    assert_eq!(LessonStatus::parse("gone"), None);
}

fn noon() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 26, 12, 0, 0).single().expect("a real time")
}

/// Runs that ended `mins` minutes before noon, newest first.
fn tail(runs: &[(RunEnd, i64)]) -> Vec<RunTailRow> {
    let row = |(end, mins): &(RunEnd, i64)| RunTailRow {
        end_kind: end.as_str().to_owned(),
        ended_at: noon() - Duration::minutes(*mins),
    };
    runs.iter().map(row).collect()
}

fn pause_from(mins_before_noon: i64) -> Option<DateTime<Utc>> {
    Some(noon() - Duration::minutes(mins_before_noon) + Duration::minutes(AUTOPILOT_PAUSE_MINS))
}

#[test]
fn one_outage_pauses_autopilot_at_once() {
    for end in [RunEnd::Infer, RunEnd::Setup, RunEnd::Aborted] {
        let runs = tail(&[(end, 5), (RunEnd::Final, 30)]);
        assert_eq!(autopilot_resumes(&runs, None), pause_from(5), "{end:?}");
    }
}

#[test]
fn two_own_failures_in_a_row_pause_autopilot() {
    let twice = tail(&[(RunEnd::Stuck, 5), (RunEnd::RoundsOut, 30)]);
    assert_eq!(autopilot_resumes(&twice, None), pause_from(5));
    let once = tail(&[(RunEnd::Stuck, 5), (RunEnd::Final, 30)]);
    assert_eq!(autopilot_resumes(&once, None), None);
    let only_one = tail(&[(RunEnd::Stuck, 5)]);
    assert_eq!(autopilot_resumes(&only_one, None), None);
}

#[test]
fn a_run_that_worked_or_waits_for_a_person_does_not_pause() {
    for end in [RunEnd::Final, RunEnd::Approval, RunEnd::Denied, RunEnd::Cancelled] {
        let runs = tail(&[(end, 5), (RunEnd::Infer, 30)]);
        assert_eq!(autopilot_resumes(&runs, None), None, "{end:?}");
    }
    assert_eq!(autopilot_resumes(&[], None), None);
}

#[test]
fn saving_the_setting_forgives_the_runs_before_it() {
    let runs = tail(&[(RunEnd::Infer, 5), (RunEnd::Infer, 30)]);
    let saved_after = Some(noon() - Duration::minutes(1));
    assert_eq!(autopilot_resumes(&runs, saved_after), None);
    let saved_between = Some(noon() - Duration::minutes(10));
    assert_eq!(autopilot_resumes(&runs, saved_between), pause_from(5));

    // one of the two failures is forgiven: one alone does not pause
    let own = tail(&[(RunEnd::Stuck, 5), (RunEnd::Stuck, 30)]);
    assert_eq!(autopilot_resumes(&own, saved_between), None);
}
