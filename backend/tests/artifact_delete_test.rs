#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Bulk artifact delete against a live Postgres: only the listed rows go,
//! and ids that are already gone are skipped.
//!
//! Run: cargo test -p backend --test artifact_delete_test

use backend::infra::postgres::Store;
use task_rs::{ArtifactFilter, ArtifactMedia, ArtifactNew, ArtifactSource};

#[tokio::test]
async fn deletes_only_the_listed_artifacts() {
    let store = Store::connect(Store::default_url()).await.unwrap();
    let thread = format!("artifact-delete-{}", std::process::id());
    let mut ids = Vec::new();
    for name in ["a.html", "b.html", "c.html"] {
        let new = ArtifactNew {
            media: ArtifactMedia::from_path(name).unwrap(),
            name: name.to_owned(),
            path: name.to_owned(),
            data: name.as_bytes().to_vec(),
            source: ArtifactSource::Chat,
            agent: "test".to_owned(),
            thread_id: Some(thread.clone()),
            card_id: None,
            project_id: None,
        };
        ids.push(store.add_artifact(&new).await.unwrap());
    }

    let gone = [ids[0], ids[1]];
    assert_eq!(store.delete_artifacts(&gone).await.unwrap(), 2);
    assert_eq!(store.delete_artifacts(&gone).await.unwrap(), 0);
    assert_eq!(store.delete_artifacts(&[]).await.unwrap(), 0);

    let filter = ArtifactFilter {
        thread_id: Some(thread),
        ..ArtifactFilter::default()
    };
    let left: Vec<i64> = store
        .list_artifacts(&filter)
        .await
        .unwrap()
        .iter()
        .map(|a| a.id)
        .collect();
    assert_eq!(left, [ids[2]]);
    store.delete_artifacts(&left).await.unwrap();
}
