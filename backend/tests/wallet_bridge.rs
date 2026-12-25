//! The wallet bridge answers where the sandbox looks: `/workspace/.wallet`,
//! which is not the folder the session row names (needs Postgres).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use backend::infra::postgres::Store;
use backend::infra::wallet::{address_of, bridge, keys};
use core_agent::podman::workspace_in;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::{Value, json};
use task_rs::AgentSessionNew;
use task_rs::wallet::{Family, RequestStatus, b58_decode, b64_encode};

const TEXT: &str = "susutaku wallet bridge test";
const SEED: [u8; 32] = [7; 32];

fn read(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_default()).unwrap_or(Value::Null)
}

/// A running session of `agent`, laid out like a real sandbox; returns its
/// `/workspace/.wallet` on the host.
async fn session(store: &Store, root: &Path, kind: &str, key: &str, agent: &str) -> PathBuf {
    let tree = root.join(key.replace('#', "_"));
    let workspace = workspace_in(&tree);
    std::fs::create_dir_all(&workspace).expect("workspace");
    store
        .session_start(&AgentSessionNew {
            kind: kind.into(),
            key: key.into(),
            agent: agent.into(),
            work_tree: tree.to_string_lossy().into_owned(),
            context_path: String::new(),
        })
        .await
        .expect("session");
    workspace.join(bridge::WALLET_DIR)
}

#[tokio::test]
async fn a_sandbox_gets_its_config_and_a_signature_after_approval() {
    // SAFETY: the only test in this binary, set before anything reads it
    unsafe { std::env::set_var(keys::ENV_WALLET_KEY, "11".repeat(32)) };
    let store = Store::connect(Store::default_url()).await.expect("connect");
    let pool = sqlx::PgPool::connect(Store::default_url()).await.expect("pool");
    let agent = format!("wallet-bridge-{}", std::process::id());
    let root = std::env::temp_dir().join(&agent);
    let address = address_of(Family::Solana, &SEED).expect("address");
    let sealed = keys::seal(&SEED, Family::Solana.as_str(), &address).expect("seal");
    store.wallet_insert(&agent, Family::Solana.as_str(), &address, &sealed).await.expect("wallet");

    let card_key = format!("{agent}#9");
    let chat_key = format!("chat:{agent}");
    let card = session(&store, &root, "card", &card_key, &agent).await;
    let chat = session(&store, &root, "chat", &chat_key, &agent).await;
    let mut configs = HashMap::new();
    bridge::scan(&store, &mut configs).await.expect("scan");
    let found: Vec<Value> = [&card, &chat].map(|dir| read(&dir.join("config.json"))["addresses"]["solana"].clone()).into();

    // the sandbox asks, the owner has not answered yet
    let ask = json!({"chain": "solana:devnet", "kind": "sol_message", "payload": b64_encode(TEXT.as_bytes()), "reason": "test"});
    std::fs::create_dir_all(&card).expect("dir");
    std::fs::write(card.join("req-a.json"), ask.to_string()).expect("ask");
    bridge::scan(&store, &mut configs).await.expect("scan");
    let waiting = read(&card.join("res-a.json"));
    if let Some(id) = waiting["request_id"].as_i64() {
        store.wallet_request_decide(id, RequestStatus::Approved, "owner", None).await.expect("approve");
    }
    bridge::scan(&store, &mut configs).await.expect("scan");
    let signed = read(&card.join("res-a.json"));

    // a new run of the same card has a new folder and needs its own config
    store.session_finish(&card_key, None).await.expect("finish");
    let again = session(&store, &root.join("next"), "card", &card_key, &agent).await;
    bridge::scan(&store, &mut configs).await.expect("scan");
    let next = read(&again.join("config.json"));

    for table in ["wallet_signatures", "wallet_requests", "wallets", "agent_sessions"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE agent = $1"))
            .bind(&agent)
            .execute(&pool)
            .await
            .expect("cleanup");
    }
    sqlx::query("DELETE FROM notifications WHERE title = $1")
        .bind(format!("{agent} asks to sign"))
        .execute(&pool)
        .await
        .expect("cleanup");
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(found, vec![json!(address), json!(address)], "card and chat sandboxes see the address");
    assert_eq!(waiting["status"], "pending", "{waiting}");
    assert_eq!(signed["status"], "signed", "{signed}");
    let signature = signed["result"]["signature"].as_str().expect("signature");
    let bytes: [u8; 64] = b58_decode(signature).expect("base58").try_into().expect("64 bytes");
    let public: [u8; 32] = b58_decode(&address).expect("base58").try_into().expect("32 bytes");
    VerifyingKey::from_bytes(&public)
        .expect("key")
        .verify(TEXT.as_bytes(), &Signature::from_bytes(&bytes))
        .expect("the signature is for this text and address");
    assert_eq!(next["addresses"]["solana"], json!(address), "the next run of the card sees it too");
}
