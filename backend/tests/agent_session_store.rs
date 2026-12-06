//! Integration test: `agent_sessions` store — start / ran / finish, the
//! running count, re-start of a key, and resume lookup by exact key.

use backend::infra::postgres::Store;
use task_rs::{AgentSessionFilter, AgentSessionNew, SessionStatus};

const KEY_PREFIX: &str = "test-session-store#";

async fn cleanup(pool: &sqlx::PgPool) {
    sqlx::query("DELETE FROM agent_sessions WHERE starts_with(key, $1)")
        .bind(KEY_PREFIX)
        .execute(pool)
        .await
        .expect("cleanup");
}

fn new(key: &str, context: &str) -> AgentSessionNew {
    AgentSessionNew {
        kind: "card".into(),
        key: key.into(),
        agent: "tester".into(),
        work_tree: "work/agents/tester_1".into(),
        context_path: context.into(),
    }
}

#[tokio::test]
async fn session_lifecycle_counts_and_resume() {
    let store = Store::connect(Store::default_url()).await.expect("connect");
    let pool = sqlx::PgPool::connect(Store::default_url()).await.expect("pool");
    cleanup(&pool).await;
    let key = format!("{KEY_PREFIX}1");
    let other = format!("{KEY_PREFIX}12");

    let before = store
        .running_session_counts()
        .await
        .expect("counts")
        .into_iter()
        .find(|(k, _)| k == "card")
        .map_or(0, |(_, n)| n);

    let id = store.session_start(&new(&key, "live.md")).await.expect("start");
    store.session_ran(&key, "cargo test").await.expect("ran");
    store.session_ran(&key, "cargo build").await.expect("ran");
    let row = store.get_session(id).await.expect("get").expect("row");
    assert_eq!(row.status, SessionStatus::Running.as_str());
    assert_eq!(row.runs, 2);
    assert_eq!(row.last_cmd.as_deref(), Some("cargo build"));

    let running = store
        .running_session_counts()
        .await
        .expect("counts")
        .into_iter()
        .find(|(k, _)| k == "card")
        .map_or(0, |(_, n)| n);
    assert_eq!(running, before + 1);

    // A second start of the same key closes the dangling one.
    let id2 = store.session_start(&new(&key, "live2.md")).await.expect("restart");
    let old = store.get_session(id).await.expect("get").expect("row");
    assert_eq!(old.status, SessionStatus::Interrupted.as_str());

    store
        .session_finish(&key, Some("work/history/archived.md"))
        .await
        .expect("finish");
    let done = store.get_session(id2).await.expect("get").expect("row");
    assert_eq!(done.status, SessionStatus::Finished.as_str());
    assert_eq!(done.context_path, "work/history/archived.md");
    assert!(done.finished_at.is_some());

    // Resume looks up the exact key: `…#12` must not match `…#1`.
    store.session_start(&new(&other, "other.md")).await.expect("other");
    store.session_finish(&other, Some("other-archived.md")).await.expect("finish other");
    assert_eq!(
        store.latest_session_context(&key).await.expect("latest").as_deref(),
        Some("work/history/archived.md")
    );

    let listed = store
        .list_sessions(&AgentSessionFilter {
            status: Some(SessionStatus::Finished),
            limit: Some(500),
        })
        .await
        .expect("list");
    assert!(listed.iter().all(|s| s.status == SessionStatus::Finished.as_str()));
    assert!(listed.iter().any(|s| s.id == id2));

    cleanup(&pool).await;
}
