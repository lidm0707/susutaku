#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Live work-tree spawn test (needs podman): a card run must tear down a
//! leftover slot from an earlier run of the same card and start fresh.

use backend::app::card_run::{WorkTree, slot_key};
use manager_rs::manager::Manager;

const AGENT: &str = "wt-spawn-test-agent";
const TASK: i64 = 9001;
const MARKER: &str = "leftover.txt";

#[tokio::test]
async fn leftover_slot_is_replaced_by_a_fresh_one() {
    let slot = slot_key(AGENT, TASK);
    let manager = Manager::new();
    manager.spawn_task(AGENT, &TASK.to_string(), None).unwrap();
    manager.run(&slot, &format!("touch {MARKER}")).unwrap();
    assert!(manager.snapshot().iter().any(|a| a.agent == slot));

    let wt = WorkTree::new(manager.clone());
    let tree = wt
        .spawn_task(AGENT, &slot, &TASK.to_string(), None)
        .await
        .unwrap();
    assert!(tree.exists());

    let listing = wt.run(&slot, "ls", false).await.unwrap();
    assert!(
        !listing.contains(MARKER),
        "fresh slot must not carry the old run's files: {listing:?}"
    );

    // The returned folder is the one commands run in: a file written there
    // from the host is visible to the agent's shell.
    std::fs::write(tree.join("from-host.txt"), "x").unwrap();
    let listing = wt.run(&slot, "ls", false).await.unwrap();
    assert!(listing.contains("from-host.txt"), "{listing:?}");

    wt.finish(&slot).await.unwrap();
}
