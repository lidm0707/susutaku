use task_rs::{extract_html, text_without_html};

#[test]
fn fenced_block_is_extracted() {
    let out = "here is the report\n```html\n<p>hi</p>\n```\nthanks";
    assert_eq!(extract_html(out).as_deref(), Some("<p>hi</p>"));
    assert_eq!(text_without_html(out), "here is the report\nthanks");
}

#[test]
fn whole_document_is_extracted() {
    let out = "  <!DOCTYPE html><html><body>x</body></html>";
    assert!(extract_html(out).expect("document").starts_with("<!DOCTYPE"));
    assert_eq!(text_without_html(out), "");
}

#[test]
fn plain_text_has_no_html() {
    assert_eq!(extract_html("just words <b>bold</b>"), None);
    assert_eq!(text_without_html(" just words "), "just words");
}

#[test]
fn unterminated_fence_takes_the_rest() {
    assert_eq!(extract_html("```HTML\n<div>a</div>").as_deref(), Some("<div>a</div>"));
}
