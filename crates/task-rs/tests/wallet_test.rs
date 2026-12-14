#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

use chrono::{Duration, Utc};
use serde_json::json;
use task_rs::wallet::*;

/// Legacy Solana tx: one signer, a system transfer of `lamports` to `to`,
/// plus an optional extra program call.
fn sol_tx(lamports: u64, extra_program: Option<[u8; 32]>) -> Vec<u8> {
    let from = [7u8; 32];
    let to = [9u8; 32];
    let system = [0u8; 32];
    let mut keys = vec![from, to, system];
    if let Some(p) = extra_program {
        keys.push(p);
    }
    let mut b = vec![1u8]; // one signature slot
    b.extend([0u8; 64]);
    b.extend([1, 0, 1]); // header
    b.push(keys.len() as u8);
    for k in &keys {
        b.extend(k);
    }
    b.extend([3u8; 32]); // blockhash
    b.push(if extra_program.is_some() { 2 } else { 1 });
    b.extend([2, 2, 0, 1, 12]); // program idx 2, accounts [0,1], 12 bytes data
    b.extend(2u32.to_le_bytes());
    b.extend(lamports.to_le_bytes());
    if extra_program.is_some() {
        b.extend([3, 0, 1, 0xAA]);
    }
    b
}

fn req(chain: &str, kind: SignKind, payload: serde_json::Value) -> SignRequest {
    SignRequest {
        chain: Chain::parse(chain).unwrap(),
        kind,
        payload,
        send: false,
        reason: String::new(),
        origin: String::new(),
    }
}

#[test]
fn base58_matches_known_ids() {
    assert_eq!(b58_encode(&[0u8; 32]), SYSTEM_PROGRAM);
    let tok = b58_decode(TOKEN_PROGRAM).unwrap();
    assert_eq!(tok.len(), 32);
    assert_eq!(b58_encode(&tok), TOKEN_PROGRAM);
    assert_eq!(b58_decode("0OIl"), None);
}

#[test]
fn base64_round_trips() {
    for n in 0..10 {
        let data: Vec<u8> = (0..n).map(|i: u8| i.wrapping_mul(37)).collect();
        assert_eq!(b64_decode(&b64_encode(&data)).unwrap(), data);
    }
}

#[test]
fn chain_parses_and_prints() {
    assert_eq!(Chain::parse("solana").unwrap().to_string(), "solana:mainnet");
    assert_eq!(Chain::parse("evm:0x2105").unwrap(), Chain::Evm { chain_id: 8453 });
    assert_eq!(Chain::parse("evm:0"), None);
    assert_eq!(Chain::parse("btc:1"), None);
}

#[test]
fn scope_of_card_session() {
    assert_eq!(Scope::of_session("card", "builder#42"), Scope::Card(42));
    assert_eq!(Scope::of_session("chat", "builder#chat-7"), Scope::Chat("builder#chat-7".into()));
    assert_eq!(Scope::parse(&Scope::Card(3).to_string()), Some(Scope::Card(3)));
}

#[test]
fn decodes_solana_transfer() {
    let tx = sol_tx(1_500_000_000, None);
    let d = decode(&req("solana:devnet", SignKind::SolTransaction, json!(b64_encode(&tx)))).unwrap();
    assert_eq!(d.native, 1_500_000_000);
    assert!(d.summary.contains("1.5 SOL"), "{}", d.summary);
    assert_eq!(d.targets, vec![SYSTEM_PROGRAM.to_owned()]);
    assert!(d.risky.is_none());
    let parsed = parse_sol_tx(&tx).unwrap();
    assert_eq!((parsed.sig_count, parsed.sigs_at, parsed.message_at), (1, 1, 65));
}

#[test]
fn unknown_solana_program_is_listed() {
    let tx = sol_tx(1, Some([5u8; 32]));
    let d = decode(&req("solana", SignKind::SolTransaction, json!(b64_encode(&tx)))).unwrap();
    assert_eq!(d.targets.len(), 2);
    assert!(d.lines[1].starts_with("call program"));
}

#[test]
fn truncated_solana_tx_is_refused() {
    let tx = sol_tx(1, None);
    let r = decode(&req("solana", SignKind::SolTransaction, json!(b64_encode(&tx[..40]))));
    assert!(r.is_err());
}

#[test]
fn evm_unlimited_approve_is_risky() {
    let data = format!("0x095ea7b3{:0>64}{}", "1111111111111111111111111111111111111111", "f".repeat(64));
    let d = decode(&req(
        "evm:1",
        SignKind::EvmTransaction,
        json!({"to": "0xA0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", "data": data, "chainId": "0x1"}),
    ))
    .unwrap();
    assert!(d.risky.as_deref().unwrap().contains("unlimited"));
    assert_eq!(d.targets, vec!["0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48".to_owned()]);
}

#[test]
fn evm_value_and_chain_mismatch() {
    let d = decode(&req("evm:8453", SignKind::EvmTransaction, json!({"to": "0x01", "value": "0xde0b6b3a7640000"}))).unwrap();
    assert_eq!(d.native, 1_000_000_000_000_000_000);
    assert!(d.summary.contains("send 1 ETH"), "{}", d.summary);
    let bad = decode(&req("evm:8453", SignKind::EvmTransaction, json!({"to": "0x01", "chainId": 1})));
    assert!(bad.is_err());
}

#[test]
fn permit_typed_data_is_risky() {
    let d = decode(&req(
        "evm:1",
        SignKind::EvmTypedData,
        json!({"primaryType": "Permit", "domain": {"name": "USDC", "verifyingContract": "0xAB"}, "message": {"value": "1"}, "types": {}}),
    ))
    .unwrap();
    assert!(d.risky.is_some());
    assert_eq!(d.targets, vec!["0xab".to_owned()]);
}

#[test]
fn kind_must_fit_chain() {
    let r = decode(&req("solana", SignKind::EvmPersonalSign, json!("hi")));
    assert!(r.is_err());
    let mut m = req("evm:1", SignKind::EvmPersonalSign, json!("hi"));
    m.send = true;
    assert!(decode(&m).is_err());
}

#[test]
fn payload_hash_is_stable() {
    let a = req("evm:1", SignKind::EvmPersonalSign, json!("hello"));
    let b = req("evm:1", SignKind::EvmPersonalSign, json!("hello"));
    let c = req("evm:1", SignKind::EvmPersonalSign, json!("hellp"));
    assert_eq!(a.payload_hash(), b.payload_hash());
    assert_ne!(a.payload_hash(), c.payload_hash());
}

fn grant(limits: GrantLimits) -> WalletGrant {
    WalletGrant {
        id: 1,
        agent: "a".into(),
        scope: Scope::Card(5),
        chain: Chain::parse("solana:devnet").unwrap(),
        limits,
        uses: 0,
        revoked: false,
    }
}

#[test]
fn grant_caps_and_scope() {
    let now = Utc::now();
    let scope = Scope::Card(5);
    let chain = Chain::parse("solana:devnet").unwrap();
    let cx = GrantContext { agent: "a", scope: &scope, chain: &chain, now, spent_today: 0, scope_open: true };
    let d = Decoded { native: 100, targets: vec![SYSTEM_PROGRAM.into()], ..Decoded::default() };
    let g = grant(GrantLimits {
        expires_at: Some(now + Duration::hours(1)),
        max_native_per_tx: Some(100),
        max_native_per_day: Some(150),
        max_signs: Some(2),
        ..GrantLimits::default()
    });
    assert_eq!(g.covers(&d, &cx), Ok(()));
    assert_eq!(g.covers(&d, &GrantContext { spent_today: 60, ..cx }), Err(GrantMiss::OverPerDay));
    let big = Decoded { native: 101, ..d.clone() };
    assert_eq!(g.covers(&big, &cx), Err(GrantMiss::OverPerTx));
    let used = WalletGrant { uses: 2, ..g.clone() };
    assert_eq!(used.covers(&d, &cx), Err(GrantMiss::SignsUsed));
    let other = Scope::Card(6);
    assert_eq!(g.covers(&d, &GrantContext { scope: &other, ..cx }), Err(GrantMiss::OtherScope));
    let late = GrantContext { now: now + Duration::hours(2), ..cx };
    assert_eq!(g.covers(&d, &late), Err(GrantMiss::Expired));
    let revoked = WalletGrant { revoked: true, ..g.clone() };
    assert_eq!(revoked.covers(&d, &cx), Err(GrantMiss::Revoked));
    let risky = Decoded { risky: Some("x".into()), ..d.clone() };
    assert!(matches!(g.covers(&risky, &cx), Err(GrantMiss::Risky(_))));
}

#[test]
fn grant_until_done_and_targets() {
    let now = Utc::now();
    let scope = Scope::Card(5);
    let chain = Chain::parse("solana:devnet").unwrap();
    let cx = GrantContext { agent: "a", scope: &scope, chain: &chain, now, spent_today: 0, scope_open: false };
    let g = grant(GrantLimits {
        until_done: true,
        allowed_targets: vec![SYSTEM_PROGRAM.into()],
        ..GrantLimits::default()
    });
    let d = Decoded { targets: vec![SYSTEM_PROGRAM.into()], ..Decoded::default() };
    assert_eq!(g.covers(&d, &cx), Err(GrantMiss::TaskClosed));
    let open = GrantContext { scope_open: true, ..cx };
    assert_eq!(g.covers(&d, &open), Ok(()));
    let other = Decoded { targets: vec!["Other111".into()], ..Decoded::default() };
    assert!(matches!(g.covers(&other, &open), Err(GrantMiss::TargetNotAllowed(_))));
}

#[test]
fn grant_must_end() {
    let now = Utc::now();
    let none = GrantLimits::default();
    assert!(none.validate(&Scope::Card(1), now).is_err());
    let done = GrantLimits { until_done: true, ..GrantLimits::default() };
    assert!(done.validate(&Scope::Card(1), now).is_ok());
    assert!(done.validate(&Scope::Chat("c".into()), now).is_err());
    let far = GrantLimits { expires_at: Some(now + Duration::days(365)), ..GrantLimits::default() };
    assert!(far.validate(&Scope::Card(1), now).is_err());
}

#[test]
fn units_and_big_numbers() {
    assert_eq!(fmt_units(1_500_000_000, 9), "1.5");
    assert_eq!(fmt_units(0, 18), "0");
    assert_eq!(be32_to_dec(&[0xff; 32]), "115792089237316195423570985008687907853269984665640564039457584007913129639935");
    assert_eq!(be32_to_u128(&quantity(Some(&json!("1000"))).unwrap()), Some(1000));
}
