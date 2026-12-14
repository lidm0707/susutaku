//! Build id of the sandbox build files: must match the entrypoint's
//! `find . -type f | LC_ALL=C sort | xargs sha256sum | sha256sum | cut -c1-16`.

use core_agent::podman::image_build::{ImageReport, context_build_id};
use std::process::Command;

fn shell_build_id(dir: &std::path::Path) -> String {
    let out = Command::new("sh")
        .arg("-c")
        .arg("find . -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256 | cut -c1-16")
        .current_dir(dir)
        .output()
        .expect("sh");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn build_id_matches_the_shell_hash() {
    let dir = std::env::temp_dir().join(format!("susutaku-build-id-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("wallet")).unwrap();
    std::fs::write(dir.join("Containerfile"), "FROM debian\n").unwrap();
    std::fs::write(dir.join("wallet/wallet-cli.js"), "x").unwrap();
    std::fs::write(dir.join("wallet/package.json"), "{}").unwrap();
    let id = context_build_id(&dir).unwrap();
    assert_eq!(id.len(), 16);
    assert_eq!(id, shell_build_id(&dir));
    std::fs::write(dir.join("wallet/wallet-cli.js"), "y").unwrap();
    assert_ne!(context_build_id(&dir).unwrap(), id, "a changed file changes the id");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repo_sandbox_files_hash_like_the_makefile() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docker/sandbox");
    assert_eq!(context_build_id(&dir).unwrap(), shell_build_id(&dir));
}

fn report(exists: bool, build: Option<&str>, context: Option<&str>) -> ImageReport {
    ImageReport {
        image: "img".into(),
        exists,
        created: None,
        build: build.map(Into::into),
        context_build: context.map(Into::into),
        caches: Vec::new(),
    }
}

#[test]
fn outdated_when_missing_or_files_changed() {
    assert!(report(false, None, None).outdated());
    assert!(report(true, Some("a"), Some("b")).outdated());
    assert!(report(true, None, Some("b")).outdated());
    assert!(!report(true, Some("b"), Some("b")).outdated());
    assert!(!report(true, None, None).outdated(), "no build files seen: cannot tell");
}
