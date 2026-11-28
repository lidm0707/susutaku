//! Local provider client: any OpenAI-compatible server — llama.cpp
//! `llama-server`, LM Studio, vLLM, Ollama's `/v1` — reached at a base URL
//! (`/v1/models`, `/v1/chat/completions`), with an optional bearer key.

use std::sync::RwLock;

use crate::domain::{GenReply, GenStats, ReplyRx};
use crate::port::outbound::{Inference, ModelEndpoint, ModelSwitch};

const HTTP_OK_RANGE: std::ops::Range<u16> = 200..300;
const MODELS_PATH: &str = "/v1/models";
const CHAT_PATH: &str = "/v1/chat/completions";
/// Reported as the engine of every listed model.
pub const OPENAI_ENGINE: &str = "openai";
/// Model name sent before the user picks one; llama.cpp serves its single
/// loaded model under any name, LM Studio uses its active model.
const DEFAULT_MODEL: &str = "default";
const AUTH_HEADER: &str = "Authorization";
const BEARER: &str = "Bearer ";
const ZERO_SECS: f64 = 0.0;

pub struct ModelEntry {
    pub name: String,
    pub loadable: bool,
    pub bytes: u64,
    pub engine: String,
    pub selected: bool,
}

/// Catalog of models the local provider serves.
pub trait ModelCatalog: Send + Sync + 'static {
    fn list(&self) -> Result<Vec<ModelEntry>, String>;
}

pub struct RemoteModel {
    base_url: RwLock<String>,
    api_key: RwLock<Option<String>>,
    selected: RwLock<Option<String>>,
}

impl RemoteModel {
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: RwLock::new(trim_url(base_url)),
            api_key: RwLock::new(None),
            selected: RwLock::new(None),
        }
    }

    pub fn with_api_key(self, key: &str) -> Self {
        self.set_api_key(Some(key.to_owned()));
        self
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url())
    }

    fn base_url(&self) -> String {
        self.base_url
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn key(&self) -> Option<String> {
        self.api_key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn selected(&self) -> Option<String> {
        self.selected
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_selected(&self, name: Option<String>) {
        *self.selected.write().unwrap_or_else(|e| e.into_inner()) = name;
    }
}

impl ModelEndpoint for RemoteModel {
    fn set_base_url(&self, url: &str) {
        *self.base_url.write().unwrap_or_else(|e| e.into_inner()) = trim_url(url);
        self.set_selected(None);
    }

    fn base_url(&self) -> String {
        RemoteModel::base_url(self)
    }

    fn set_api_key(&self, key: Option<String>) {
        *self.api_key.write().unwrap_or_else(|e| e.into_inner()) =
            key.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty());
    }

    fn has_api_key(&self) -> bool {
        self.key().is_some()
    }
}

fn trim_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

fn authorized(req: ureq::Request, key: Option<&str>) -> ureq::Request {
    match key {
        Some(k) => req.set(AUTH_HEADER, &format!("{BEARER}{k}")),
        None => req,
    }
}

fn get_json(url: String, key: Option<&str>) -> Result<serde_json::Value, String> {
    let resp = authorized(ureq::get(&url), key)
        .call()
        .map_err(|e| format!("GET {url}: {e}"))?;
    to_value(resp, &url)
}

fn post_json(
    url: String,
    key: Option<&str>,
    body: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let resp = authorized(ureq::post(&url), key)
        .send_json(body)
        .map_err(|e| format!("POST {url}: {e}"))?;
    to_value(resp, &url)
}

fn to_value(resp: ureq::Response, url: &str) -> Result<serde_json::Value, String> {
    if !HTTP_OK_RANGE.contains(&resp.status()) {
        return Err(format!("{url}: http {}", resp.status()));
    }
    resp.into_json()
        .map_err(|e| format!("{url}: decode json: {e}"))
}

impl ModelCatalog for RemoteModel {
    fn list(&self) -> Result<Vec<ModelEntry>, String> {
        let value = get_json(self.url(MODELS_PATH), self.key().as_deref())?;
        let data = value
            .get("data")
            .and_then(|v| v.as_array())
            .ok_or_else(|| format!("{MODELS_PATH}: expected `data` array"))?;
        let selected = self.selected();
        Ok(data
            .iter()
            .filter_map(|m| m.get("id").and_then(|v| v.as_str()))
            .map(|id| ModelEntry {
                name: id.to_owned(),
                loadable: true,
                bytes: 0,
                engine: OPENAI_ENGINE.to_owned(),
                selected: selected.as_deref() == Some(id),
            })
            .collect())
    }
}

fn chat(
    base: String,
    key: Option<String>,
    model: String,
    prompt: String,
    max_tokens: usize,
) -> Result<GenReply, String> {
    let body = serde_json::json!({
        "model": model,
        "messages": [{ "role": "user", "content": prompt }],
        "max_tokens": max_tokens,
        "stream": false,
    });
    let value = post_json(format!("{base}{CHAT_PATH}"), key.as_deref(), body)?;
    let text = value
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned();
    let usage = value.get("usage");
    let num = |key: &str| {
        usage
            .and_then(|u| u.get(key))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    };
    Ok(GenReply {
        model,
        text,
        stats: GenStats {
            prompt_tokens: num("prompt_tokens") as usize,
            prompt_secs: ZERO_SECS,
            decode_tokens: num("completion_tokens") as usize,
            decode_secs: ZERO_SECS,
        },
    })
}

impl RemoteModel {
    /// One generation on an explicit model (an agent's `local:<model>`),
    /// independent of the server-wide default selection.
    pub fn submit_as(&self, model: &str, prompt: String, max_tokens: usize) -> ReplyRx {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (base, key, model) = (self.base_url(), self.key(), model.to_owned());
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(chat(base, key, model, prompt, max_tokens));
        });
        rx
    }
}

impl Inference for RemoteModel {
    fn submit(&self, prompt: String, max_tokens: usize, _think: bool) -> Result<ReplyRx, String> {
        let model = self.selected().unwrap_or_else(|| DEFAULT_MODEL.to_owned());
        Ok(self.submit_as(&model, prompt, max_tokens))
    }
}

impl ModelSwitch for RemoteModel {
    fn select(&self, name: &str) -> Result<(), String> {
        self.set_selected(Some(name.to_owned()));
        Ok(())
    }

    fn selected(&self) -> Option<String> {
        RemoteModel::selected(self)
    }
}
