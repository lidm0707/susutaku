//! Sandbox resource limits: built-in defaults, the host override, the shell
//! rlimit prelude, and the work-tree size walk. Pure — no podman needed.

use core_agent::podman::SandboxLimits;
use core_agent::podman::limits::{
    DEFAULT_MAX_CPU_SECONDS, DEFAULT_MAX_FILE_SIZE_BYTES, DEFAULT_MAX_MEMORY_BYTES,
    DEFAULT_MAX_WORK_TREE_BYTES,
};
use core_agent::podman::util::dir_size;

const KIB: u64 = 1024;

#[test]
fn builtin_limits_are_set_not_unlimited() {
    let l = SandboxLimits::builtin();
    assert_eq!(l.max_memory_bytes, Some(DEFAULT_MAX_MEMORY_BYTES));
    assert_eq!(l.max_cpu_seconds, Some(DEFAULT_MAX_CPU_SECONDS));
    assert_eq!(l.max_file_size_bytes, Some(DEFAULT_MAX_FILE_SIZE_BYTES));
    assert_eq!(l.max_work_tree_bytes, Some(DEFAULT_MAX_WORK_TREE_BYTES));
    assert!(l.max_processes > 0);
}

#[test]
fn prelude_caps_data_cpu_file_and_processes() {
    let pre = SandboxLimits::builtin().shell_prelude();
    assert!(pre.contains(&format!("ulimit -d {};", DEFAULT_MAX_MEMORY_BYTES / KIB)), "{pre}");
    assert!(pre.contains(&format!("ulimit -t {};", DEFAULT_MAX_CPU_SECONDS)), "{pre}");
    assert!(pre.contains(&format!("ulimit -f {};", DEFAULT_MAX_FILE_SIZE_BYTES / KIB)), "{pre}");
    assert!(pre.contains("ulimit -u "), "{pre}");
    // RLIMIT_AS (-v) breaks runtimes that reserve address space (node, Go).
    assert!(!pre.contains("ulimit -v"), "{pre}");
}

#[test]
fn prelude_omits_lifted_limits() {
    let pre = SandboxLimits {
        max_memory_bytes: None,
        max_cpu_seconds: None,
        max_file_size_bytes: None,
        ..SandboxLimits::builtin()
    }
    .shell_prelude();
    assert!(!pre.contains("ulimit -d"));
    assert!(!pre.contains("ulimit -t"));
    assert!(!pre.contains("ulimit -f"));
    assert!(pre.contains("ulimit -u "));
}

/// One test owns the process-wide override, so parallel tests never race it.
#[test]
fn default_follows_host_override_and_resets() {
    let custom = SandboxLimits {
        max_cpu_seconds: Some(5),
        max_work_tree_bytes: None,
        ..SandboxLimits::builtin()
    };
    SandboxLimits::set_defaults(Some(custom.clone()));
    assert_eq!(SandboxLimits::default(), custom);
    SandboxLimits::set_defaults(None);
    assert_eq!(SandboxLimits::default(), SandboxLimits::builtin());
}

#[test]
fn dir_size_counts_files_and_skips_symlinks() {
    let root = std::env::temp_dir().join(format!("susutaku-dir-size-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("a/b")).expect("mkdir");
    std::fs::write(root.join("one.txt"), vec![0u8; 100]).expect("write one");
    std::fs::write(root.join("a/b/two.txt"), vec![0u8; 250]).expect("write two");
    #[cfg(unix)]
    std::os::unix::fs::symlink(std::env::temp_dir(), root.join("escape")).expect("symlink");

    assert_eq!(dir_size(&root), 350);

    std::fs::remove_dir_all(&root).expect("cleanup");
    assert_eq!(dir_size(&root), 0, "missing dir counts as empty");
}
