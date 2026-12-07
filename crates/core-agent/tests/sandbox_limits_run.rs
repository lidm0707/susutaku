//! Integration test: runaway commands inside the real podman sandbox end in
//! an error instead of taking the host down. Needs `podman` and the default
//! image (`make sandbox-image`).
#![cfg(target_os = "linux")]

use core_agent::podman::{NetworkPolicyChoice, Sandbox, SandboxLimits};

const MIB: u64 = 1024 * 1024;

fn sandbox(name: &str) -> (Sandbox, std::path::PathBuf) {
    let work = std::env::temp_dir().join(format!("susutaku-limits-{name}"));
    let _ = std::fs::remove_dir_all(&work);
    (Sandbox::new_in(&work).expect("new_in"), work)
}

fn run(sb: &Sandbox, cmd: &str, limits: &SandboxLimits) -> Result<String, String> {
    sb.run_with(cmd, limits, NetworkPolicyChoice::Disabled)
        .map_err(|e| e.to_string())
}

#[test]
fn memory_hog_fails() {
    let (sb, work) = sandbox("mem");
    let limits = SandboxLimits {
        max_memory_bytes: Some(64 * MIB),
        ..SandboxLimits::builtin()
    };
    // Line-mode `tail` buffers the whole (newline-free) input: 256 MiB >
    // the 64 MiB data cap → "memory exhausted", non-zero exit.
    let out = run(&sb, "head -c 268435456 /dev/zero | tail >/dev/null", &limits);
    assert!(out.is_err(), "memory hog should fail: {out:?}");
    sb.purge();
    std::fs::remove_dir_all(&work).ok();
}

#[test]
fn fork_bomb_is_capped() {
    let (sb, work) = sandbox("fork");
    // `ulimit -u` counts every process of the (shared rootless) uid, so a
    // very low cap cannot even start a pipe — use the default.
    let limits = SandboxLimits::builtin();
    let out = run(
        &sb,
        "for i in $(seq 700); do sleep 3 & done 2>/dev/null; echo running=$(jobs -r | wc -l)",
        &limits,
    );
    let text = out.unwrap_or_else(|e| e);
    let running: u64 = text
        .split("running=")
        .nth(1)
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    assert!(running < limits.max_processes, "process cap not applied: {text}");
    sb.purge();
    std::fs::remove_dir_all(&work).ok();
}

#[test]
fn big_file_is_cut() {
    let (sb, work) = sandbox("fsize");
    let limits = SandboxLimits {
        max_file_size_bytes: Some(MIB),
        max_work_tree_bytes: None,
        ..SandboxLimits::builtin()
    };
    let _ = run(&sb, "head -c 10485760 /dev/zero > big.bin", &limits);
    let size = std::fs::metadata(sb.root().join("big.bin")).map(|m| m.len()).unwrap_or(0);
    assert!(size <= MIB, "file grew past the cap: {size}");
    sb.purge();
    std::fs::remove_dir_all(&work).ok();
}

#[test]
fn work_tree_cap_errors_then_recovers() {
    let (sb, work) = sandbox("tree");
    let limits = SandboxLimits {
        max_work_tree_bytes: Some(2 * MIB),
        ..SandboxLimits::builtin()
    };
    let over = run(&sb, "head -c 3145728 /dev/zero > fill.bin; echo wrote", &limits);
    let err = over.expect_err("over the cap must error");
    assert!(err.contains("wrote"), "command output kept: {err}");
    assert!(err.contains("cap"), "says why: {err}");
    // Deleting brings the tree back under: the next command passes.
    run(&sb, "rm fill.bin", &limits).expect("cleanup run passes");
    sb.purge();
    std::fs::remove_dir_all(&work).ok();
}
