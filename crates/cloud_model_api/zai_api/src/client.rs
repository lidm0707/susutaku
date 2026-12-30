use std::env;
use std::io::BufRead;

use ai_interface_layer::error::AiError;
use ai_interface_layer::provider::{ChatProvider, NamedProvider};
use ai_interface_layer::request::ChatRequest;
use ai_interface_layer::response::ChatResponse;
use serde_json::json;

pub const GENERIC_BASE_URL: &str = "https://api.z.ai/api/paas/v4/chat/completions";
pub const CODING_BASE_URL: &str = "https://api.z.ai/api/coding/paas/v4/chat/completions";
pub const BEARER_SCHEME: &str = "Bearer ";
pub const ENV_API_KEY: &str = "ZAI_API_KEY";
pub const PROVIDER_NAME: &str = "zai";
pub const DEFAULT_MODEL: &str = "glm-4.6";
pub const AUTH_HEADER: &str = "Authorization";
pub const BEARER_PREFIX: &str = "Bearer ";
pub const CONTENT_TYPE: &str = "Content-Type";
pub const JSON_CONTENT_TYPE: &str = "application/json";
pub const CHOICES_FIELD: &str = "choices";
pub const MESSAGE_FIELD: &str = "message";
pub const CONTENT_FIELD: &str = "content";
pub const MAX_TOKENS_FIELD: &str = "max_tokens";
pub const STREAM_FIELD: &str = "stream";
pub const STREAM_OPTIONS_FIELD: &str = "stream_options";
pub const INCLUDE_USAGE_FIELD: &str = "include_usage";
pub const SSE_DATA_PREFIX: &str = "data:";
pub const SSE_DONE_MARKER: &str = "[DONE]";
pub const EMPTY_BODY_NOTE: &str = "<unreadable body>";
/// Whole-request bound for one-shot (non-streamed) calls. Never set on a
/// streamed call: ureq's request timeout also covers reading the body, so it
/// cut every streamed reply at 5 minutes ("timed out reading response") —
/// card 36's 35k-char page needs longer than that.
pub const REQUEST_TIMEOUT_SECS: u64 = 300;
/// Bound on establishing the TCP/TLS connection: a black-holed host must
/// fail fast with a clear error instead of stalling the whole request slot.
pub const CONNECT_TIMEOUT_SECS: u64 = 10;
/// Max gap between SSE bytes: a streamed call has no whole-request bound
/// (a long reply that keeps producing text may take as long as it needs),
/// so this is what fails a stalled stream.
pub const STREAM_READ_TIMEOUT_SECS: u64 = 180;

/// The time limits a client uses; the defaults are the constants above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    pub connect: std::time::Duration,
    /// Whole request, one-shot calls only.
    pub request: std::time::Duration,
    /// Longest silence between bytes of a streamed reply.
    pub stream_gap: std::time::Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: std::time::Duration::from_secs(CONNECT_TIMEOUT_SECS),
            request: std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS),
            stream_gap: std::time::Duration::from_secs(STREAM_READ_TIMEOUT_SECS),
        }
    }
}
/// Proxy env vars consulted for the zai endpoint, in priority order. ureq
/// does not read these itself — without this the backend bypasses a proxy
/// the browser uses, and z.ai connections black-hole (connect ok, no
/// response headers).
pub const ENV_PROXIES: [&str; 3] = ["SUSUTAKU_PROXY", "HTTPS_PROXY", "https_proxy"];

/// Proxy for one request: the per-client override from settings, falling
/// back to the environment (SUSUTAKU_PROXY / HTTPS_PROXY / https_proxy).
fn request_proxy(client: &ZaiClient) -> Option<ureq::Proxy> {
    client
        .proxy
        .as_deref()
        .and_then(|url| ureq::Proxy::new(url).ok())
        .or_else(env_proxy)
}

/// Proxy from the environment, if any of the supported vars is set.
fn env_proxy() -> Option<ureq::Proxy> {
    ENV_PROXIES.iter().find_map(|name| {
        env::var(name)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .and_then(|url| ureq::Proxy::new(url.as_str()).ok())
    })
}

/// Which z.ai endpoint a key works against: coding-plan keys only accept
/// `/api/coding/paas/v4`, regular api keys only `/api/paas/v4`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Endpoint {
    #[default]
    Coding,
    Generic,
}

impl Endpoint {
    pub fn url(self) -> &'static str {
        match self {
            Endpoint::Coding => CODING_BASE_URL,
            Endpoint::Generic => GENERIC_BASE_URL,
        }
    }
}

/// Accepts keys pasted with or without the `Bearer ` scheme prefix.
pub fn strip_bearer_scheme(key: &str) -> &str {
    key.strip_prefix(BEARER_SCHEME).unwrap_or(key).trim()
}

pub struct ZaiClient {
    api_key: String,
    model: String,
    endpoint: Endpoint,
    /// Proxy URL from settings (`zai.proxy` in setting.json); beats the env.
    proxy: Option<String>,
    /// Chat-completions URL used instead of the endpoint's (tests, gateways).
    url: Option<String>,
    timeouts: Timeouts,
}

impl ZaiClient {
    /// Explicit key + model (e.g. from a settings file).
    pub fn from_key(api_key: &str, model: &str) -> Self {
        Self {
            api_key: strip_bearer_scheme(api_key).to_string(),
            model: model.to_string(),
            endpoint: Endpoint::default(),
            proxy: None,
            url: None,
            timeouts: Timeouts::default(),
        }
    }

    /// Key comes from the environment; never hardcoded.
    pub fn from_env() -> Result<Self, AiError> {
        let api_key = env::var(ENV_API_KEY)
            .map_err(|_| AiError::MissingApiKey(ENV_API_KEY))?
            .trim()
            .to_string();
        if api_key.is_empty() {
            return Err(AiError::MissingApiKey(ENV_API_KEY));
        }
        Ok(Self::from_key(&api_key, DEFAULT_MODEL))
    }

    pub fn with_model(mut self, model: &str) -> Self {
        self.model = model.to_string();
        self
    }

    pub fn with_endpoint(mut self, endpoint: Endpoint) -> Self {
        self.endpoint = endpoint;
        self
    }

    /// Send chat completions to `url` instead of the endpoint's.
    pub fn with_url(mut self, url: &str) -> Self {
        self.url = Some(url.to_string());
        self
    }

    pub fn with_timeouts(mut self, timeouts: Timeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    fn url(&self) -> &str {
        self.url.as_deref().unwrap_or(self.endpoint.url())
    }

    /// Proxy URL for all requests of this client (invalid urls are ignored,
    /// the env vars stay as fallback).
    pub fn with_proxy(mut self, url: &str) -> Self {
        self.proxy = Some(url.trim().to_string()).filter(|s| !s.is_empty());
        self
    }

    /// Same, but `None` leaves the client unchanged.
    pub fn with_proxy_opt(self, url: Option<&str>) -> Self {
        match url {
            Some(url) => self.with_proxy(url),
            None => self,
        }
    }

    /// The configured proxy url, if any (test/visibility accessor).
    pub fn proxy_url(&self) -> Option<&str> {
        self.proxy.as_deref()
    }

    /// Fill in the concrete model when the request leaves it unset.
    fn effective_model<'a>(&'a self, request: &'a ChatRequest) -> &'a str {
        if request.model.is_empty() {
            &self.model
        } else {
            &request.model
        }
    }

    fn send(&self, body: &str) -> Result<String, AiError> {
        self.post(&self.plain_agent(), body, Some(self.timeouts.request))?
            .into_string()
            .map_err(|e| AiError::Http(e.to_string()))
    }

    fn plain_agent(&self) -> ureq::Agent {
        let mut builder = ureq::AgentBuilder::new().timeout_connect(self.timeouts.connect);
        if let Some(proxy) = request_proxy(self) {
            builder = builder.proxy(proxy);
        }
        builder.build()
    }

    /// Agent whose socket reads time out after `stream_gap` of silence: the
    /// only bound on a streamed call, so a stalled SSE stream still fails
    /// while a long one that keeps sending text runs to the end.
    fn streaming_agent(&self) -> ureq::Agent {
        let mut builder = ureq::AgentBuilder::new()
            .timeout_connect(self.timeouts.connect)
            .timeout_read(self.timeouts.stream_gap);
        if let Some(proxy) = request_proxy(self) {
            builder = builder.proxy(proxy);
        }
        builder.build()
    }

    /// `whole` bounds the entire call, body included: one-shot calls only.
    fn post(
        &self,
        agent: &ureq::Agent,
        body: &str,
        whole: Option<std::time::Duration>,
    ) -> Result<ureq::Response, AiError> {
        let mut req = agent.post(self.url());
        if let Some(t) = whole {
            req = req.timeout(t);
        }
        req.set(CONTENT_TYPE, JSON_CONTENT_TYPE)
            .set(AUTH_HEADER, &format!("{BEARER_PREFIX}{}", self.api_key))
            .send_string(body)
            .map_err(|e| match e {
                ureq::Error::Status(code, response) => AiError::Status(
                    code,
                    response
                        .into_string()
                        .unwrap_or_else(|_| EMPTY_BODY_NOTE.to_string()),
                ),
                other => AiError::Http(other.to_string()),
            })
    }

    /// OpenAI-compatible SSE stream of content deltas. The request sets
    /// `"stream": true` and the caller iterates `DeltaStream` as tokens arrive.
    fn send_stream(&self, body: &str) -> Result<DeltaStream, AiError> {
        let reader = self.post(&self.streaming_agent(), body, None)?.into_reader();
        Ok(DeltaStream {
            reader: std::io::BufReader::new(Box::new(reader)),
            done: false,
            usage: None,
        })
    }

    fn request_body(&self, request: &ChatRequest, stream: bool) -> String {
        let mut body = json!({
            "model": self.effective_model(request),
            "messages": crate::parse::messages_value(request),
            "temperature": request.temperature,
            STREAM_FIELD: stream,
        });
        if let Some(max) = request.max_tokens {
            body[MAX_TOKENS_FIELD] = json!(max);
        }
        if stream {
            body[STREAM_OPTIONS_FIELD] = json!({ INCLUDE_USAGE_FIELD: true });
        }
        body.to_string()
    }
}

/// Iterator over content deltas of an SSE completion stream. Yields only the
/// non-empty `choices[0].delta.content` strings; ends on `data: [DONE]`.
pub struct DeltaStream {
    reader: std::io::BufReader<Box<dyn std::io::Read + Send + Sync>>,
    done: bool,
    usage: Option<crate::parse::Usage>,
}

impl Iterator for DeltaStream {
    type Item = Result<String, AiError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.done {
                return None;
            }
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => self.done = true,
                Ok(_) => {
                    let line = line.trim_end_matches(['\n', '\r']);
                    let Some(payload) = line.strip_prefix(SSE_DATA_PREFIX) else {
                        continue;
                    };
                    let payload = payload.trim();
                    if payload == SSE_DONE_MARKER {
                        self.done = true;
                    } else {
                        if let Some(u) = crate::parse::extract_usage(payload) {
                            self.usage = Some(u);
                        }
                        if let Some(delta) = crate::parse::extract_delta(payload) {
                            return Some(Ok(delta));
                        }
                    }
                }
                Err(e) => {
                    self.done = true;
                    return Some(Err(AiError::Http(e.to_string())));
                }
            }
        }
    }
}

impl DeltaStream {
    /// Usage from the final chunk, when the endpoint reported it.
    pub fn usage(&self) -> Option<crate::parse::Usage> {
        self.usage
    }
}

impl NamedProvider for ZaiClient {
    fn name(&self) -> &'static str {
        PROVIDER_NAME
    }

    fn default_model(&self) -> &'static str {
        DEFAULT_MODEL
    }
}

impl ChatProvider for ZaiClient {
    fn complete(&self, request: &ChatRequest) -> Result<ChatResponse, AiError> {
        let raw = self.send(&self.request_body(request, false))?;
        let content = crate::parse::extract_content(&raw)?;
        Ok(ChatResponse { content })
    }
}

impl ZaiClient {
    /// Streamed variant of [`ChatProvider::complete`]: returns an iterator of
    /// content deltas instead of waiting for the full body.
    pub fn complete_stream(&self, request: &ChatRequest) -> Result<DeltaStream, AiError> {
        self.send_stream(&self.request_body(request, true))
    }
}
