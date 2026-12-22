//! One registry for every model provider. An agent's `model` is a
//! `provider:model` reference ([`ModelRef`]); the registry turns it into an
//! inference engine and lists what each provider offers, with its status.
//!
//! - `local:<id>`  — OpenAI-compatible server (llama.cpp, LM Studio, Ollama)
//! - `zai:<id>`    — z.ai cloud API (API key in Settings)
//! - `claude:<id>` — `claude` CLI with the Claude.ai OAuth login
//! - `codex:<id>`  — `codex` CLI with the ChatGPT OAuth login (runs sandboxed)
//!
//! Bare legacy names (no provider prefix) still resolve: a z.ai model name
//! routes to z.ai, anything else falls back to the shared local engine.

use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;

use crate::domain::{ModelRef, ProviderKind, ReplyRx};
use crate::infra::cli_child::ChildSlot;
use crate::infra::model_client::{ModelCatalog, RemoteModel};
use crate::infra::zai::chat::ZaiEngine;
use crate::infra::zai::settings::SettingsState;
use crate::port::outbound::{Inference, ModelEngines};

/// Model aliases the `claude` CLI accepts for `--model`.
pub const CLAUDE_MODELS: [&str; 3] = ["sonnet", "opus", "haiku"];

pub struct ProviderRegistry {
    local: Arc<RemoteModel>,
    /// Work tree codex sandboxes run in.
    codex_workspace: PathBuf,
}

impl ProviderRegistry {
    pub fn new(local: Arc<RemoteModel>, codex_workspace: PathBuf) -> Self {
        Self {
            local,
            codex_workspace,
        }
    }

    /// Engine for a provider-qualified reference.
    pub fn engine(&self, r: &ModelRef) -> Arc<dyn Inference> {
        match r.provider {
            ProviderKind::Local => Arc::new(LocalEngine {
                client: Arc::clone(&self.local),
                model: r.model.clone(),
            }),
            // z.ai settings are re-read per engine so key/model edits apply
            // without a restart.
            ProviderKind::Zai => Arc::new(ZaiEngine::new(
                Arc::new(SettingsState::load()),
                Some(r.model.clone()),
            )),
            ProviderKind::Claude => Arc::new(ClaudeEngine {
                model: r.model.clone(),
            }),
            ProviderKind::Codex => Arc::new(CodexEngine {
                model: r.model.clone(),
                work_tree: self.codex_workspace.clone(),
            }),
        }
    }

    /// Every provider with its status and models, for pickers and Settings.
    pub fn list(&self) -> Vec<ProviderInfo> {
        ProviderKind::ALL
            .into_iter()
            .map(|p| self.describe(p))
            .collect()
    }

    fn describe(&self, p: ProviderKind) -> ProviderInfo {
        let (ready, status, models) = match p {
            ProviderKind::Local => match self.local.list() {
                Ok(models) => {
                    let n = models.len();
                    (
                        n > 0,
                        format!("{} · {n} model{}", self.local_url(), plural(n)),
                        models.into_iter().map(|m| m.name).collect(),
                    )
                }
                Err(e) => (false, format!("unreachable: {e}"), Vec::new()),
            },
            ProviderKind::Zai => {
                let zai = SettingsState::load().zai();
                let mut models: Vec<String> = zai.models.iter().map(|m| m.model.clone()).collect();
                if let Some(m) = zai.model.filter(|m| !models.contains(m)) {
                    models.insert(0, m);
                }
                let keyed = zai.api_key.is_some() || zai.models.iter().any(|m| m.api_key.is_some());
                let status = if keyed { "api key set" } else { "no api key" };
                (keyed && !models.is_empty(), status.to_owned(), models)
            }
            ProviderKind::Claude => {
                let status = claude_cli::check(&crate::infra::claude::auth::claude_home());
                (
                    status == claude_cli::AuthStatus::LoggedIn,
                    auth_label(
                        status == claude_cli::AuthStatus::LoggedIn,
                        status == claude_cli::AuthStatus::Expired,
                    ),
                    CLAUDE_MODELS.map(str::to_owned).to_vec(),
                )
            }
            ProviderKind::Codex => {
                let home = crate::infra::codex::auth::codex_home();
                let status = codex_cli::check(&home);
                (
                    status == codex_cli::AuthStatus::LoggedIn,
                    auth_label(
                        status == codex_cli::AuthStatus::LoggedIn,
                        status == codex_cli::AuthStatus::Expired,
                    ),
                    codex_cli::list_models(&home)
                        .into_iter()
                        .map(|m| m.slug)
                        .collect(),
                )
            }
        };
        ProviderInfo {
            id: p.id(),
            label: p.label(),
            auth: p.auth(),
            ready,
            status,
            models: models
                .into_iter()
                .map(|m| ModelOption {
                    value: ModelRef::new(p, &m).text(),
                    name: m,
                })
                .collect(),
        }
    }

    fn local_url(&self) -> String {
        crate::port::outbound::ModelEndpoint::base_url(self.local.as_ref())
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn auth_label(logged_in: bool, expired: bool) -> String {
    match (logged_in, expired) {
        (true, _) => "logged in",
        (false, true) => "login expired",
        (false, false) => "not logged in",
    }
    .to_owned()
}

impl ModelEngines for ProviderRegistry {
    fn engine_for(&self, model: &str) -> Option<Arc<dyn Inference>> {
        let name = model.trim();
        if name.is_empty() {
            return None;
        }
        if let Some(r) = ModelRef::parse(name) {
            return Some(self.engine(&r));
        }
        // legacy bare name: a known z.ai model keeps routing to z.ai;
        // anything else uses the caller's shared (local) engine
        let zai = SettingsState::load().zai();
        let is_zai =
            zai.model.as_deref() == Some(name) || zai.models.iter().any(|m| m.model == name);
        is_zai.then(|| self.engine(&ModelRef::new(ProviderKind::Zai, name)))
    }
}

/// One provider as shown in pickers and Settings.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ProviderInfo {
    pub id: &'static str,
    pub label: &'static str,
    /// `local`, `api` (key) or `oauth` (login).
    pub auth: &'static str,
    /// Configured and reachable / logged in.
    pub ready: bool,
    pub status: String,
    pub models: Vec<ModelOption>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ModelOption {
    /// What an agent stores: `provider:model`.
    pub value: String,
    pub name: String,
}

/// A local OpenAI-compatible model pinned to one model id.
struct LocalEngine {
    client: Arc<RemoteModel>,
    model: String,
}

impl Inference for LocalEngine {
    fn submit(&self, prompt: String, max_tokens: usize, _think: bool) -> Result<ReplyRx, String> {
        Ok(self.client.submit_as(&self.model, prompt, max_tokens))
    }
}

/// Claude through the `claude` CLI (one-shot `-p` turn).
struct ClaudeEngine {
    model: String,
}

impl Inference for ClaudeEngine {
    fn submit(&self, prompt: String, _max_tokens: usize, _think: bool) -> Result<ReplyRx, String> {
        let model = self.model.clone();
        Ok(blocking_reply(model.clone(), move |slot| {
            crate::infra::claude::chat::chat_in(&prompt, Some(&model), slot)
        }))
    }
}

/// OpenAI models through the `codex` CLI, run inside a podman sandbox.
struct CodexEngine {
    model: String,
    work_tree: PathBuf,
}

impl Inference for CodexEngine {
    fn submit(&self, prompt: String, _max_tokens: usize, _think: bool) -> Result<ReplyRx, String> {
        let (model, work_tree) = (self.model.clone(), self.work_tree.clone());
        // runs as `podman` in a throwaway sandbox: no host child to kill
        Ok(blocking_reply(model.clone(), move |_slot| {
            crate::infra::codex::chat::chat(&prompt, Some(&model), &work_tree)
        }))
    }
}

/// Run a blocking text-returning call and deliver it as a generation reply
/// (CLI providers report no token stats). When the caller drops the reply
/// receiver (turn timeout, cancelled run) the CLI child held in the slot is
/// killed instead of running on beside the next attempt.
fn blocking_reply(
    model: String,
    call: impl FnOnce(&ChildSlot) -> Result<String, String> + Send + 'static,
) -> ReplyRx {
    let (mut tx, rx) = tokio::sync::oneshot::channel();
    let (done_tx, mut done_rx) = tokio::sync::oneshot::channel();
    let slot = ChildSlot::default();
    let worker = slot.clone();
    tokio::task::spawn_blocking(move || {
        let _ = done_tx.send(call(&worker));
    });
    tokio::spawn(async move {
        let finished = tokio::select! {
            done = &mut done_rx => Some(done),
            () = tx.closed() => None,
        };
        match finished {
            Some(done) => {
                let reply = done
                    .unwrap_or_else(|_| Err(NOTE_CLI_WORKER_GONE.to_owned()))
                    .map(|text| crate::domain::GenReply {
                        model,
                        text,
                        stats: crate::domain::GenStats::default(),
                    });
                let _ = tx.send(reply);
            }
            None => slot.kill(),
        }
    });
    rx
}

const NOTE_CLI_WORKER_GONE: &str = "cli turn worker stopped without a reply";
