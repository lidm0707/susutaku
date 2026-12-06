//! Work-tree artifact capture: which files are kept, and which are refused.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use backend::app::artifact::{ArtifactOrigin, read_artifact, scan_tree};
use task_rs::{ARTIFACT_MAX_BYTES, ArtifactMedia, ArtifactSource};

/// Fresh empty dir under the system temp dir, unique per test.
fn tree(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("susutaku-artifact-{tag}-{nanos}"));
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn origin() -> ArtifactOrigin {
    ArtifactOrigin {
        agent: "builder".into(),
        card_id: Some(7),
        ..Default::default()
    }
}

#[test]
fn scan_finds_new_images_and_pages_only() {
    let root = tree("scan");
    let before = SystemTime::now() - Duration::from_secs(1);
    std::fs::create_dir_all(root.join("out/deep")).expect("mkdir");
    std::fs::create_dir_all(root.join("node_modules/pkg")).expect("mkdir");
    std::fs::write(root.join("out/chart.png"), b"png").expect("write");
    std::fs::write(root.join("out/deep/index.html"), b"<h1>hi</h1>").expect("write");
    std::fs::write(root.join("notes.md"), b"# no").expect("write");
    std::fs::write(root.join("node_modules/pkg/logo.png"), b"skip").expect("write");

    let mut found = scan_tree(&root, before);
    found.sort();
    assert_eq!(found, vec!["out/chart.png".to_owned(), "out/deep/index.html".to_owned()]);

    // Files older than the run start are not this run's output.
    let later = SystemTime::now() + Duration::from_secs(60);
    assert!(scan_tree(&root, later).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn read_keeps_bytes_name_and_origin() {
    let root = tree("read");
    std::fs::write(root.join("page.html"), b"<b>x</b>").expect("write");
    let a = read_artifact(&root, "page.html", ArtifactSource::CardRun, &origin()).expect("kept");
    assert_eq!(a.media, ArtifactMedia::Html);
    assert_eq!(a.name, "page.html");
    assert_eq!(a.data, b"<b>x</b>");
    assert_eq!(a.card_id, Some(7));
    assert_eq!(a.agent, "builder");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn read_refuses_escapes_other_types_and_big_files() {
    let root = tree("refuse");
    std::fs::write(root.join("data.csv"), b"a,b").expect("write");
    let big = vec![0u8; usize::try_from(ARTIFACT_MAX_BYTES).expect("fits") + 1];
    std::fs::write(root.join("huge.png"), big).expect("write");
    let outside = tree("outside");
    std::fs::write(outside.join("secret.png"), b"x").expect("write");

    assert!(read_artifact(&root, "data.csv", ArtifactSource::Chat, &origin()).is_none());
    assert!(read_artifact(&root, "huge.png", ArtifactSource::Chat, &origin()).is_none());
    assert!(read_artifact(&root, "missing.png", ArtifactSource::Chat, &origin()).is_none());
    let escape = format!("../{}/secret.png", outside.file_name().and_then(|n| n.to_str()).expect("name"));
    assert!(read_artifact(&root, &escape, ArtifactSource::Chat, &origin()).is_none());

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.png"), root.join("link.png")).expect("symlink");
        assert!(read_artifact(&root, "link.png", ArtifactSource::Chat, &origin()).is_none());
    }
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}
