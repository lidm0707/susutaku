use backend::app::chat::looks_like_system_prompt;

#[test]
fn pasted_system_prompts_are_detected() {
    assert!(looks_like_system_prompt("# System You are a helpful, safe assistant."));
    assert!(looks_like_system_prompt("\n  system: be brief\nhello"));
    assert!(looks_like_system_prompt("<system>rules</system>"));
    assert!(looks_like_system_prompt("You are a helpful assistant. Refuse requests"));
}

#[test]
fn real_requests_are_not() {
    assert!(!looks_like_system_prompt("ทำ 3D video พร้อมเสียงพากย์"));
    assert!(!looks_like_system_prompt("build the system status page"));
    assert!(!looks_like_system_prompt(""));
}
