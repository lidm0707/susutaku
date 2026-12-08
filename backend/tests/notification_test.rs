//! Integration test: finish notifications — a routine run writes one,
//! listing is newest first, read flags, cascade on routine delete.

use std::sync::Arc;

use backend::app::routine_run::{RoutineRunStatus, run_routine};
use backend::app::task::build;
use backend::infra::postgres::Store;
use task_rs::{
    NOTIFICATION_LIST_MAX, NotificationKind, NotificationStatus, ROUTINE_TRIGGER_MANUAL,
    RoutineDraft,
};

const ROUTINE_NAME: &str = "test_notification_routine";

async fn cleanup(pool: &sqlx::PgPool) {
    sqlx::query("DELETE FROM routines WHERE name = $1")
        .bind(ROUTINE_NAME)
        .execute(pool)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn routine_run_writes_notification() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("connect"));
    let pool = sqlx::PgPool::connect(Store::default_url())
        .await
        .expect("pool");
    cleanup(&pool).await;
    let app = build(Arc::clone(&store));

    let id = store
        .add_routine(&RoutineDraft {
            name: ROUTINE_NAME.into(),
            cron: "0 * * * *".into(),
            agent: String::new(),
            instruction: "say hi".into(),
            enabled: false,
            discord_notify: false,
            discord_mention: String::new(),
            ..Default::default()
        })
        .await
        .expect("add routine");
    let routine = store.get_routine(id).await.expect("get").expect("routine");

    // No engine: the run fails, and the failure still reaches the inbox.
    let run = run_routine(
        &app,
        &store,
        backend::app::routine_run::RoutineRunners::default(),
        &routine,
        ROUTINE_TRIGGER_MANUAL,
        None,
    )
        .await
        .expect("run");
    assert_eq!(run.status, RoutineRunStatus::Failed);

    let notes = store
        .list_notifications(NOTIFICATION_LIST_MAX)
        .await
        .expect("list");
    let note = notes
        .iter()
        .find(|n| n.routine_id == Some(id))
        .expect("notification for the routine run");
    assert_eq!(note.kind, NotificationKind::RoutineRun);
    assert_eq!(note.status, NotificationStatus::Failed);
    assert_eq!(note.title, ROUTINE_NAME);
    assert_eq!(note.card_id, None);
    assert!(!note.read);
    assert!(!note.summary.is_empty());
    for pair in notes.windows(2) {
        assert!(pair[0].id > pair[1].id, "newest first");
    }

    store.mark_notification_read(note.id).await.expect("read");
    let note_id = note.id;
    let notes = store
        .list_notifications(NOTIFICATION_LIST_MAX)
        .await
        .expect("list");
    assert!(
        notes
            .iter()
            .find(|n| n.id == note_id)
            .expect("still listed")
            .read
    );

    // Unknown ids are a no-op; read-all leaves nothing unread.
    store.mark_notification_read(i64::MAX).await.expect("no-op");
    store.mark_all_notifications_read().await.expect("read all");
    let notes = store
        .list_notifications(NOTIFICATION_LIST_MAX)
        .await
        .expect("list");
    assert!(notes.iter().all(|n| n.read));

    // Deleting the routine takes its notifications with it.
    store.remove_routine(id).await.expect("remove");
    let notes = store
        .list_notifications(NOTIFICATION_LIST_MAX)
        .await
        .expect("list");
    assert!(notes.iter().all(|n| n.routine_id != Some(id)));
}
