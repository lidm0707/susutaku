//! Agent wallets: what a signature request is, what the owner is shown
//! before approving it, and when a standing grant covers it. Pure data and
//! parsing only — keys, signing and storage live in the backend
//! (`backend/src/infra/wallet/`).
//!
//! The rule behind it: the key never enters the sandbox. An agent asks, the
//! backend decodes the request, and signs only after a one-time approval or
//! under a grant the owner gave for one task (card) or one chat.

use std::collections::BTreeSet;
use std::fmt;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// ── Chains ────────────────────────────────────────────────────────────────

/// Key family: one key per agent and family, used on every chain of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    /// ed25519, base58 addresses.
    Solana,
    /// secp256k1, `0x` addresses, same on every EVM chain.
    Evm,
}

impl Family {
    pub const ALL: [Self; 2] = [Self::Solana, Self::Evm];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Solana => "solana",
            Self::Evm => "evm",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str().eq_ignore_ascii_case(s.trim()))
    }
}

const SOLANA_PREFIX: &str = "solana:";
const EVM_PREFIX: &str = "evm:";
/// Cluster used when a Solana chain names none.
pub const SOLANA_DEFAULT_CLUSTER: &str = "mainnet";

/// One network: `solana:<cluster>` or `evm:<chain id>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Chain {
    Solana { cluster: String },
    Evm { chain_id: u64 },
}

impl Chain {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("solana") {
            return Some(Self::Solana { cluster: SOLANA_DEFAULT_CLUSTER.into() });
        }
        if let Some(cluster) = strip_prefix_ci(s, SOLANA_PREFIX) {
            let ok = !cluster.is_empty()
                && cluster.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            return ok.then(|| Self::Solana { cluster: cluster.to_ascii_lowercase() });
        }
        if let Some(id) = strip_prefix_ci(s, EVM_PREFIX) {
            return parse_u64_any(id).filter(|id| *id > 0).map(|chain_id| Self::Evm { chain_id });
        }
        None
    }

    pub const fn family(&self) -> Family {
        match self {
            Self::Solana { .. } => Family::Solana,
            Self::Evm { .. } => Family::Evm,
        }
    }

    /// Unit of the chain's native coin and its decimals, for display.
    pub fn native_unit(&self) -> (&'static str, u32) {
        match self {
            Self::Solana { .. } => ("SOL", 9),
            Self::Evm { .. } => ("ETH", 18),
        }
    }
}

impl fmt::Display for Chain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Solana { cluster } => write!(f, "{SOLANA_PREFIX}{cluster}"),
            Self::Evm { chain_id } => write!(f, "{EVM_PREFIX}{chain_id}"),
        }
    }
}

impl Serialize for Chain {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Chain {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown chain `{s}`")))
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    (s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| &s[prefix.len()..])
}

/// Decimal or `0x` hex.
pub fn parse_u64_any(s: &str) -> Option<u64> {
    let s = s.trim();
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

// ── Requests ──────────────────────────────────────────────────────────────

/// What is asked to be signed. The payload shape per kind is documented on
/// each variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignKind {
    /// Payload: base64 of a serialized transaction (legacy or v0).
    SolTransaction,
    /// Payload: base64 of the message bytes.
    SolMessage,
    /// Payload: JSON transaction object (`to`, `value`, `data`, `gas`, …).
    EvmTransaction,
    /// Payload: the message, `0x` hex or plain text (EIP-191).
    EvmPersonalSign,
    /// Payload: EIP-712 typed data (JSON object or a JSON string of one).
    EvmTypedData,
}

impl SignKind {
    pub const ALL: [Self; 5] = [
        Self::SolTransaction,
        Self::SolMessage,
        Self::EvmTransaction,
        Self::EvmPersonalSign,
        Self::EvmTypedData,
    ];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::SolTransaction => "sol_transaction",
            Self::SolMessage => "sol_message",
            Self::EvmTransaction => "evm_transaction",
            Self::EvmPersonalSign => "evm_personal_sign",
            Self::EvmTypedData => "evm_typed_data",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s.trim())
    }

    pub const fn family(&self) -> Family {
        match self {
            Self::SolTransaction | Self::SolMessage => Family::Solana,
            Self::EvmTransaction | Self::EvmPersonalSign | Self::EvmTypedData => Family::Evm,
        }
    }

    /// Only transactions can be broadcast after signing.
    pub const fn can_send(&self) -> bool {
        matches!(self, Self::SolTransaction | Self::EvmTransaction)
    }
}

/// Where a request comes from: one task card or one chat sandbox. Grants
/// are given per scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Card(i64),
    Chat(String),
}

const SCOPE_CARD: &str = "card:";
const SCOPE_CHAT: &str = "chat:";
/// Separator of a card slot key (`<agent>#<card id>`).
const CARD_SLOT_SEP: char = '#';
/// Agent session kind of a card run sandbox.
pub const SESSION_KIND_CARD: &str = "card";

impl Scope {
    /// The scope of an agent session (`agent_sessions` row): card runs are
    /// keyed `<agent>#<card id>`, every other session is its own chat scope.
    pub fn of_session(kind: &str, key: &str) -> Self {
        if kind == SESSION_KIND_CARD
            && let Some(id) = key.rsplit_once(CARD_SLOT_SEP).and_then(|(_, id)| id.parse().ok())
        {
            return Self::Card(id);
        }
        Self::Chat(key.to_owned())
    }

    pub fn parse(s: &str) -> Option<Self> {
        if let Some(id) = s.strip_prefix(SCOPE_CARD) {
            return id.parse().ok().map(Self::Card);
        }
        s.strip_prefix(SCOPE_CHAT).filter(|k| !k.is_empty()).map(|k| Self::Chat(k.to_owned()))
    }

    pub const fn card_id(&self) -> Option<i64> {
        match self {
            Self::Card(id) => Some(*id),
            Self::Chat(_) => None,
        }
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Card(id) => write!(f, "{SCOPE_CARD}{id}"),
            Self::Chat(key) => write!(f, "{SCOPE_CHAT}{key}"),
        }
    }
}

/// One request file written by the sandbox (`/workspace/.wallet/req-<id>.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignRequest {
    pub chain: Chain,
    pub kind: SignKind,
    pub payload: serde_json::Value,
    /// Broadcast after signing (transactions only).
    #[serde(default)]
    pub send: bool,
    /// The agent's own words: why it wants this signed.
    #[serde(default)]
    pub reason: String,
    /// Page that asked (dApp origin), when it came from the browser.
    #[serde(default)]
    pub origin: String,
}

/// Longest reason / origin kept from a request.
pub const REQUEST_TEXT_MAX: usize = 500;

impl SignRequest {
    /// Same chain + kind + payload + send = same hash: a retry of a call the
    /// owner approved once finds that approval.
    pub fn payload_hash(&self) -> String {
        let mut h = Sha256::new();
        for part in [
            self.chain.to_string(),
            self.kind.as_str().to_owned(),
            self.send.to_string(),
            self.payload.to_string(),
        ] {
            h.update(part.as_bytes());
            h.update([0]);
        }
        hex_lower(&h.finalize())
    }

    /// Kind and chain must agree, and `send` only fits transactions.
    pub fn validate(&self) -> Result<(), String> {
        if self.kind.family() != self.chain.family() {
            return Err(format!("{} cannot be signed on {}", self.kind.as_str(), self.chain));
        }
        if self.send && !self.kind.can_send() {
            return Err(format!("{} cannot be sent", self.kind.as_str()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    /// Waiting for the owner.
    Pending,
    /// Approved once; signed when the sandbox asks again (or still waits).
    Approved,
    Denied,
    /// Signed (by a one-time approval or a grant).
    Signed,
    /// Nobody answered in time.
    Expired,
    /// Approved but signing or sending failed.
    Failed,
}

impl RequestStatus {
    pub const ALL: [Self; 6] =
        [Self::Pending, Self::Approved, Self::Denied, Self::Signed, Self::Expired, Self::Failed];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Signed => "signed",
            Self::Expired => "expired",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// No further answer changes it.
    pub const fn is_final(&self) -> bool {
        matches!(self, Self::Denied | Self::Signed | Self::Expired | Self::Failed)
    }
}

/// How long a pending request waits for the owner.
pub const REQUEST_TTL_HOURS: i64 = 24;

// ── Decoding: what the owner is shown ────────────────────────────────────

/// A request made readable. `native` and `targets` feed the grant caps;
/// `risky` makes a request always ask, grant or not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decoded {
    /// One line for lists.
    pub summary: String,
    /// One line per instruction / field, in order.
    pub lines: Vec<String>,
    /// Native coin leaving the wallet (lamports / wei), as far as decoded.
    #[serde(with = "u128_str")]
    pub native: u128,
    /// Programs (Solana) or contracts (EVM) the request touches.
    pub targets: Vec<String>,
    /// Why this always needs a human (unlimited approval, permit, unknown
    /// call that cannot be read, …). `None` = a grant may cover it.
    pub risky: Option<String>,
}

/// Turns a request into what the owner reads. Errors mean the payload is
/// malformed (it is refused, never signed blind).
pub fn decode(req: &SignRequest) -> Result<Decoded, String> {
    req.validate()?;
    let mut d = match req.kind {
        SignKind::SolTransaction => decode_sol_tx(&b64_payload(&req.payload)?)?,
        SignKind::SolMessage => decode_message(&b64_payload(&req.payload)?),
        SignKind::EvmTransaction => decode_evm_tx(&json_payload(&req.payload)?, &req.chain)?,
        SignKind::EvmPersonalSign => decode_message(&evm_message_bytes(&req.payload)?),
        SignKind::EvmTypedData => decode_typed_data(&json_payload(&req.payload)?)?,
    };
    if req.send {
        d.summary = format!("{} · send", d.summary);
    }
    Ok(d)
}

fn b64_payload(v: &serde_json::Value) -> Result<Vec<u8>, String> {
    let s = v.as_str().ok_or("payload must be a base64 string")?;
    b64_decode(s).ok_or_else(|| "payload is not valid base64".to_owned())
}

/// Object payloads may arrive as a JSON string of the object.
pub fn json_payload(v: &serde_json::Value) -> Result<serde_json::Value, String> {
    match v {
        serde_json::Value::Object(_) => Ok(v.clone()),
        serde_json::Value::String(s) => {
            serde_json::from_str(s).map_err(|e| format!("payload is not a JSON object: {e}"))
        }
        _ => Err("payload must be a JSON object".to_owned()),
    }
}

/// Bytes of an EIP-191 message: `0x…` hex is decoded, other text is used as is.
pub fn evm_message_bytes(v: &serde_json::Value) -> Result<Vec<u8>, String> {
    let s = v.as_str().ok_or("payload must be a string")?;
    match s.strip_prefix("0x") {
        Some(h) if h.len() % 2 == 0 && h.chars().all(|c| c.is_ascii_hexdigit()) => {
            hex_decode(h).ok_or_else(|| "bad hex".to_owned())
        }
        _ => Ok(s.as_bytes().to_vec()),
    }
}

/// Longest message text shown before it is cut.
const MESSAGE_SHOW_MAX: usize = 400;

fn decode_message(bytes: &[u8]) -> Decoded {
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t.chars().take(MESSAGE_SHOW_MAX).collect::<String>(),
        Err(_) => format!("0x{}", hex_lower(&bytes[..bytes.len().min(MESSAGE_SHOW_MAX / 2)])),
    };
    let first = text.lines().next().unwrap_or_default().chars().take(80).collect::<String>();
    Decoded {
        summary: format!("sign message: {first}"),
        lines: text.lines().map(str::to_owned).collect(),
        ..Decoded::default()
    }
}

// ── Solana transactions ──

pub const SYSTEM_PROGRAM: &str = "11111111111111111111111111111111";
pub const TOKEN_PROGRAM: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub const TOKEN_2022_PROGRAM: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PQnBqsoL8YHrcxS";
pub const COMPUTE_BUDGET_PROGRAM: &str = "ComputeBudget111111111111111111111111111111";
const SOL_SIG_LEN: usize = 64;
const SOL_KEY_LEN: usize = 32;
const SOL_VERSION_FLAG: u8 = 0x80;
const SYS_IX_TRANSFER: u32 = 2;
const TOKEN_IX_TRANSFER: u8 = 3;
const TOKEN_IX_APPROVE: u8 = 4;
const TOKEN_IX_SET_AUTHORITY: u8 = 6;
const TOKEN_IX_CLOSE: u8 = 9;
const TOKEN_IX_TRANSFER_CHECKED: u8 = 12;
const TOKEN_IX_APPROVE_CHECKED: u8 = 13;

/// A parsed Solana transaction: the bytes that get signed and where the
/// signatures go.
#[derive(Debug, Clone)]
pub struct SolTx {
    /// Number of signature slots at the front.
    pub sig_count: usize,
    /// Offset of the first signature slot.
    pub sigs_at: usize,
    /// Offset of the message (the signed bytes run to the end).
    pub message_at: usize,
    /// Static account keys, base58.
    pub keys: Vec<String>,
    pub instructions: Vec<SolIx>,
}

#[derive(Debug, Clone)]
pub struct SolIx {
    /// Program id, base58 (or `lookup#<n>` for a key from a lookup table).
    pub program: String,
    pub accounts: Vec<String>,
    pub data: Vec<u8>,
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.b.len()).ok_or("transaction is cut short")?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    /// Solana's compact-u16 (1–3 bytes, 7 bits each).
    fn compact(&mut self) -> Result<usize, String> {
        let mut v = 0usize;
        for i in 0..3 {
            let b = self.u8()?;
            v |= usize::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("bad compact length".to_owned())
    }
}

pub fn parse_sol_tx(bytes: &[u8]) -> Result<SolTx, String> {
    let mut r = Reader { b: bytes, at: 0 };
    let sig_count = r.compact()?;
    let sigs_at = r.at;
    r.take(sig_count * SOL_SIG_LEN)?;
    let message_at = r.at;
    if r.b.get(r.at).is_some_and(|b| b & SOL_VERSION_FLAG != 0) {
        let version = r.u8()? & !SOL_VERSION_FLAG;
        if version != 0 {
            return Err(format!("transaction version {version} is not supported"));
        }
    }
    let _header = r.take(3)?;
    let key_count = r.compact()?;
    let mut keys = Vec::with_capacity(key_count);
    for _ in 0..key_count {
        keys.push(b58_encode(r.take(SOL_KEY_LEN)?));
    }
    r.take(SOL_KEY_LEN)?; // recent blockhash
    let key_at = |i: u8| keys.get(usize::from(i)).cloned().unwrap_or_else(|| format!("lookup#{i}"));
    let ix_count = r.compact()?;
    let mut instructions = Vec::with_capacity(ix_count);
    for _ in 0..ix_count {
        let program = key_at(r.u8()?);
        let n = r.compact()?;
        let accounts = r.take(n)?.iter().map(|i| key_at(*i)).collect();
        let len = r.compact()?;
        let data = r.take(len)?.to_vec();
        instructions.push(SolIx { program, accounts, data });
    }
    Ok(SolTx { sig_count, sigs_at, message_at, keys, instructions })
}

fn le_u64(b: &[u8]) -> Option<u64> {
    b.get(..8).map(|s| u64::from_le_bytes(s.try_into().unwrap_or_default()))
}

fn short(addr: &str) -> String {
    if addr.len() > 12 {
        format!("{}…{}", &addr[..4], &addr[addr.len() - 4..])
    } else {
        addr.to_owned()
    }
}

fn decode_sol_tx(bytes: &[u8]) -> Result<Decoded, String> {
    let tx = parse_sol_tx(bytes)?;
    let mut d = Decoded::default();
    let mut targets = BTreeSet::new();
    let mut unknown = Vec::new();
    for ix in &tx.instructions {
        targets.insert(ix.program.clone());
        let line = match ix.program.as_str() {
            SYSTEM_PROGRAM => match ix.data.get(..4).map(|b| u32::from_le_bytes(b.try_into().unwrap_or_default())) {
                Some(SYS_IX_TRANSFER) => {
                    let lamports = le_u64(&ix.data[4..]).unwrap_or(0);
                    d.native += u128::from(lamports);
                    format!(
                        "transfer {} SOL → {}",
                        fmt_units(u128::from(lamports), 9),
                        ix.accounts.get(1).map(String::as_str).unwrap_or("?")
                    )
                }
                _ => "system program call".to_owned(),
            },
            TOKEN_PROGRAM | TOKEN_2022_PROGRAM => token_line(ix, &mut d),
            COMPUTE_BUDGET_PROGRAM => "compute budget".to_owned(),
            other => {
                unknown.push(other.to_owned());
                format!("call program {other} ({} bytes)", ix.data.len())
            }
        };
        d.lines.push(line);
    }
    d.targets = targets.into_iter().collect();
    let moves = d.lines.iter().filter(|l| !l.starts_with("compute budget")).count();
    d.summary = match (d.native, unknown.len()) {
        (0, 0) => format!("Solana tx · {moves} instruction(s)"),
        (n, 0) => format!("Solana tx · sends {} SOL", fmt_units(n, 9)),
        (n, _) => format!(
            "Solana tx · {} SOL · calls {}",
            fmt_units(n, 9),
            unknown.iter().map(|p| short(p)).collect::<Vec<_>>().join(", ")
        ),
    };
    Ok(d)
}

fn token_line(ix: &SolIx, d: &mut Decoded) -> String {
    let acc = |i: usize| ix.accounts.get(i).map(String::as_str).unwrap_or("?");
    let amount = ix.data.get(1..).and_then(le_u64);
    match ix.data.first().copied() {
        Some(TOKEN_IX_TRANSFER) => format!("token transfer {} → {}", amount.unwrap_or(0), acc(1)),
        Some(TOKEN_IX_TRANSFER_CHECKED) => {
            let dec = ix.data.get(9).copied().unwrap_or(0);
            format!(
                "token transfer {} (mint {}) → {}",
                fmt_units(u128::from(amount.unwrap_or(0)), u32::from(dec)),
                acc(1),
                acc(2)
            )
        }
        Some(op @ (TOKEN_IX_APPROVE | TOKEN_IX_APPROVE_CHECKED)) => {
            let delegate = acc(if op == TOKEN_IX_APPROVE { 1 } else { 2 });
            if amount == Some(u64::MAX) {
                d.risky.get_or_insert_with(|| format!("unlimited token approval to {delegate}"));
            }
            format!("token approve {} to {delegate}", amount.unwrap_or(0))
        }
        Some(TOKEN_IX_SET_AUTHORITY) => {
            d.risky.get_or_insert_with(|| "changes a token account authority".to_owned());
            "token set authority".to_owned()
        }
        Some(TOKEN_IX_CLOSE) => format!("close token account {}", acc(0)),
        _ => "token program call".to_owned(),
    }
}

// ── EVM ──

const SEL_TRANSFER: &str = "a9059cbb";
const SEL_APPROVE: &str = "095ea7b3";
const SEL_TRANSFER_FROM: &str = "23b872dd";
const SEL_SET_APPROVAL_FOR_ALL: &str = "a22cb465";
const SEL_INCREASE_ALLOWANCE: &str = "39509351";
/// Approvals at or above 2^255 are "unlimited" in practice.
const UNLIMITED_TOP_BIT: u8 = 0x80;
const WORD: usize = 32;

/// EIP-712 primary types that hand over tokens or sell assets off-chain:
/// always asked, never covered by a grant.
pub const RISKY_TYPED: [&str; 7] = [
    "Permit",
    "PermitSingle",
    "PermitBatch",
    "PermitTransferFrom",
    "PermitBatchTransferFrom",
    "PermitWitnessTransferFrom",
    "OrderComponents",
];

fn json_str<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(serde_json::Value::as_str)
}

/// Hex or decimal quantity (JSON string or number) as 32 big-endian bytes.
pub fn quantity(v: Option<&serde_json::Value>) -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    match v {
        None | Some(serde_json::Value::Null) => Ok(out),
        Some(serde_json::Value::Number(n)) => {
            let n = n.as_u64().ok_or("quantity must be a whole number")?;
            out[24..].copy_from_slice(&n.to_be_bytes());
            Ok(out)
        }
        Some(serde_json::Value::String(s)) => {
            let s = s.trim();
            if let Some(h) = s.strip_prefix("0x") {
                let h = if h.len() % 2 == 1 { format!("0{h}") } else { h.to_owned() };
                let b = hex_decode(&h).ok_or("bad hex quantity")?;
                let b = strip_leading_zeros(&b);
                if b.len() > 32 {
                    return Err("quantity too large".into());
                }
                out[32 - b.len()..].copy_from_slice(b);
                Ok(out)
            } else {
                dec_to_be32(s).ok_or_else(|| "bad decimal quantity".to_owned())
            }
        }
        Some(_) => Err("bad quantity".into()),
    }
}

fn strip_leading_zeros(b: &[u8]) -> &[u8] {
    let i = b.iter().position(|x| *x != 0).unwrap_or(b.len());
    &b[i..]
}

/// u128 of a 32-byte big-endian number, `None` if it does not fit.
pub fn be32_to_u128(b: &[u8; 32]) -> Option<u128> {
    b[..16].iter().all(|x| *x == 0).then(|| u128::from_be_bytes(b[16..].try_into().unwrap_or_default()))
}

fn decode_evm_tx(tx: &serde_json::Value, chain: &Chain) -> Result<Decoded, String> {
    let mut d = Decoded::default();
    if let (Some(id), Chain::Evm { chain_id }) = (tx.get("chainId"), chain) {
        let got = match id {
            serde_json::Value::String(s) => parse_u64_any(s),
            serde_json::Value::Number(n) => n.as_u64(),
            _ => None,
        };
        if got.is_some_and(|g| g != *chain_id) {
            return Err(format!("transaction chainId {id} does not match {chain}"));
        }
    }
    let value = quantity(tx.get("value"))?;
    d.native = be32_to_u128(&value).ok_or("value too large")?;
    let data = match json_str(tx, "data").or_else(|| json_str(tx, "input")) {
        Some(h) => hex_decode(h.trim_start_matches("0x")).ok_or("bad hex data")?,
        None => Vec::new(),
    };
    let to = json_str(tx, "to").map(str::to_ascii_lowercase);
    match &to {
        None => {
            d.lines.push(format!("deploy a contract ({} bytes)", data.len()));
            d.risky = Some("deploys a contract".into());
            d.summary = "EVM tx · contract deployment".into();
            return Ok(d);
        }
        Some(to) => d.targets.push(to.clone()),
    }
    let to = to.unwrap_or_default();
    if d.native > 0 {
        d.lines.push(format!("send {} ETH → {to}", fmt_units(d.native, 18)));
    }
    let call = if data.len() >= 4 { Some(hex_lower(&data[..4])) } else { None };
    let arg = |i: usize| data.get(4 + i * WORD..4 + (i + 1) * WORD);
    let addr = |i: usize| arg(i).map(|w| format!("0x{}", hex_lower(&w[12..]))).unwrap_or_else(|| "?".into());
    let amount = |i: usize| -> (String, bool) {
        match arg(i).and_then(|w| <[u8; 32]>::try_from(w).ok()) {
            Some(w) => (be32_to_dec(&w), w[0] & UNLIMITED_TOP_BIT != 0),
            None => ("?".into(), false),
        }
    };
    let what = match call.as_deref() {
        None => "plain transfer".to_owned(),
        Some(SEL_TRANSFER) => format!("token {to}: transfer {} → {}", amount(1).0, addr(0)),
        Some(SEL_TRANSFER_FROM) => {
            format!("token {to}: transferFrom {} → {} amount {}", addr(0), addr(1), amount(2).0)
        }
        Some(sel @ (SEL_APPROVE | SEL_INCREASE_ALLOWANCE)) => {
            let (amt, unlimited) = amount(1);
            if unlimited {
                d.risky = Some(format!("unlimited token approval to {}", addr(0)));
            }
            let verb = if sel == SEL_APPROVE { "approve" } else { "increaseAllowance" };
            format!("token {to}: {verb} {} for {}", if unlimited { "UNLIMITED".into() } else { amt }, addr(0))
        }
        Some(SEL_SET_APPROVAL_FOR_ALL) => {
            let on = arg(1).is_some_and(|w| w[31] == 1);
            if on {
                d.risky = Some(format!("gives {} control of every NFT in the collection", addr(0)));
            }
            format!("collection {to}: setApprovalForAll({}, {on})", addr(0))
        }
        Some(sel) => format!("call {to} selector 0x{sel} ({} bytes)", data.len()),
    };
    d.lines.push(what.clone());
    d.summary = if d.native > 0 && call.is_none() {
        format!("EVM tx · send {} ETH", fmt_units(d.native, 18))
    } else {
        format!("EVM tx · {what}")
    };
    Ok(d)
}

fn decode_typed_data(v: &serde_json::Value) -> Result<Decoded, String> {
    let primary = json_str(v, "primaryType").ok_or("typed data has no primaryType")?;
    let domain = v.get("domain").cloned().unwrap_or_default();
    let mut d = Decoded::default();
    let name = json_str(&domain, "name").unwrap_or("?");
    if let Some(c) = json_str(&domain, "verifyingContract") {
        d.targets.push(c.to_ascii_lowercase());
    }
    d.lines.push(format!("domain: {name} {}", domain.get("chainId").map(|c| format!("chain {c}")).unwrap_or_default()));
    if let Some(msg) = v.get("message").and_then(serde_json::Value::as_object) {
        for (k, val) in msg.iter().take(20) {
            let s = val.to_string();
            d.lines.push(format!("{k}: {}", s.chars().take(120).collect::<String>()));
        }
    }
    if RISKY_TYPED.contains(&primary) {
        d.risky = Some(format!("{primary} lets the receiver move your assets without another signature"));
    }
    d.summary = format!("typed data · {primary} · {name}");
    Ok(d)
}

// ── Grants ────────────────────────────────────────────────────────────────

/// Caps and lifetime of a standing grant. Every set cap must hold.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantLimits {
    /// Grant stops at this time.
    pub expires_at: Option<DateTime<Utc>>,
    /// Grant stops when the card is done or failed (card scope only).
    #[serde(default)]
    pub until_done: bool,
    pub max_signs: Option<u32>,
    #[serde(default, with = "opt_u128_str")]
    pub max_native_per_tx: Option<u128>,
    /// Over the last 24 h of this grant.
    #[serde(default, with = "opt_u128_str")]
    pub max_native_per_day: Option<u128>,
    /// Programs / contracts the grant covers; empty = any.
    #[serde(default)]
    pub allowed_targets: Vec<String>,
}

/// Longest a grant may run.
pub const GRANT_MAX_HOURS: i64 = 24 * 30;

impl GrantLimits {
    /// A grant must end: an expiry (at most `GRANT_MAX_HOURS` away) or,
    /// for a card, `until_done`.
    pub fn validate(&self, scope: &Scope, now: DateTime<Utc>) -> Result<(), String> {
        if self.until_done && scope.card_id().is_none() {
            return Err("\"until done\" needs a card".into());
        }
        match self.expires_at {
            Some(t) if t <= now => return Err("expiry is in the past".into()),
            Some(t) if t > now + Duration::hours(GRANT_MAX_HOURS) => {
                return Err(format!("a grant may last at most {GRANT_MAX_HOURS} hours"));
            }
            None if !self.until_done => return Err("a grant needs an expiry or \"until done\"".into()),
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletGrant {
    pub id: i64,
    pub agent: String,
    pub scope: Scope,
    pub chain: Chain,
    pub limits: GrantLimits,
    pub uses: u32,
    pub revoked: bool,
}

/// Why a grant does not cover a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantMiss {
    Revoked,
    Expired,
    OtherAgent,
    OtherScope,
    OtherChain,
    TaskClosed,
    Risky(String),
    SignsUsed,
    OverPerTx,
    OverPerDay,
    TargetNotAllowed(String),
}

impl fmt::Display for GrantMiss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Revoked => write!(f, "grant revoked"),
            Self::Expired => write!(f, "grant expired"),
            Self::OtherAgent => write!(f, "grant is for another agent"),
            Self::OtherScope => write!(f, "grant is for another task"),
            Self::OtherChain => write!(f, "grant is for another chain"),
            Self::TaskClosed => write!(f, "the task is finished"),
            Self::Risky(why) => write!(f, "always asked: {why}"),
            Self::SignsUsed => write!(f, "grant signature limit reached"),
            Self::OverPerTx => write!(f, "over the per-transaction cap"),
            Self::OverPerDay => write!(f, "over the daily cap"),
            Self::TargetNotAllowed(t) => write!(f, "{t} is not on the grant's list"),
        }
    }
}

/// State a grant check needs from outside the request.
#[derive(Debug, Clone, Copy)]
pub struct GrantContext<'a> {
    pub agent: &'a str,
    pub scope: &'a Scope,
    pub chain: &'a Chain,
    pub now: DateTime<Utc>,
    /// Native already signed under this grant in the last 24 h.
    pub spent_today: u128,
    /// The scope's card is still open (not done / failed). Always true for chats.
    pub scope_open: bool,
}

impl WalletGrant {
    pub fn covers(&self, d: &Decoded, cx: &GrantContext<'_>) -> Result<(), GrantMiss> {
        let l = &self.limits;
        if self.revoked {
            return Err(GrantMiss::Revoked);
        }
        if l.expires_at.is_some_and(|t| cx.now >= t) {
            return Err(GrantMiss::Expired);
        }
        if self.agent != cx.agent {
            return Err(GrantMiss::OtherAgent);
        }
        if &self.scope != cx.scope {
            return Err(GrantMiss::OtherScope);
        }
        if &self.chain != cx.chain {
            return Err(GrantMiss::OtherChain);
        }
        if l.until_done && !cx.scope_open {
            return Err(GrantMiss::TaskClosed);
        }
        if let Some(why) = &d.risky {
            return Err(GrantMiss::Risky(why.clone()));
        }
        if l.max_signs.is_some_and(|m| self.uses >= m) {
            return Err(GrantMiss::SignsUsed);
        }
        if l.max_native_per_tx.is_some_and(|m| d.native > m) {
            return Err(GrantMiss::OverPerTx);
        }
        if l.max_native_per_day.is_some_and(|m| cx.spent_today.saturating_add(d.native) > m) {
            return Err(GrantMiss::OverPerDay);
        }
        if !l.allowed_targets.is_empty()
            && let Some(t) = d.targets.iter().find(|t| {
                t.as_str() != COMPUTE_BUDGET_PROGRAM
                    && !l.allowed_targets.iter().any(|a| a.eq_ignore_ascii_case(t))
            })
        {
            return Err(GrantMiss::TargetNotAllowed(t.clone()));
        }
        Ok(())
    }
}

// ── Encoding helpers (pure, no deps) ────────────────────────────────────

const B58: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

pub fn b58_encode(bytes: &[u8]) -> String {
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    let mut digits: Vec<u8> = Vec::with_capacity(bytes.len() * 2);
    for &b in &bytes[zeros..] {
        let mut carry = u32::from(b);
        for d in &mut digits {
            carry += u32::from(*d) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let mut s = String::with_capacity(zeros + digits.len());
    s.extend(std::iter::repeat_n('1', zeros));
    s.extend(digits.iter().rev().map(|d| B58[usize::from(*d)] as char));
    s
}

pub fn b58_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    let zeros = s.bytes().take_while(|c| *c == b'1').count();
    let mut bytes: Vec<u8> = Vec::with_capacity(s.len());
    for c in s.bytes().skip(zeros) {
        let mut carry = B58.iter().position(|x| *x == c)? as u32;
        for b in &mut bytes {
            carry += u32::from(*b) * 58;
            *b = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            bytes.push((carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let mut out = vec![0u8; zeros];
    out.extend(bytes.iter().rev());
    Some(out)
}

pub fn hex_lower(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

pub fn hex_decode(h: &str) -> Option<Vec<u8>> {
    let h = h.strip_prefix("0x").unwrap_or(h);
    if !h.len().is_multiple_of(2) {
        return None;
    }
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(h.get(i..i + 2)?, 16).ok()).collect()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                s.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in clean {
        let v = match c {
            b'-' => 62,
            b'_' => 63,
            _ => B64.iter().position(|x| *x == c)? as u32,
        };
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// `amount / 10^decimals` with trailing zeros trimmed.
pub fn fmt_units(amount: u128, decimals: u32) -> String {
    let base = 10u128.pow(decimals);
    let whole = amount / base;
    let frac = amount % base;
    if frac == 0 {
        return whole.to_string();
    }
    let f = format!("{frac:0width$}", width = decimals as usize);
    format!("{whole}.{}", f.trim_end_matches('0'))
}

/// Decimal string of a 32-byte big-endian number.
pub fn be32_to_dec(b: &[u8; 32]) -> String {
    let mut n = b.to_vec();
    let mut digits = Vec::new();
    while n.iter().any(|x| *x != 0) {
        let mut rem = 0u32;
        for x in &mut n {
            let cur = (rem << 8) | u32::from(*x);
            *x = (cur / 10) as u8;
            rem = cur % 10;
        }
        digits.push(b'0' + rem as u8);
    }
    if digits.is_empty() {
        return "0".into();
    }
    digits.reverse();
    String::from_utf8(digits).unwrap_or_default()
}

fn dec_to_be32(s: &str) -> Option<[u8; 32]> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for c in s.bytes() {
        let mut carry = u32::from(c - b'0');
        for x in out.iter_mut().rev() {
            let cur = u32::from(*x) * 10 + carry;
            *x = (cur & 0xff) as u8;
            carry = cur >> 8;
        }
        if carry != 0 {
            return None;
        }
    }
    Some(out)
}

/// u128 as a JSON string (JS numbers lose precision past 2^53).
pub mod u128_str {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &u128, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&v.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u128, D::Error> {
        let s = String::deserialize(d)?;
        s.trim().parse().map_err(serde::de::Error::custom)
    }
}

pub mod opt_u128_str {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<u128>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(v) => s.serialize_str(&v.to_string()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u128>, D::Error> {
        let v = Option::<serde_json::Value>::deserialize(d)?;
        match v {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::String(s)) if s.trim().is_empty() => Ok(None),
            Some(serde_json::Value::String(s)) => s.trim().parse().map(Some).map_err(serde::de::Error::custom),
            Some(serde_json::Value::Number(n)) => {
                n.as_u64().map(|n| Some(u128::from(n))).ok_or_else(|| serde::de::Error::custom("bad amount"))
            }
            Some(_) => Err(serde::de::Error::custom("bad amount")),
        }
    }
}

// ── Rows (SQL lives in backend/src/infra/postgres/wallet.rs) ─────────────

/// A stored wallet, without its sealed key.
#[derive(Debug, Clone, Serialize)]
pub struct WalletRow {
    pub id: i64,
    pub agent: String,
    pub family: String,
    pub address: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WalletRequestRow {
    pub id: i64,
    pub agent: String,
    pub scope: String,
    pub card_id: Option<i64>,
    pub chain: String,
    pub kind: String,
    pub payload: String,
    pub payload_hash: String,
    pub send: bool,
    pub reason: String,
    pub origin: String,
    pub decoded: Decoded,
    pub status: String,
    /// JSON of the signed output, kept so a retry gets the same answer.
    pub result: Option<String>,
    pub error: Option<String>,
    pub grant_id: Option<i64>,
    pub decided_by: Option<String>,
    pub created_at: String,
    pub decided_at: Option<String>,
}

impl WalletRequestRow {
    pub fn status(&self) -> Option<RequestStatus> {
        RequestStatus::parse(&self.status)
    }
}

/// A request to store.
#[derive(Debug, Clone)]
pub struct NewWalletRequest {
    pub agent: String,
    pub scope: Scope,
    pub req: SignRequest,
    pub decoded: Decoded,
}

#[derive(Debug, Clone, Serialize)]
pub struct WalletGrantRow {
    pub id: i64,
    pub agent: String,
    pub scope: String,
    pub card_id: Option<i64>,
    pub chain: String,
    pub limits: GrantLimits,
    pub uses: i32,
    pub revoked: bool,
    pub request_id: Option<i64>,
    pub created_by: String,
    pub created_at: String,
    pub revoked_at: Option<String>,
}

impl WalletGrantRow {
    pub fn to_grant(&self) -> Option<WalletGrant> {
        Some(WalletGrant {
            id: self.id,
            agent: self.agent.clone(),
            scope: Scope::parse(&self.scope)?,
            chain: Chain::parse(&self.chain)?,
            limits: self.limits.clone(),
            uses: u32::try_from(self.uses).unwrap_or(0),
            revoked: self.revoked,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WalletSignatureRow {
    pub id: i64,
    pub request_id: i64,
    pub grant_id: Option<i64>,
    pub agent: String,
    pub scope: String,
    pub card_id: Option<i64>,
    pub chain: String,
    pub kind: String,
    pub native: String,
    pub summary: String,
    pub tx_ref: Option<String>,
    pub created_at: String,
}

/// Default and largest page of the wallet lists.
pub const WALLET_LIST_DEFAULT: i64 = 100;
pub const WALLET_LIST_MAX: i64 = 500;
