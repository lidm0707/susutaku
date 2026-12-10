//! Integration test: per-agent sandbox env against a live Postgres, plus
//! the prompt hint (names only).

use backend::app::card_run::{ENV_HINT_PREFIX, env_hint};
use backend::infra::postgres::Store;
use task_rs::{AgentConfigRow, AgentEnv, AgentEnvInput, AgentEnvVar, ENV_EMPTY_JSON, StoreError};

const TEST_AGENT: &str = "test-agent-env";
const SECRET_VALUE: &str = "s3cret-value";

fn env_of(vars: &[(&str, &str, bool)]) -> AgentEnv {
    AgentEnv::default()
        .replaced_by(
            vars.iter()
                .map(|(name, value, secret)| AgentEnvInput {
                    name: (*name).to_owned(),
                    value: Some((*value).to_owned()),
                    secret: *secret,
                })
                .collect(),
        )
        .expect("valid env")
}

#[tokio::test]
async fn agent_env_is_stored_and_survives_a_config_update() {
    let store = Store::connect(Store::default_url()).await.expect("connect");
    for row in store.list_agents().await.expect("list agents") {
        if row.name == TEST_AGENT {
            let _ = store.remove_agent(row.id).await;
        }
    }
    let cfg = AgentConfigRow {
        id: 0,
        name: TEST_AGENT.into(),
        model: String::new(),
        persona: String::new(),
        prompt: String::new(),
        output: String::new(),
        allowed_tools: vec![],
        receive_images: true,
        thinking: "off".into(),
        ctx_limit: 32000,
        ctx_policy: "compact".into(),
        permissions: None,
        env: ENV_EMPTY_JSON.into(),
    };
    let id = store.create_agent(&cfg).await.expect("create agent");
    let fresh = store.agent_by_name(TEST_AGENT).await.expect("read").expect("row");
    assert!(fresh.env().is_empty());

    let env = env_of(&[("API_URL", "https://example.test", false), ("API_KEY", SECRET_VALUE, true)]);
    store.set_agent_env(id, &env.to_json()).await.expect("set env");

    // A normal config save must not touch the env column.
    store
        .update_agent(task_rs::AgentConfigUpdate {
            id,
            name: TEST_AGENT,
            model: "m",
            persona: "",
            prompt: "",
            output: "",
            allowed_tools: &[],
            receive_images: true,
            thinking: "off",
            ctx_limit: 32000,
            ctx_policy: "compact",
            permissions: "",
        })
        .await
        .expect("update agent");
    let row = store.agent_by_name(TEST_AGENT).await.expect("read").expect("row");
    assert_eq!(row.env(), env);
    assert_eq!(
        row.env().vars()[1],
        AgentEnvVar {
            name: "API_KEY".into(),
            value: SECRET_VALUE.into(),
            secret: true,
        }
    );
    // The row never serializes its env (secrets stay server-side).
    let json = serde_json::to_string(&row).expect("serialize row");
    assert!(!json.contains(SECRET_VALUE));

    store.remove_agent(id).await.expect("remove agent");
    assert!(matches!(
        store.set_agent_env(id, ENV_EMPTY_JSON).await,
        Err(StoreError::NoSuchAgent)
    ));
}

#[test]
fn env_hint_names_variables_but_never_values() {
    assert!(env_hint(&AgentEnv::default()).is_empty());
    let hint = env_hint(&env_of(&[("API_KEY", SECRET_VALUE, true), ("REGION", "ap", false)]));
    assert!(hint.starts_with(ENV_HINT_PREFIX));
    assert!(hint.contains("API_KEY, REGION"));
    assert!(!hint.contains(SECRET_VALUE));
}
