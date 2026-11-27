pub mod fetch;
pub mod mcp;
pub mod net_guard;
pub mod task;
pub mod web_search;

/// Agent-timeout for every outbound HTTP call — the tool harness must never
/// hang the agent loop on a dead host.
pub const HTTP_TIMEOUT_SECS: u64 = 30;

/// A shared ureq agent with the harness timeout applied.
pub fn http() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SECS))
        .build()
}

/// Agent for model-chosen URLs: same timeout, but every connection (the
/// first request and each redirect hop) may only reach public addresses.
pub fn public_http() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SECS))
        .resolver(net_guard::resolve_public)
        .build()
}

/// The agent's tool surface: one enum, one dispatch point (no hard-coded
/// call sites per tool).
#[derive(Debug, Clone)]
pub enum Tool {
    Fetch {
        url: String,
    },
    WebSearch {
        query: String,
    },
    CreateCard {
        project_id: i64,
        title: String,
        description: Option<String>,
    },
}

impl Tool {
    pub const fn name(&self) -> &'static str {
        match self {
            Tool::Fetch { .. } => "fetch",
            Tool::WebSearch { .. } => "web_search",
            Tool::CreateCard { .. } => "create_card",
        }
    }

    /// Execute the tool and return its model-facing text output.
    pub fn run(&self) -> Result<String, String> {
        match self {
            Tool::Fetch { url } => fetch::fetch(url),
            Tool::WebSearch { query } => {
                web_search::search(query).map(|r| SearchResultList(r).to_string())
            }
            Tool::CreateCard {
                project_id,
                title,
                description,
            } => task::create_card(
                &task::base_url(),
                task::token().as_deref(),
                &task::NewCard {
                    project_id: *project_id,
                    title: title.clone(),
                    description: description.clone(),
                },
            ),
        }
    }
}

struct SearchResultList(Vec<web_search::SearchResult>);

impl std::fmt::Display for SearchResultList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", web_search::SearchResult::summarize(&self.0))
    }
}
