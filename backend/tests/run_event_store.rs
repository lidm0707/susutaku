#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! The context a card run continues from is its newest events, not its first.

use backend::infra::postgres::Store;

const LIMIT: i64 = 3;

#[tokio::test]
async fn latest_events_are_the_newest_ones_in_order() {
    let store = Store::connect(Store::default_url()).await.unwrap();
    let pool = sqlx::PgPool::connect(Store::default_url()).await.unwrap();
    let card: i64 = sqlx::query_scalar(
        "INSERT INTO task_cards (title, column_id) VALUES ('test latest events', 'todo') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for n in 1..=5 {
        store
            .insert_run_event(card, "note", &format!("event {n}"))
            .await
            .unwrap();
    }
    let rows = store.latest_run_events(card, LIMIT).await;
    for sql in [
        "DELETE FROM run_events WHERE card_id = $1",
        "DELETE FROM task_cards WHERE id = $1",
    ] {
        sqlx::query(sql).bind(card).execute(&pool).await.unwrap();
    }
    let texts: Vec<String> = rows.unwrap().into_iter().map(|r| r.text).collect();
    assert_eq!(texts, ["event 3", "event 4", "event 5"]);
}
