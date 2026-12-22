//! EVM signing (secp256k1 + keccak): EIP-191 messages, EIP-712 typed data
//! and EIP-1559 transactions. The secret is the 32-byte private key.

use std::collections::{BTreeMap, BTreeSet};

use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use serde_json::Value;
use sha3::{Digest, Keccak256};
use task_rs::wallet::{hex_decode, hex_lower, quantity};

const KEY_LEN: usize = 32;
const ADDR_LEN: usize = 20;
const WORD: usize = 32;
/// `v` offset of a recoverable message signature (`27`/`28`).
const LEGACY_V_BASE: u8 = 27;
const EIP1559_TX_TYPE: u8 = 0x02;
const EIP191_PREFIX: &str = "\x19Ethereum Signed Message:\n";
const EIP712_PREFIX: [u8; 2] = [0x19, 0x01];
const DOMAIN_TYPE: &str = "EIP712Domain";

pub fn keccak(data: &[u8]) -> [u8; 32] {
    Keccak256::digest(data).into()
}

fn signing_key(secret: &[u8]) -> Result<SigningKey, String> {
    SigningKey::from_slice(secret).map_err(|_| "bad EVM private key".to_owned())
}

/// Lower-case address bytes of a public key.
fn addr_bytes(vk: &VerifyingKey) -> [u8; ADDR_LEN] {
    let point = vk.to_encoded_point(false);
    let h = keccak(&point.as_bytes()[1..]);
    h[WORD - ADDR_LEN..].try_into().unwrap_or_default()
}

/// EIP-55 checksummed address.
pub fn checksum(addr: &[u8; ADDR_LEN]) -> String {
    let lower = hex_lower(addr);
    let h = keccak(lower.as_bytes());
    let mut out = String::from("0x");
    for (i, c) in lower.chars().enumerate() {
        let nibble = (h[i / 2] >> (if i % 2 == 0 { 4 } else { 0 })) & 0xf;
        out.push(if c.is_ascii_alphabetic() && nibble >= 8 { c.to_ascii_uppercase() } else { c });
    }
    out
}

pub fn address(secret: &[u8]) -> Result<String, String> {
    Ok(checksum(&addr_bytes(signing_key(secret)?.verifying_key())))
}

/// Private key from `0x…` hex.
pub fn import(secret: &str) -> Result<Vec<u8>, String> {
    let b = hex_decode(secret.trim()).ok_or("private key must be hex")?;
    if b.len() != KEY_LEN {
        return Err(format!("private key must be {KEY_LEN} bytes"));
    }
    signing_key(&b)?;
    Ok(b)
}

/// `(r||s, recovery id)` over a 32-byte hash.
fn sign_hash(secret: &[u8], hash: &[u8; 32]) -> Result<([u8; 64], u8), String> {
    let (sig, rec): (Signature, RecoveryId) = signing_key(secret)?
        .sign_prehash_recoverable(hash)
        .map_err(|e| format!("signing failed: {e}"))?;
    Ok((sig.to_bytes().into(), rec.to_byte()))
}

fn rsv_hex(sig: [u8; 64], rec: u8) -> String {
    let mut out = sig.to_vec();
    out.push(LEGACY_V_BASE + rec);
    format!("0x{}", hex_lower(&out))
}

/// Address that signed `hash` (for checks and tests).
pub fn recover(hash: &[u8; 32], rsv: &[u8]) -> Result<String, String> {
    if rsv.len() != 65 {
        return Err("signature must be 65 bytes".into());
    }
    let sig = Signature::from_slice(&rsv[..64]).map_err(|e| e.to_string())?;
    let v = rsv[64];
    let rec = RecoveryId::from_byte(if v >= LEGACY_V_BASE { v - LEGACY_V_BASE } else { v }).ok_or("bad v")?;
    let vk = VerifyingKey::recover_from_prehash(hash, &sig, rec).map_err(|e| e.to_string())?;
    Ok(checksum(&addr_bytes(&vk)))
}

pub fn personal_hash(msg: &[u8]) -> [u8; 32] {
    let mut data = format!("{EIP191_PREFIX}{}", msg.len()).into_bytes();
    data.extend_from_slice(msg);
    keccak(&data)
}

/// EIP-191 signature, `0x` + r||s||v hex.
pub fn personal_sign(secret: &[u8], msg: &[u8]) -> Result<String, String> {
    let (sig, rec) = sign_hash(secret, &personal_hash(msg))?;
    Ok(rsv_hex(sig, rec))
}

pub fn sign_typed_data(secret: &[u8], typed: &Value) -> Result<String, String> {
    let (sig, rec) = sign_hash(secret, &typed_data_hash(typed)?)?;
    Ok(rsv_hex(sig, rec))
}

// ── EIP-712 ──

type Types = BTreeMap<String, Vec<(String, String)>>;

fn parse_types(v: &Value) -> Result<Types, String> {
    let obj = v.as_object().ok_or("typed data has no types")?;
    let mut out = Types::new();
    for (name, fields) in obj {
        let list = fields.as_array().ok_or("type fields must be a list")?;
        let fields = list
            .iter()
            .map(|f| {
                let n = f.get("name").and_then(Value::as_str).ok_or("field without name")?;
                let t = f.get("type").and_then(Value::as_str).ok_or("field without type")?;
                Ok((n.to_owned(), t.to_owned()))
            })
            .collect::<Result<Vec<_>, String>>()?;
        out.insert(name.clone(), fields);
    }
    Ok(out)
}

/// Domain fields in EIP-712 order, from the domain object, when the typed
/// data does not declare `EIP712Domain` itself.
fn domain_fields(domain: &Value) -> Vec<(String, String)> {
    [("name", "string"), ("version", "string"), ("chainId", "uint256"), ("verifyingContract", "address"), ("salt", "bytes32")]
        .into_iter()
        .filter(|(k, _)| domain.get(*k).is_some())
        .map(|(k, t)| (k.to_owned(), t.to_owned()))
        .collect()
}

fn base_type(t: &str) -> &str {
    t.split('[').next().unwrap_or(t)
}

fn deps(types: &Types, t: &str, found: &mut BTreeSet<String>) {
    let t = base_type(t);
    if found.contains(t) || !types.contains_key(t) {
        return;
    }
    found.insert(t.to_owned());
    for (_, ft) in &types[t] {
        deps(types, ft, found);
    }
}

fn encode_type(types: &Types, primary: &str) -> String {
    let mut found = BTreeSet::new();
    deps(types, primary, &mut found);
    found.remove(primary);
    std::iter::once(primary.to_owned())
        .chain(found)
        .map(|t| {
            let fields = types[&t].iter().map(|(n, ty)| format!("{ty} {n}")).collect::<Vec<_>>().join(",");
            format!("{t}({fields})")
        })
        .collect()
}

fn hash_struct(types: &Types, t: &str, data: &Value) -> Result<[u8; 32], String> {
    let mut enc = keccak(encode_type(types, t).as_bytes()).to_vec();
    for (name, ft) in &types[t] {
        enc.extend(encode_value(types, ft, data.get(name).unwrap_or(&Value::Null))?);
    }
    Ok(keccak(&enc))
}

fn bytes_of(v: &Value) -> Result<Vec<u8>, String> {
    match v {
        Value::String(s) => hex_decode(s).ok_or_else(|| format!("bad bytes value {s}")),
        Value::Null => Ok(Vec::new()),
        _ => Err("bytes must be a hex string".into()),
    }
}

fn int_word(t: &str, v: &Value) -> Result<[u8; 32], String> {
    let negative = matches!(v, Value::String(s) if s.trim().starts_with('-'))
        || matches!(v, Value::Number(n) if n.as_i64().is_some_and(|i| i < 0));
    if !negative {
        return quantity(Some(v));
    }
    if t.starts_with('u') {
        return Err(format!("negative value for {t}"));
    }
    let abs = match v {
        Value::String(s) => Value::String(s.trim().trim_start_matches('-').to_owned()),
        Value::Number(n) => Value::from(n.as_i64().unwrap_or(0).unsigned_abs()),
        _ => Value::Null,
    };
    let mut w = quantity(Some(&abs))?;
    // two's complement
    for b in &mut w {
        *b = !*b;
    }
    for b in w.iter_mut().rev() {
        let (n, carry) = b.overflowing_add(1);
        *b = n;
        if !carry {
            break;
        }
    }
    Ok(w)
}

fn encode_value(types: &Types, t: &str, v: &Value) -> Result<[u8; 32], String> {
    if let Some(inner) = t.strip_suffix(']') {
        let elem = &inner[..inner.rfind('[').ok_or("bad array type")?];
        let items = v.as_array().ok_or_else(|| format!("{t} must be a list"))?;
        let mut enc = Vec::with_capacity(items.len() * WORD);
        for item in items {
            enc.extend(encode_value(types, elem, item)?);
        }
        return Ok(keccak(&enc));
    }
    if types.contains_key(t) {
        return hash_struct(types, t, v);
    }
    let mut w = [0u8; 32];
    match t {
        "string" => return Ok(keccak(v.as_str().unwrap_or_default().as_bytes())),
        "bytes" => return Ok(keccak(&bytes_of(v)?)),
        "bool" => {
            let on = match v {
                Value::Bool(b) => *b,
                Value::String(s) => s == "true" || s == "1",
                Value::Number(n) => n.as_u64() == Some(1),
                _ => false,
            };
            w[31] = u8::from(on);
        }
        "address" => {
            let b = bytes_of(v)?;
            if b.len() != ADDR_LEN {
                return Err("address must be 20 bytes".into());
            }
            w[WORD - ADDR_LEN..].copy_from_slice(&b);
        }
        _ if t.starts_with("uint") || t.starts_with("int") => w = int_word(t, v)?,
        _ if t.starts_with("bytes") => {
            let b = bytes_of(v)?;
            if b.len() > WORD {
                return Err(format!("{t} value too long"));
            }
            w[..b.len()].copy_from_slice(&b);
        }
        _ => return Err(format!("unknown EIP-712 type {t}")),
    }
    Ok(w)
}

/// The EIP-712 digest that gets signed.
pub fn typed_data_hash(typed: &Value) -> Result<[u8; 32], String> {
    let mut types = parse_types(typed.get("types").unwrap_or(&Value::Null))?;
    let domain = typed.get("domain").cloned().unwrap_or(Value::Object(Default::default()));
    types.entry(DOMAIN_TYPE.to_owned()).or_insert_with(|| domain_fields(&domain));
    let primary = typed.get("primaryType").and_then(Value::as_str).ok_or("typed data has no primaryType")?;
    if !types.contains_key(primary) {
        return Err(format!("primaryType {primary} is not declared"));
    }
    let message = typed.get("message").cloned().unwrap_or(Value::Null);
    let mut enc = EIP712_PREFIX.to_vec();
    enc.extend(hash_struct(&types, DOMAIN_TYPE, &domain)?);
    if primary != DOMAIN_TYPE {
        enc.extend(hash_struct(&types, primary, &message)?);
    }
    Ok(keccak(&enc))
}

// ── EIP-1559 transactions ──

fn rlp_bytes(b: &[u8], out: &mut Vec<u8>) {
    match b {
        [x] if *x < 0x80 => out.push(*x),
        _ => {
            rlp_len(b.len(), 0x80, out);
            out.extend_from_slice(b);
        }
    }
}

fn rlp_len(len: usize, base: u8, out: &mut Vec<u8>) {
    if len < 56 {
        out.push(base + len as u8);
    } else {
        let be = len.to_be_bytes();
        let lb = &be[be.iter().position(|x| *x != 0).unwrap_or(be.len() - 1)..];
        out.push(base + 55 + lb.len() as u8);
        out.extend_from_slice(lb);
    }
}

fn rlp_list(items: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = items.concat();
    let mut out = Vec::with_capacity(body.len() + 9);
    rlp_len(body.len(), 0xc0, &mut out);
    out.extend(body);
    out
}

fn item(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    rlp_bytes(b, &mut out);
    out
}

/// Minimal big-endian bytes of a 32-byte word (zero = empty).
fn int_item(w: &[u8; 32]) -> Vec<u8> {
    let i = w.iter().position(|x| *x != 0).unwrap_or(WORD);
    item(&w[i..])
}

/// Fields an EIP-1559 transaction needs before it can be signed.
pub const TX_FIELDS: [&str; 4] = ["nonce", "gas", "maxFeePerGas", "maxPriorityFeePerGas"];

/// Signed raw transaction (`0x…`) and its hash. `tx` must carry every field
/// of [`TX_FIELDS`] (the bridge fills missing ones from the RPC first).
pub fn sign_tx(secret: &[u8], chain_id: u64, tx: &Value) -> Result<(String, String), String> {
    for f in TX_FIELDS {
        if tx.get(f).is_none_or(Value::is_null) {
            return Err(format!("transaction has no {f}"));
        }
    }
    let mut cid = [0u8; 32];
    cid[24..].copy_from_slice(&chain_id.to_be_bytes());
    let to = match tx.get("to").and_then(Value::as_str) {
        Some(t) => hex_decode(t).filter(|b| b.len() == ADDR_LEN).ok_or("bad `to` address")?,
        None => Vec::new(),
    };
    let data = match tx.get("data").or_else(|| tx.get("input")).and_then(Value::as_str) {
        Some(d) => hex_decode(d).ok_or("bad hex data")?,
        None => Vec::new(),
    };
    let fields = vec![
        int_item(&cid),
        int_item(&quantity(tx.get("nonce"))?),
        int_item(&quantity(tx.get("maxPriorityFeePerGas"))?),
        int_item(&quantity(tx.get("maxFeePerGas"))?),
        int_item(&quantity(tx.get("gas"))?),
        item(&to),
        int_item(&quantity(tx.get("value"))?),
        item(&data),
        rlp_list(&[]), // access list
    ];
    let mut unsigned = vec![EIP1559_TX_TYPE];
    unsigned.extend(rlp_list(&fields));
    let (sig, rec) = sign_hash(secret, &keccak(&unsigned))?;
    let mut r = [0u8; 32];
    r.copy_from_slice(&sig[..32]);
    let mut s = [0u8; 32];
    s.copy_from_slice(&sig[32..]);
    let mut y = [0u8; 32];
    y[31] = rec & 1;
    let mut signed_fields = fields;
    signed_fields.extend([int_item(&y), int_item(&r), int_item(&s)]);
    let mut raw = vec![EIP1559_TX_TYPE];
    raw.extend(rlp_list(&signed_fields));
    Ok((format!("0x{}", hex_lower(&raw)), format!("0x{}", hex_lower(&keccak(&raw)))))
}
