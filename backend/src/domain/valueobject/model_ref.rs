//! Which model an agent runs on: `provider:model`, e.g. `local:qwen3-8b`,
//! `zai:glm-4.6`, `claude:sonnet`, `codex:gpt-5-codex`.

/// Where a model is served from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    /// Any OpenAI-compatible server: llama.cpp, LM Studio, Ollama, vLLM.
    Local,
    /// z.ai cloud API (API key).
    Zai,
    /// Claude through the `claude` CLI (Claude.ai OAuth login).
    Claude,
    /// OpenAI models through the `codex` CLI (ChatGPT OAuth login).
    Codex,
}

impl ProviderKind {
    pub const ALL: [Self; 4] = [Self::Local, Self::Zai, Self::Claude, Self::Codex];

    pub const fn id(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Zai => "zai",
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub const fn label(&self) -> &'static str {
        match self {
            Self::Local => "Local (llama.cpp · LM Studio)",
            Self::Zai => "z.ai",
            Self::Claude => "Claude (OAuth)",
            Self::Codex => "Codex (OAuth)",
        }
    }

    /// How the provider is reached: `local`, `api` key, or `oauth` login.
    pub const fn auth(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Zai => "api",
            Self::Claude | Self::Codex => "oauth",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id.trim())
    }
}

const SEP: char = ':';

/// A provider-qualified model name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub provider: ProviderKind,
    pub model: String,
}

impl ModelRef {
    pub fn new(provider: ProviderKind, model: &str) -> Self {
        Self {
            provider,
            model: model.trim().to_owned(),
        }
    }

    /// `provider:model`; `None` for a bare legacy name (no known provider
    /// prefix) or an empty model. Model ids may themselves contain `:`
    /// (`local:llama3:8b`) — only the first one separates the provider.
    pub fn parse(text: &str) -> Option<Self> {
        let (prefix, model) = text.trim().split_once(SEP)?;
        let provider = ProviderKind::parse(prefix)?;
        let model = model.trim();
        (!model.is_empty()).then(|| Self::new(provider, model))
    }

    pub fn text(&self) -> String {
        format!("{}{SEP}{}", self.provider.id(), self.model)
    }
}
