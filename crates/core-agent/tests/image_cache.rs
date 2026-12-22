//! An agent's image cache is used only when it sits on the current default
//! image; an older cache would hide tools added to the default since.

use core_agent::podman::built_on;

fn layers(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

#[test]
fn cache_counts_only_on_top_of_the_current_base() {
    let base = layers(&["debian", "tools-with-git"]);
    assert!(built_on(
        &layers(&["debian", "tools-with-git", "agent"]),
        &base
    ));
    assert!(built_on(&base, &base));
    assert!(!built_on(&layers(&["debian", "old-tools", "agent"]), &base));
    assert!(!built_on(&layers(&["debian"]), &base));
}
