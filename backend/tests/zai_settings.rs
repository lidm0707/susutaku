use std::sync::Arc;

use backend::infra::zai::chat::{REPLY_TOKENS_MIN, ZaiEngine};
use backend::infra::zai::settings::SettingsState;
use backend::port::outbound::Inference;

#[test]
fn empty_values_do_not_overwrite() {
    let state = SettingsState::load();
    let before = state.zai();
    state.set_zai(Some(String::new()), Some(String::new())).ok();
    assert_eq!(state.zai(), before);
}

/// A caller's small answer size must not cut a file or a thinking model; a
/// bigger one is kept, and there is always a limit.
#[test]
fn a_zai_turn_always_has_a_roomy_limit() {
    let engine = ZaiEngine::new(Arc::new(SettingsState::load()), None);
    assert_eq!(engine.reply_limit(1), REPLY_TOKENS_MIN);
    assert_eq!(engine.reply_limit(REPLY_TOKENS_MIN + 1), REPLY_TOKENS_MIN + 1);
}
