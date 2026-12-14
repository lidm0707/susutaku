//! Solana signing (ed25519). The secret is the 32-byte seed.

use ed25519_dalek::{Signer, SigningKey};
use task_rs::wallet::{b58_decode, b58_encode, parse_sol_tx};

const SEED_LEN: usize = 32;
/// Phantom / solana-keygen export: seed followed by the public key.
const KEYPAIR_LEN: usize = 64;
const SIG_LEN: usize = 64;

pub fn address(seed: &[u8]) -> Result<String, String> {
    Ok(b58_encode(signing_key(seed)?.verifying_key().as_bytes()))
}

fn signing_key(seed: &[u8]) -> Result<SigningKey, String> {
    let seed: [u8; SEED_LEN] = seed.try_into().map_err(|_| "Solana secret must be 32 bytes".to_owned())?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Seed from an imported secret: base58 (64-byte keypair or 32-byte seed)
/// or a JSON byte array (solana-keygen file).
pub fn import(secret: &str) -> Result<Vec<u8>, String> {
    let s = secret.trim();
    let bytes = if s.starts_with('[') {
        serde_json::from_str::<Vec<u8>>(s).map_err(|_| "not a JSON byte array".to_owned())?
    } else {
        b58_decode(s).ok_or("not base58")?
    };
    match bytes.len() {
        SEED_LEN => Ok(bytes),
        KEYPAIR_LEN => {
            let seed = bytes[..SEED_LEN].to_vec();
            let derived = signing_key(&seed)?.verifying_key().to_bytes();
            if derived[..] != bytes[SEED_LEN..] {
                return Err("keypair public half does not match its secret".into());
            }
            Ok(seed)
        }
        n => Err(format!("expected 32 or 64 bytes, got {n}")),
    }
}

/// Fill our signature slot of a serialized transaction.
pub fn sign_tx(seed: &[u8], tx: &[u8]) -> Result<Vec<u8>, String> {
    let key = signing_key(seed)?;
    let me = b58_encode(key.verifying_key().as_bytes());
    let parsed = parse_sol_tx(tx)?;
    let slot = parsed
        .keys
        .iter()
        .take(parsed.sig_count)
        .position(|k| *k == me)
        .ok_or_else(|| format!("this transaction does not need a signature from {me}"))?;
    let sig = key.sign(&tx[parsed.message_at..]);
    let mut out = tx.to_vec();
    let at = parsed.sigs_at + slot * SIG_LEN;
    out[at..at + SIG_LEN].copy_from_slice(&sig.to_bytes());
    Ok(out)
}

pub fn sign_message(seed: &[u8], msg: &[u8]) -> Result<[u8; SIG_LEN], String> {
    Ok(signing_key(seed)?.sign(msg).to_bytes())
}
