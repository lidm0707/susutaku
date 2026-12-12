//! Integration test: the per-agent browser profile volume — a file written in
//! one sandbox is visible in another sandbox with the same key, and not in one
//! with another key. Needs `podman` and the default image (`make sandbox-image`).
#![cfg(target_os = "linux")]

use std::process::Command;

use core_agent::podman::Sandbox;

const MOUNT: &str = "/browser-profile";
const MARKER: &str = "profile-marker.txt";

fn podman_available() -> bool {
    Command::new("podman")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn sandbox(name: &str, key: &str) -> (Sandbox, std::path::PathBuf) {
    let work = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("profile-{name}"));
    let _ = std::fs::remove_dir_all(&work);
    let sb = Sandbox::new_in(&work)
        .expect("new_in")
        .with_browser_profile(key);
    (sb, work)
}

fn remove_volume(volume: &str) {
    let _ = Command::new("podman")
        .args(["volume", "rm", "-f", volume])
        .output();
}

#[test]
fn profile_persists_per_key() {
    if !podman_available() {
        return;
    }
    let tag = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    let key_a = format!("test-a-{tag}");
    let key_b = format!("test-b-{tag}");

    let (first, work) = sandbox("a1", &key_a);
    let volume = first
        .browser_profile_volume()
        .expect("profile volume")
        .to_owned();
    let out = first
        .run(&format!(
            "echo kept > {MOUNT}/{MARKER} && echo $BROWSER_PROFILE"
        ))
        .expect("write");
    assert!(out.contains(MOUNT), "BROWSER_PROFILE not set: {out:?}");
    first.purge();

    let (second, _) = sandbox("a2", &key_a);
    let out = second
        .run(&format!("cat {MOUNT}/{MARKER}"))
        .expect("read back");
    assert!(
        out.contains("kept"),
        "profile not kept between sandboxes: {out:?}"
    );
    second.purge();

    let (other, _) = sandbox("b1", &key_b);
    let out = other
        .run(&format!(
            "test -e {MOUNT}/{MARKER} && echo leaked || echo own"
        ))
        .expect("other key");
    assert!(
        out.contains("own"),
        "profile leaked to another key: {out:?}"
    );
    other.purge();

    remove_volume(&volume);
    std::fs::remove_dir_all(&work).ok();
}
