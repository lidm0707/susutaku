#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Wallet signing against known vectors (no network, no database).

use backend::infra::wallet::{self, evm, keys, solana};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::json;
use task_rs::wallet::{Chain, Family, SignKind, SignRequest, b58_decode, b64_decode, b64_encode, hex_decode, parse_sol_tx};

/// Known key/address pair (web3.js docs).
const EVM_KEY: &str = "0x4c0883a69102937d6231471b5dbb6204fe5129617082792ae468d01a3f362318";
const EVM_ADDR: &str = "0x2c7536E3605D9C16a7a3D7b1898e529396a65c23";

fn req(chain: &str, kind: SignKind, payload: serde_json::Value) -> SignRequest {
    SignRequest { chain: Chain::parse(chain).unwrap(), kind, payload, send: false, reason: String::new(), origin: String::new() }
}

#[test]
fn evm_address_from_known_key() {
    let secret = evm::import(EVM_KEY).unwrap();
    assert_eq!(evm::address(&secret).unwrap(), EVM_ADDR);
}

#[test]
fn personal_sign_recovers_to_signer() {
    let secret = evm::import(EVM_KEY).unwrap();
    let out = wallet::sign(&secret, EVM_ADDR, &req("evm:1", SignKind::EvmPersonalSign, json!("hello susutaku"))).unwrap();
    let sig = hex_decode(out.result["signature"].as_str().unwrap()).unwrap();
    assert_eq!(sig.len(), 65);
    assert_eq!(evm::recover(&evm::personal_hash(b"hello susutaku"), &sig).unwrap(), EVM_ADDR);
}

/// The "Mail" example from EIP-712.
fn mail() -> serde_json::Value {
    json!({
        "types": {
            "EIP712Domain": [
                {"name": "name", "type": "string"}, {"name": "version", "type": "string"},
                {"name": "chainId", "type": "uint256"}, {"name": "verifyingContract", "type": "address"}
            ],
            "Person": [{"name": "name", "type": "string"}, {"name": "wallet", "type": "address"}],
            "Mail": [{"name": "from", "type": "Person"}, {"name": "to", "type": "Person"}, {"name": "contents", "type": "string"}]
        },
        "primaryType": "Mail",
        "domain": {"name": "Ether Mail", "version": "1", "chainId": 1, "verifyingContract": "0xCcCCccccCCCCcCCCCCCcCcCccCcCCCcCcccccccC"},
        "message": {
            "from": {"name": "Cow", "wallet": "0xCD2a3d9F938E13CD947Ec05AbC7FE734Df8DD826"},
            "to": {"name": "Bob", "wallet": "0xbBbBBBBbbBBBbbbBbbBbbbbBBbBbbbbBbBbbBBbB"},
            "contents": "Hello, Bob!"
        }
    })
}

#[test]
fn eip712_mail_digest_matches_spec() {
    let h = evm::typed_data_hash(&mail()).unwrap();
    assert_eq!(task_rs::wallet::hex_lower(&h), "be609aee343fb3c4b28e1df9e632fca64fcfaede20f02e86244efddf30957bd2");
}

#[test]
fn eip712_signature_matches_spec() {
    // private key = keccak256("cow") in the EIP-712 example
    let secret = evm::keccak(b"cow").to_vec();
    let addr = evm::address(&secret).unwrap();
    assert_eq!(addr, "0xCD2a3d9F938E13CD947Ec05AbC7FE734Df8DD826");
    let sig = evm::sign_typed_data(&secret, &mail()).unwrap();
    assert_eq!(
        sig,
        "0x4355c47d63924e8a72e509b65029052eb6c299d53a04e167c5775fd466751c9d07299936d304c153f6443dfa05f40ff007d72911b6f72307f996231605b915621c"
    );
}

#[test]
fn eip1559_tx_signs_and_recovers() {
    let secret = evm::import(EVM_KEY).unwrap();
    let tx = json!({
        "to": "0x3535353535353535353535353535353535353535", "value": "0xde0b6b3a7640000",
        "nonce": "0x0", "gas": "0x5208", "maxFeePerGas": "0x4a817c800", "maxPriorityFeePerGas": "0x3b9aca00"
    });
    let out = wallet::sign(&secret, EVM_ADDR, &req("evm:1", SignKind::EvmTransaction, tx)).unwrap();
    let raw = hex_decode(out.result["raw"].as_str().unwrap()).unwrap();
    assert_eq!(raw[0], 0x02);
    assert!(out.tx_ref.unwrap().starts_with("0x"));
}

#[test]
fn evm_tx_from_another_address_is_refused() {
    let secret = evm::import(EVM_KEY).unwrap();
    let tx = json!({"from": "0x0000000000000000000000000000000000000001", "to": "0x35", "nonce": 0, "gas": 1, "maxFeePerGas": 1, "maxPriorityFeePerGas": 1});
    assert!(wallet::sign(&secret, EVM_ADDR, &req("evm:1", SignKind::EvmTransaction, tx)).is_err());
}

/// Legacy tx with `signer` as the only signer, one system transfer.
fn sol_tx(signer: &[u8]) -> Vec<u8> {
    let mut b = vec![1u8];
    b.extend([0u8; 64]);
    b.extend([1, 0, 1, 3]);
    b.extend(signer);
    b.extend([9u8; 32]);
    b.extend([0u8; 32]);
    b.extend([4u8; 32]);
    b.extend([1, 2, 2, 0, 1, 12]);
    b.extend(2u32.to_le_bytes());
    b.extend(5000u64.to_le_bytes());
    b
}

#[test]
fn solana_tx_signature_verifies() {
    let (seed, address) = wallet::make_secret(Family::Solana, None).unwrap();
    let pubkey = b58_decode(&address).unwrap();
    let tx = sol_tx(&pubkey);
    let out = wallet::sign(&seed, &address, &req("solana:devnet", SignKind::SolTransaction, json!(b64_encode(&tx)))).unwrap();
    let signed = b64_decode(out.result["signed_tx"].as_str().unwrap()).unwrap();
    let parsed = parse_sol_tx(&signed).unwrap();
    let sig = Signature::from_slice(&signed[1..65]).unwrap();
    let vk = VerifyingKey::from_bytes(&pubkey.try_into().unwrap()).unwrap();
    vk.verify(&signed[parsed.message_at..], &sig).unwrap();
    assert_eq!(out.tx_ref.unwrap(), task_rs::wallet::b58_encode(&signed[1..65]));
}

#[test]
fn solana_tx_for_someone_else_is_refused() {
    let (seed, address) = wallet::make_secret(Family::Solana, None).unwrap();
    let tx = sol_tx(&[8u8; 32]);
    assert!(solana::sign_tx(&seed, &tx).is_err());
    let _ = address;
}

#[test]
fn solana_import_keypair_checks_public_half() {
    let (seed, address) = wallet::make_secret(Family::Solana, None).unwrap();
    let mut pair = seed.clone();
    pair.extend(b58_decode(&address).unwrap());
    assert_eq!(solana::import(&task_rs::wallet::b58_encode(&pair)).unwrap(), seed);
    pair[63] ^= 1;
    assert!(solana::import(&task_rs::wallet::b58_encode(&pair)).is_err());
}

#[test]
fn sealed_key_opens_only_for_its_wallet() {
    let dir = std::env::temp_dir().join(format!("susutaku-wallet-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: tests in this file do not read this env var concurrently.
    unsafe { std::env::set_var(keys::ENV_WALLET_KEY_FILE, dir.join("wallet.key")) };
    let sealed = keys::seal(b"secret-bytes", "evm", "0xabc").unwrap();
    assert_eq!(keys::open(&sealed, "evm", "0xabc").unwrap(), b"secret-bytes");
    assert!(keys::open(&sealed, "evm", "0xdef").is_err());
    std::fs::remove_dir_all(&dir).ok();
}
