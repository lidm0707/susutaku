//! JSON-RPC to the chains, with the URLs the owner saved
//! (`setting.json` → `wallet.rpc`, map `chain → url`). No built-in URLs:
//! a chain without one can still sign, but cannot send or show a balance.
//! Blocking (ureq): call from `spawn_blocking`.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};
use task_rs::wallet::{Chain, quantity};

use crate::infra::zai::settings::{read_doc, write_doc};

pub const WALLET_SECTION: &str = "wallet";
const RPC_KEY: &str = "rpc";
const RPC_TIMEOUT_SECS: u64 = 20;
/// Headroom on an estimated gas limit (percent).
const GAS_HEADROOM_PCT: u128 = 20;

/// Saved RPC URLs by chain string.
pub fn rpc_urls() -> BTreeMap<String, String> {
    read_doc()
        .get(WALLET_SECTION)
        .and_then(|w| w.get(RPC_KEY))
        .and_then(|r| serde_json::from_value(r.clone()).ok())
        .unwrap_or_default()
}

/// Replace the whole map; chains are validated, blank URLs dropped.
pub fn save_rpc_urls(urls: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>, String> {
    let mut clean = BTreeMap::new();
    for (chain, url) in urls {
        let c = Chain::parse(chain).ok_or_else(|| format!("unknown chain `{chain}`"))?;
        let url = url.trim();
        if url.is_empty() {
            continue;
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(format!("{chain}: RPC URL must start with http:// or https://"));
        }
        clean.insert(c.to_string(), url.to_owned());
    }
    let mut doc = read_doc();
    if !doc.is_object() {
        doc = json!({});
    }
    let section = doc
        .as_object_mut()
        .map(|o| o.entry(WALLET_SECTION).or_insert_with(|| json!({})))
        .ok_or("setting.json is not an object")?;
    section[RPC_KEY] = serde_json::to_value(&clean).map_err(|e| e.to_string())?;
    write_doc(&doc)?;
    Ok(clean)
}

pub fn url_for(chain: &Chain) -> Option<String> {
    rpc_urls().remove(&chain.to_string())
}

fn call(url: &str, method: &str, params: Value) -> Result<Value, String> {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let resp: Value = ureq::post(url)
        .timeout(Duration::from_secs(RPC_TIMEOUT_SECS))
        .send_json(body)
        .map_err(|e| format!("{method}: {e}"))?
        .into_json()
        .map_err(|e| format!("{method}: bad reply: {e}"))?;
    if let Some(err) = resp.get("error") {
        return Err(format!("{method}: {}", err.get("message").and_then(Value::as_str).unwrap_or("rpc error")));
    }
    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
}

fn need_url(chain: &Chain) -> Result<String, String> {
    url_for(chain).ok_or_else(|| format!("no RPC URL for {chain} (Wallet page → wallets)"))
}

/// Native balance (lamports / wei).
pub fn balance(chain: &Chain, address: &str) -> Result<u128, String> {
    let url = need_url(chain)?;
    match chain {
        Chain::Solana { .. } => {
            let r = call(&url, "getBalance", json!([address]))?;
            r.get("value").and_then(Value::as_u64).map(u128::from).ok_or_else(|| "getBalance: no value".into())
        }
        Chain::Evm { .. } => {
            let r = call(&url, "eth_getBalance", json!([address, "latest"]))?;
            task_rs::wallet::be32_to_u128(&quantity(Some(&r))?).ok_or_else(|| "balance too large".into())
        }
    }
}

/// Broadcast a signed Solana transaction; returns its signature.
pub fn sol_send(chain: &Chain, tx_b64: &str) -> Result<String, String> {
    let url = need_url(chain)?;
    let r = call(&url, "sendTransaction", json!([tx_b64, {"encoding": "base64"}]))?;
    r.as_str().map(str::to_owned).ok_or_else(|| "sendTransaction: no signature".into())
}

/// Broadcast a signed EVM transaction; returns its hash.
pub fn evm_send(chain: &Chain, raw: &str) -> Result<String, String> {
    let url = need_url(chain)?;
    let r = call(&url, "eth_sendRawTransaction", json!([raw]))?;
    r.as_str().map(str::to_owned).ok_or_else(|| "eth_sendRawTransaction: no hash".into())
}

fn hex_q(n: u128) -> Value {
    Value::String(format!("0x{n:x}"))
}

fn as_u128(v: &Value) -> Result<u128, String> {
    task_rs::wallet::be32_to_u128(&quantity(Some(v))?).ok_or_else(|| "number too large".into())
}

/// Fill `nonce`, `gas`, `maxFeePerGas`, `maxPriorityFeePerGas` that the
/// page left out. A legacy `gasPrice` becomes both fee fields.
pub fn evm_fill(chain: &Chain, from: &str, tx: &mut Value) -> Result<(), String> {
    let obj = tx.as_object_mut().ok_or("transaction must be an object")?;
    if let Some(gp) = obj.remove("gasPrice") {
        obj.entry("maxFeePerGas").or_insert(gp.clone());
        obj.entry("maxPriorityFeePerGas").or_insert(gp);
    }
    let missing = |o: &serde_json::Map<String, Value>, k: &str| o.get(k).is_none_or(Value::is_null);
    if !crate::infra::wallet::evm::TX_FIELDS.iter().any(|f| missing(obj, f)) {
        return Ok(());
    }
    let url = need_url(chain)?;
    obj.insert("from".into(), Value::String(from.to_owned()));
    if missing(obj, "nonce") {
        let n = call(&url, "eth_getTransactionCount", json!([from, "pending"]))?;
        obj.insert("nonce".into(), n);
    }
    if missing(obj, "gas") {
        let mut probe = obj.clone();
        for k in ["nonce", "gas", "maxFeePerGas", "maxPriorityFeePerGas", "chainId"] {
            probe.remove(k);
        }
        let est = as_u128(&call(&url, "eth_estimateGas", json!([probe]))?)?;
        obj.insert("gas".into(), hex_q(est + est * GAS_HEADROOM_PCT / 100));
    }
    if missing(obj, "maxPriorityFeePerGas") {
        let tip = call(&url, "eth_maxPriorityFeePerGas", json!([])).unwrap_or(Value::String("0x3b9aca00".into()));
        obj.insert("maxPriorityFeePerGas".into(), tip);
    }
    if missing(obj, "maxFeePerGas") {
        let block = call(&url, "eth_getBlockByNumber", json!(["latest", false]))?;
        let base = as_u128(block.get("baseFeePerGas").unwrap_or(&Value::Null))?;
        let tip = as_u128(&obj["maxPriorityFeePerGas"])?;
        obj.insert("maxFeePerGas".into(), hex_q(base * 2 + tip));
    }
    obj.remove("from");
    Ok(())
}
