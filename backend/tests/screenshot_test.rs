//! Needs a Chrome/Chromium on the machine; skipped (passes) without one.
#[test]
fn renders_png_without_network() {
    let html = r#"<!doctype html><html><body style="background:#123;color:#fff;font:40px sans-serif">
        <h1>สวัสดี routine ✅</h1><img src="http://169.254.169.254/latest/meta-data/"></body></html>"#;
    let Some(png) = backend::infra::screenshot::render_png(html) else {
        eprintln!("no browser available — skipped");
        return;
    };
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    std::fs::write(std::env::temp_dir().join("susutaku-shot-test.png"), &png).expect("test io");
}
