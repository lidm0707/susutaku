//! Integration test: one long-lived session container per sandbox — state
//! outside the workspace survives between commands, a timeout replaces the
//! container, a network change restarts it, purge removes it. Needs
//! `podman` and the default image (`make sandbox-image`).
#![cfg(target_os = "linux")]

use std::process::Command;
use std::time::Duration;

use core_agent::podman::{NetworkPolicyChoice, Sandbox, SandboxLimits};
use core_agent::sandbox_abstract_layer::SandboxLayer;

fn sandbox(name: &str) -> (Sandbox, std::path::PathBuf) {
    let work = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("session-{name}"));
    let _ = std::fs::remove_dir_all(&work);
    (Sandbox::new_in(&work).expect("new_in"), work)
}

/// Session containers of this sandbox that podman still knows about.
fn session_containers(id: &str) -> usize {
    let out = Command::new("podman")
        .args(["ps", "-a", "--format", "{{.Names}}"])
        .output()
        .expect("podman ps");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|n| n.starts_with("susutaku-sess-") && n.contains(id))
        .count()
}

#[test]
fn container_state_survives_between_commands() {
    let (sb, work) = sandbox("state");
    // /tmp is container-only (not the workspace mount): a one-shot run
    // would lose it, a session keeps it.
    sb.run("echo kept > /tmp/marker").expect("write");
    let out = sb.run("cat /tmp/marker").expect("read");
    assert!(out.contains("kept"), "session not reused: {out:?}");
    assert_eq!(session_containers(sb.id()), 1);
    sb.purge();
    assert_eq!(session_containers(sb.id()), 0, "purge removes the container");
    std::fs::remove_dir_all(&work).ok();
}

#[test]
fn timeout_replaces_the_container() {
    let (sb, work) = sandbox("timeout");
    sb.run("echo old > /tmp/marker").expect("write");
    let short = SandboxLimits {
        timeout: Duration::from_secs(2),
        ..SandboxLimits::builtin()
    };
    let slow = sb.run_with("sleep 30", &short, NetworkPolicyChoice::Disabled);
    assert!(slow.is_err(), "sleep must time out");
    // A fresh container: the command works, the old container state is gone.
    let out = sb.run("cat /tmp/marker 2>/dev/null || echo fresh").expect("after timeout");
    assert!(out.contains("fresh"), "expected a new container: {out:?}");
    sb.purge();
    std::fs::remove_dir_all(&work).ok();
}

#[test]
fn network_change_restarts_and_workspace_stays() {
    let (sb, work) = sandbox("net");
    sb.run("echo ws > in-workspace.txt").expect("write");
    let limits = SandboxLimits::builtin();
    let out = sb
        .run_with("cat in-workspace.txt", &limits, NetworkPolicyChoice::Enabled)
        .expect("networked run");
    assert!(out.contains("ws"), "workspace kept across restart: {out:?}");
    assert_eq!(session_containers(sb.id()), 1, "old session removed");
    sb.purge();
    std::fs::remove_dir_all(&work).ok();
}

#[test]
fn extra_mounts_run_one_shot() {
    let (sb, work) = sandbox("mounts");
    let extra = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("session-extra");
    std::fs::create_dir_all(&extra).expect("mkdir");
    std::fs::write(extra.join("hello.txt"), "bridge").expect("write");
    let mount = format!("{}:/extra:ro", extra.display());
    let out = sb
        .run_with_env_mounts(
            "cat /extra/hello.txt",
            &SandboxLimits::builtin(),
            NetworkPolicyChoice::Disabled,
            &[],
            &[mount],
        )
        .expect("one-shot with mount");
    assert!(out.contains("bridge"), "{out:?}");
    sb.purge();
    std::fs::remove_dir_all(&work).ok();
    std::fs::remove_dir_all(&extra).ok();
}
