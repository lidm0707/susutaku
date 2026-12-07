use task_rs::{ARTIFACT_LIST_MAX, ArtifactDisplay, ArtifactFilter, ArtifactMedia};

#[test]
fn images_and_html_are_artifacts() {
    assert_eq!(ArtifactMedia::from_path("out/chart.PNG"), Some(ArtifactMedia::Png));
    assert_eq!(ArtifactMedia::from_path("a.jpeg"), Some(ArtifactMedia::Jpeg));
    assert_eq!(ArtifactMedia::from_path("logo.svg"), Some(ArtifactMedia::Svg));
    assert_eq!(ArtifactMedia::from_path("index.htm"), Some(ArtifactMedia::Html));
}

#[test]
fn other_files_are_not() {
    for p in ["notes.md", "data.csv", "Makefile", "x.html.bak", "png"] {
        assert_eq!(ArtifactMedia::from_path(p), None, "{p}");
    }
}

#[test]
fn display_and_mime_follow_media() {
    assert_eq!(ArtifactMedia::Html.display(), ArtifactDisplay::Html);
    assert_eq!(ArtifactMedia::Svg.display(), ArtifactDisplay::Image);
    assert_eq!(ArtifactMedia::Svg.mime(), "image/svg+xml");
    assert!(ArtifactMedia::Html.mime().starts_with("text/html"));
}

#[test]
fn page_size_is_clamped() {
    let f = |limit| ArtifactFilter { limit, ..Default::default() };
    assert_eq!(f(Some(0)).page_size(), 1);
    assert_eq!(f(Some(10_000)).page_size(), ARTIFACT_LIST_MAX);
    assert!(f(None).page_size() > 0);
}

#[test]
fn videos_are_artifacts_with_a_bigger_cap() {
    use task_rs::{ARTIFACT_MAX_BYTES, ARTIFACT_VIDEO_MAX_BYTES};
    assert_eq!(ArtifactMedia::from_path("out/clip.MP4"), Some(ArtifactMedia::Mp4));
    assert_eq!(ArtifactMedia::from_path("a.webm"), Some(ArtifactMedia::Webm));
    assert_eq!(ArtifactMedia::Mp4.display(), ArtifactDisplay::Video);
    assert_eq!(ArtifactDisplay::Video.as_str(), "video");
    assert_eq!(ArtifactMedia::Webm.mime(), "video/webm");
    assert_eq!(ArtifactMedia::Mp4.max_bytes(), ARTIFACT_VIDEO_MAX_BYTES);
    assert_eq!(ArtifactMedia::Png.max_bytes(), ARTIFACT_MAX_BYTES);
}
