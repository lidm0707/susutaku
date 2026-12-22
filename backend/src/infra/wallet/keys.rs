//! Wallet keys at rest: AES-256-GCM with one master key that never lives in
//! the database or `setting.json`. Master key: `SUSUTAKU_WALLET_KEY` (64 hex
//! chars), else the file `SUSUTAKU_WALLET_KEY_FILE` (default `wallet.key`
//! beside `setting.json`), created 0600 with random bytes on first use.
//! Losing the master key loses every stored wallet.

use std::path::PathBuf;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rand_core::{OsRng, RngCore};

pub const ENV_WALLET_KEY: &str = "SUSUTAKU_WALLET_KEY";
pub const ENV_WALLET_KEY_FILE: &str = "SUSUTAKU_WALLET_KEY_FILE";
const DEFAULT_KEY_FILE: &str = "wallet.key";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
/// Associated data prefix: a sealed key only opens for its own wallet.
const AAD_PREFIX: &str = "susutaku-wallet:";

fn key_file() -> PathBuf {
    std::env::var_os(ENV_WALLET_KEY_FILE).map_or_else(|| PathBuf::from(DEFAULT_KEY_FILE), PathBuf::from)
}

fn master_key() -> Result<[u8; KEY_LEN], String> {
    if let Ok(hex) = std::env::var(ENV_WALLET_KEY) {
        return parse_key(&hex).ok_or_else(|| format!("{ENV_WALLET_KEY} must be {} hex chars", KEY_LEN * 2));
    }
    let path = key_file();
    match std::fs::read_to_string(&path) {
        Ok(s) => parse_key(&s).ok_or_else(|| format!("{} is not a wallet key", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => create_key_file(&path),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn parse_key(s: &str) -> Option<[u8; KEY_LEN]> {
    task_rs::wallet::hex_decode(s.trim())?.try_into().ok()
}

fn create_key_file(path: &PathBuf) -> Result<[u8; KEY_LEN], String> {
    use std::io::Write;
    let mut key = [0u8; KEY_LEN];
    OsRng.fill_bytes(&mut key);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    f.write_all(task_rs::wallet::hex_lower(&key).as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    tracing::info!("created wallet master key {}", path.display());
    Ok(key)
}

fn aad(family: &str, address: &str) -> Vec<u8> {
    format!("{AAD_PREFIX}{family}:{address}").into_bytes()
}

/// `nonce || ciphertext` of `secret`, bound to the wallet's family + address.
pub fn seal(secret: &[u8], family: &str, address: &str) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(&master_key()?).map_err(|e| e.to_string())?;
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: secret, aad: &aad(family, address) })
        .map_err(|_| "cannot seal wallet key".to_owned())?;
    Ok([nonce.as_slice(), &ct].concat())
}

pub fn open(sealed: &[u8], family: &str, address: &str) -> Result<Vec<u8>, String> {
    if sealed.len() <= NONCE_LEN {
        return Err("sealed key is too short".into());
    }
    let cipher = Aes256Gcm::new_from_slice(&master_key()?).map_err(|e| e.to_string())?;
    let (nonce, ct) = sealed.split_at(NONCE_LEN);
    cipher
        .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: &aad(family, address) })
        .map_err(|_| "cannot open wallet key (wrong master key?)".to_owned())
}

/// Fresh random secret bytes.
pub fn random_secret() -> [u8; KEY_LEN] {
    let mut s = [0u8; KEY_LEN];
    OsRng.fill_bytes(&mut s);
    s
}
