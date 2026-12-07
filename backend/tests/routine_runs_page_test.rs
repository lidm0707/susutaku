//! Routine run history is read in pages (newest first) with a total count,
//! so the routines page can page through long histories.

use backend::infra::postgres::Store;

const RUNS: i64 = 5;
const PAGE: i64 = 2;

#[tokio::test]
async fn routine_runs_are_paged_newest_first() {
    let store = Store::connect(Store::default_url()).await.expect("connect");
    let id = store
        .add_routine(&task_rs::RoutineDraft {
            name: "paged history".into(),
            cron: "0 0 1 1 *".into(),
            enabled: false,
            ..Default::default()
        })
        .await
        .expect("add");
    for n in 0..RUNS {
        store
            .record_routine_run(id, task_rs::ROUTINE_TRIGGER_MANUAL, n % 2 == 0, &format!("run {n}"))
            .await
            .expect("record");
    }

    let (first, total) = store.routine_runs_page(id, PAGE, 0).await.expect("page 1");
    assert_eq!(total, RUNS);
    let outputs: Vec<_> = first.iter().map(|r| r.output.as_str()).collect();
    assert_eq!(outputs, ["run 4", "run 3"]);

    let (last, _) = store.routine_runs_page(id, PAGE, PAGE * 2).await.expect("page 3");
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].output, "run 0");

    let latest = store.latest_routine_run(id).await.expect("latest").expect("some");
    assert_eq!(latest.output, "run 4");
    let picked = store.routine_run(id, last[0].id).await.expect("by id").expect("some");
    assert_eq!(picked.output, "run 0");
    assert!(store.routine_run(id, i64::MAX).await.expect("missing").is_none());

    store.remove_routine(id).await.expect("cleanup");
}
