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
