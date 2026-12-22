//! Project repository URL: accepted forms, clone folder, refused input.

use task_rs::RepoUrl;

#[test]
fn accepted_forms_become_https_urls() {
    for (text, url, dir) in [
        ("owner/name", "https://github.com/owner/name", "name"),
        (
            "github.com/owner/name",
            "https://github.com/owner/name",
            "name",
        ),
        (
            " https://github.com/owner/name.git ",
            "https://github.com/owner/name.git",
            "name",
        ),
        (
            "https://github.com/owner/my.app/",
            "https://github.com/owner/my.app",
            "my.app",
        ),
        (
            "https://git.example.com:8443/a/b/c.git",
            "https://git.example.com:8443/a/b/c.git",
            "c",
        ),
    ] {
        let repo = RepoUrl::parse(text).expect(text);
        assert_eq!(repo.as_str(), url);
        assert_eq!(repo.dir(), dir);
    }
}

#[test]
fn credentials_shell_text_and_other_schemes_are_refused() {
    for bad in [
        "",
        "name",
        "https://github.com",
        "https://github.com/owner",
        "https://tok@github.com/owner/name",
        "http://github.com/owner/name",
        "git@github.com:owner/name.git",
        "file:///etc/passwd",
        "owner/name;rm",
        "owner/$(id)",
        "owner/na me",
        "owner/..",
        "owner/.git",
        "https://github.com/owner/--upload-pack",
        "https://github.com/owner/name?x=1",
        "https://github.com/owner//name",
        "https://github.com:x/owner/name",
    ] {
        assert!(RepoUrl::parse(bad).is_err(), "must refuse {bad:?}");
    }
}
