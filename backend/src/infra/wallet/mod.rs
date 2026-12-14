//! Agent wallets: keys sealed in Postgres, signing in the backend, never in
//! the sandbox. The sandbox asks through files (`bridge`), the owner answers
//! on the Wallet page, grants cover repeat requests of one task.
//! Model and decoding: `task_rs::wallet`. Docs: `docs/wallet-signing.md`.

pub mod bridge;
pub mod evm;
pub mod keys;
pub mod rpc;
pub mod solana;

use serde_json::{Value, json};
use task_rs::wallet::{Chain, Family, SignKind, SignRequest, b58_encode, b64_decode, b64_encode, evm_message_bytes, json_payload};

/// A new secret for `family`, or the imported one; with its address.
pub fn make_secret(family: Family, import: Option<&str>) -> Result<(Vec<u8>, String), String> {
    let secret = match (family, import.map(str::trim).filter(|s| !s.is_empty())) {
        (Family::Solana, Some(s)) => solana::import(s)?,
        (Family::Evm, Some(s)) => evm::import(s)?,
        (_, None) => keys::random_secret().to_vec(),
    };
    let address = address_of(family, &secret)?;
    Ok((secret, address))
}

pub fn address_of(family: Family, secret: &[u8]) -> Result<String, String> {
    match family {
        Family::Solana => solana::address(secret),
        Family::Evm => evm::address(secret),
    }
}

/// What a signature produced: JSON for the sandbox, and a tx reference
/// (signature / hash) for the history.
#[derive(Debug, Clone)]
pub struct Signed {
    pub result: Value,
    pub tx_ref: Option<String>,
}

/// Sign `req` with `secret` (and send it when asked). Blocking: may call the
/// chain's RPC.
pub fn sign(secret: &[u8], address: &str, req: &SignRequest) -> Result<Signed, String> {
    req.validate()?;
    match req.kind {
        SignKind::SolTransaction => {
            let tx = b64_decode(req.payload.as_str().unwrap_or_default()).ok_or("payload is not base64")?;
            let signed = solana::sign_tx(secret, &tx)?;
            let parsed = task_rs::wallet::parse_sol_tx(&signed)?;
            let slot = parsed.keys.iter().position(|k| k == address).unwrap_or(0);
            let at = parsed.sigs_at + slot * 64;
            let signature = b58_encode(&signed[at..at + 64]);
            let signed_b64 = b64_encode(&signed);
            if req.send {
                let sent = rpc::sol_send(&req.chain, &signed_b64)?;
                return Ok(Signed { result: json!({"signature": sent, "signed_tx": signed_b64}), tx_ref: Some(sent) });
            }
            Ok(Signed { result: json!({"signature": signature, "signed_tx": signed_b64}), tx_ref: Some(signature) })
        }
        SignKind::SolMessage => {
            let msg = b64_decode(req.payload.as_str().unwrap_or_default()).ok_or("payload is not base64")?;
            let sig = solana::sign_message(secret, &msg)?;
            Ok(Signed { result: json!({"signature": b58_encode(&sig), "public_key": address}), tx_ref: None })
        }
        SignKind::EvmPersonalSign => {
            let sig = evm::personal_sign(secret, &evm_message_bytes(&req.payload)?)?;
            Ok(Signed { result: json!({"signature": sig}), tx_ref: None })
        }
        SignKind::EvmTypedData => {
            let sig = evm::sign_typed_data(secret, &json_payload(&req.payload)?)?;
            Ok(Signed { result: json!({"signature": sig}), tx_ref: None })
        }
        SignKind::EvmTransaction => {
            let Chain::Evm { chain_id } = req.chain else {
                return Err("EVM transaction on a non-EVM chain".into());
            };
            let mut tx = json_payload(&req.payload)?;
            if let Some(from) = tx.get("from").and_then(Value::as_str)
                && !from.eq_ignore_ascii_case(address)
            {
                return Err(format!("transaction is from {from}, this wallet is {address}"));
            }
            rpc::evm_fill(&req.chain, address, &mut tx)?;
            let (raw, hash) = evm::sign_tx(secret, chain_id, &tx)?;
            if req.send {
                let sent = rpc::evm_send(&req.chain, &raw)?;
                return Ok(Signed { result: json!({"hash": sent, "raw": raw}), tx_ref: Some(sent) });
            }
            Ok(Signed { result: json!({"hash": hash, "raw": raw}), tx_ref: Some(hash) })
        }
    }
}
