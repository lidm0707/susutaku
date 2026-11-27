//! Local provider (llama.cpp / LM Studio / any OpenAI-compatible server)
//! persisted in the repo-root `setting.json` under the `local` section.

pub const LOCAL_SECTION: &str = "local";
pub const FIELD_ENDPOINT: &str = "endpoint";
pub const FIELD_API_KEY: &str = "api_key";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalSettings {
    pub endpoint: String,
    /// Bearer token for servers started with an API key (llama.cpp
    /// `--api-key`); empty = none. Never sent to the browser.
    pub api_key: String,
}

pub fn read_saved() -> Option<LocalSettings> {
    read(&crate::infra::zai::settings::read_doc())
}

pub fn read(doc: &serde_json::Value) -> Option<LocalSettings> {
    let section = doc.get(LOCAL_SECTION)?;
    Some(LocalSettings {
        endpoint: section.get(FIELD_ENDPOINT)?.as_str()?.to_owned(),
        api_key: section
            .get(FIELD_API_KEY)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned(),
    })
}

pub fn write(doc: &mut serde_json::Value, local: &LocalSettings) {
    doc[LOCAL_SECTION] = serde_json::json!({
        FIELD_ENDPOINT: local.endpoint,
        FIELD_API_KEY: local.api_key,
    });
}
