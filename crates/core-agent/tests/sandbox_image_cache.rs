//! Per-agent image cache vs the default sandbox image build label.

use core_agent::podman::cache_is_current;

#[test]
fn cache_from_the_current_build_is_used() {
    assert!(cache_is_current(Some("abc"), Some("abc")));
}

#[test]
fn cache_from_an_older_build_is_skipped() {
    assert!(!cache_is_current(Some("old"), Some("new")));
}

#[test]
fn unlabelled_cache_is_skipped_once_the_base_is_labelled() {
    // Caches committed before the label existed miss newer tools (wallet).
    assert!(!cache_is_current(None, Some("new")));
}

#[test]
fn hand_built_unlabelled_images_keep_the_cache() {
    assert!(cache_is_current(None, None));
}

#[test]
fn only_real_changes_are_cached() {
    use core_agent::podman::changes_image;
    assert!(!changes_image("A /workspace\n"));
    assert!(!changes_image("C /\nA /workspace\nA /context.md\nC /tmp\nA /tmp/x\n"));
    assert!(changes_image("C /opt\nA /opt/tool\nA /workspace\n"));
    assert!(changes_image("C /etc\nC /etc/bash.bashrc\n"), "an edited file");
    assert!(changes_image("D /usr/bin/tree\n"));
    assert!(changes_image("A /workspace2\n"), "only the exact folder is skipped");
}
