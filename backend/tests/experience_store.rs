//! Integration test: what the Experience page reads back from card runs,
//! approvals and lessons, against a live Postgres.
//!
//! Run: cargo test -p backend --test experience_store

use task_rs::{
    AddCard, ApprovalCall, ApprovalNew, ApprovalStatus, LessonStatus, RunEnd, RunFacts,
    RunRecordNew,
};

use backend::infra::postgres::Store;

const DAYS: i32 = 1;
const MODEL_A: &str = "local:test-a";
const MODEL_B: &str = "local:test-b";
const RULE: &str = "Shell(git push *)";
/// Only the stats test records runs with it.
const TRIGGER: &str = "xp-test-trigger";

/// Unique per test run: other tests share the database.
fn agent(tag: &str) -> String {
    format!("xp-{tag}-{}", std::process::id())
}

async fn card(store: &Store, title: &str) -> i64 {
    store
        .add(AddCard {
            project_id: None,
            column_id: task_rs::COLUMN_TODO,
            title,
            description: "",
            priority: task_rs::PRIORITY_NORMAL,
            labels: None,
            checklist: None,
            estimate: None,
        })
        .await
        .expect("add card")
}

async fn run(store: &Store, card_id: i64, agent: &str, model: &str, end: RunEnd, rounds: i32) {
    store
        .record_run(RunRecordNew {
            card_id,
            trigger: TRIGGER.to_owned(),
            agent: agent.to_owned(),
            ok: end == RunEnd::Final,
            summary: end.as_str().to_owned(),
            facts: RunFacts {
                end,
                rounds,
                model: model.to_owned(),
            },
            started_at: Some(chrono::Utc::now() - chrono::Duration::seconds(60)),
        })
        .await
        .expect("record run");
}

#[tokio::test]
async fn runs_are_counted_by_how_they_ended() {
    let store = Store::connect(Store::default_url()).await.expect("connect");
    let name = agent("stats");
    let id = card(&store, "experience stats test card").await;
    for (model, end, rounds) in [
        (MODEL_A, RunEnd::Final, 4),
        (MODEL_A, RunEnd::Final, 6),
        (MODEL_A, RunEnd::Stuck, 20),
        (MODEL_A, RunEnd::Approval, 2),
        (MODEL_A, RunEnd::Cancelled, 1),
        (MODEL_A, RunEnd::Infer, 0),
        (MODEL_B, RunEnd::RoundsOut, 192),
    ] {
        run(&store, id, &name, model, end, rounds).await;
    }

    let stats = store.agent_stats(DAYS, None).await.expect("stats");
    let mine: Vec<_> = stats.iter().filter(|s| s.agent == name).collect();
    assert_eq!(mine.len(), 2, "one row per model");
    let a = mine.iter().find(|s| s.model == MODEL_A).expect("model a");
    assert_eq!((a.runs, a.ok, a.failed), (6, 2, 1));
    assert_eq!((a.parked, a.cancelled, a.other), (1, 1, 1));
    // rounds of 0 (the run never asked the model) are left out of the average
    assert_eq!(a.avg_rounds, Some(33.0 / 5.0));
    assert!(a.avg_secs.is_some_and(|s| (55.0..=70.0).contains(&s)), "{:?}", a.avg_secs);
    assert!(a.last_run.is_some());
    let b = mine.iter().find(|s| s.model == MODEL_B).expect("model b");
    assert_eq!((b.runs, b.ok, b.failed, b.other), (1, 0, 1, 0));
    // the busiest model of an agent comes first
    assert_eq!(mine[0].model, MODEL_A);

    // another project's filter leaves this card (it has no project) out
    let elsewhere = store.agent_stats(DAYS, Some(i64::MAX)).await.expect("stats");
    assert!(elsewhere.iter().all(|s| s.agent != name));

    // only runs that say something about the agent, oldest first
    let outcomes = store.run_outcomes(task_rs::OUTCOMES_MAX).await.expect("outcomes");
    let mine: Vec<(&str, bool)> = outcomes
        .iter()
        .filter(|o| o.agent == name)
        .map(|o| (o.model.as_str(), o.ok))
        .collect();
    assert_eq!(
        mine,
        [(MODEL_A, true), (MODEL_A, true), (MODEL_A, false), (MODEL_B, false)]
    );

    assert!(store.runs_today(TRIGGER).await.expect("today") >= 7);
    let newest = store.latest_runs(TRIGGER, 2).await.expect("latest");
    let ends: Vec<&str> = newest.iter().map(|r| r.end_kind.as_str()).collect();
    assert_eq!(ends, ["rounds_out", "infer"], "newest first");
    store.remove(id).await.expect("remove");
}

#[tokio::test]
async fn a_rule_allowed_often_enough_is_reported() {
    let store = Store::connect(Store::default_url()).await.expect("connect");
    let name = agent("rules");
    let id = card(&store, "experience rules test card").await;
    let ask = |subject: &'static str, rule: Option<&'static str>| {
        let call = ApprovalCall {
            tool: "Shell",
            subject,
            why: "",
            reason: "mode:default",
            suggested_rule: rule,
        };
        ApprovalNew::card(id, Some(&name), &call)
    };
    let answers = [
        ("git push origin a", Some(RULE), ApprovalStatus::Allowed),
        ("git push origin b", Some(RULE), ApprovalStatus::Allowed),
        ("git push origin c", Some(RULE), ApprovalStatus::Allowed),
        ("git push --force", Some(RULE), ApprovalStatus::Denied),
        ("rm -rf build", None, ApprovalStatus::Allowed),
    ];
    for (subject, rule, status) in answers {
        let request = store.add_approval(&ask(subject, rule), None).await.expect("ask");
        assert!(store.answer_approval(request, status).await.expect("answer"));
    }

    let counts = store.approval_counts(DAYS).await.expect("counts");
    let mine = counts.iter().find(|c| c.agent == name).expect("agent counted");
    assert_eq!((mine.asked, mine.denied), (5, 1));

    let used = store.allowed_rule_uses(DAYS, 3).await.expect("uses");
    let mine: Vec<_> = used.iter().filter(|u| u.agent == name).collect();
    assert_eq!(mine.len(), 1);
    assert_eq!((mine[0].rule.as_str(), mine[0].times), (RULE, 3));
    // the newest call it was allowed for
    assert_eq!((mine[0].tool.as_str(), mine[0].subject.as_str()), ("Shell", "git push origin c"));

    let stricter = store.allowed_rule_uses(DAYS, 4).await.expect("uses");
    assert!(stricter.iter().all(|u| u.agent != name));
    store.remove(id).await.expect("remove");
}

#[tokio::test]
async fn a_lesson_waits_until_a_person_answers() {
    let store = Store::connect(Store::default_url()).await.expect("connect");
    let name = agent("lessons");
    let id = card(&store, "experience lessons test card").await;

    let first = store
        .add_lesson(&name, Some(id), "Read the error before the next command.")
        .await
        .expect("add")
        .expect("new lesson");
    // the same words again (any case) are not a new lesson
    let again = store
        .add_lesson(&name, None, "read the error before the next command.")
        .await
        .expect("add");
    assert_eq!(again, None);
    let second = store
        .add_lesson(&name, Some(id), "Run the tests before the summary.")
        .await
        .expect("add")
        .expect("new lesson");
    assert_eq!(store.lessons_waiting(&name).await.expect("waiting"), 2);

    // nothing is accepted yet: nothing reaches a prompt
    let accepted = Some(LessonStatus::Accepted);
    assert!(store.lessons(accepted, Some(&name), 10).await.expect("list").is_empty());

    assert!(store
        .answer_lesson(first, LessonStatus::Accepted, Some("Read the whole error first."))
        .await
        .expect("accept"));
    assert!(store.answer_lesson(second, LessonStatus::Rejected, None).await.expect("reject"));
    assert!(!store.answer_lesson(i64::MAX, LessonStatus::Accepted, None).await.expect("none"));

    let shown = store.lessons(accepted, Some(&name), 10).await.expect("list");
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].text, "Read the whole error first.");
    assert!(shown[0].answered_at.is_some());
    assert_eq!(shown[0].card_id, Some(id));
    assert_eq!(store.lessons_waiting(&name).await.expect("waiting"), 0);

    // a rejected lesson is not proposed a second time
    let rejected = store
        .add_lesson(&name, Some(id), "Run the tests before the summary.")
        .await
        .expect("add");
    assert_eq!(rejected, None);

    // the lesson outlives its card
    store.remove(id).await.expect("remove");
    let kept = store.lesson(first).await.expect("get").expect("still there");
    assert_eq!(kept.card_id, None);

    assert_eq!(store.forget_lessons(&name).await.expect("forget"), 2);
    assert!(store.lessons(None, Some(&name), 10).await.expect("list").is_empty());
}
