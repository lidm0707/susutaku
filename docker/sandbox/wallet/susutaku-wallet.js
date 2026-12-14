// susutaku wallet bridge for the sandbox. The key is NOT here: every
// signature is a request file the backend reads from this work tree
// (/workspace/.wallet/req-<id>.json), checks against the owner's approval or
// a grant for this task, signs, and answers (res-<id>.json).
//
//   const { attachWallet } = require("susutaku-wallet");
//   await attachWallet(context, { reason: "pay the invoice of task 12" });
//   // pages now see window.solana / window.phantom.solana / window.ethereum
//
// A request the owner has not answered yet throws code 4100 ("pending"):
// stop, report the request id, and retry the same action once approved.
"use strict";

const fs = require("fs");
const path = require("path");
const crypto = require("crypto");

const DIR = process.env.SUSUTAKU_WALLET_DIR || "/workspace/.wallet";
const CONFIG = path.join(DIR, "config.json");
const POLL_MS = 500;
/// Default wait for an answer; keep it under the sandbox command timeout.
const WAIT_MS = Number(process.env.SUSUTAKU_WALLET_WAIT_MS || 25000);
const CODE_DENIED = 4001;
const CODE_PENDING = 4100;
const CODE_UNSUPPORTED = 4200;

function config() {
  try {
    return JSON.parse(fs.readFileSync(CONFIG, "utf8"));
  } catch {
    throw walletError(
      CODE_UNSUPPORTED,
      `no wallet bridge here (${CONFIG} missing): only agent sandboxes started by susutaku have one`,
    );
  }
}

function walletError(code, message, extra) {
  const e = new Error(message);
  e.code = code;
  Object.assign(e, extra || {});
  return e;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/// One signing request. Resolves with the backend's result object.
async function request({ chain, kind, payload, send = false, reason = "", origin = "" }, opts = {}) {
  config();
  const id = `${Date.now().toString(36)}-${crypto.randomBytes(6).toString("hex")}`;
  const req = path.join(DIR, `req-${id}.json`);
  const res = path.join(DIR, `res-${id}.json`);
  fs.writeFileSync(req, JSON.stringify({ chain, kind, payload, send, reason, origin }));
  const deadline = Date.now() + (opts.waitMs ?? WAIT_MS);
  let last = null;
  while (Date.now() < deadline) {
    await sleep(POLL_MS);
    try {
      last = JSON.parse(fs.readFileSync(res, "utf8"));
    } catch {
      continue;
    }
    if (last.status !== "pending") break;
  }
  // the request lives on in the backend (pending): a retry of the same
  // payload finds it, so the files are not needed any more either way
  for (const f of [req, res]) fs.rmSync(f, { force: true });
  if (!last) throw walletError(CODE_PENDING, "the wallet bridge did not answer yet (is the backend running?)");
  switch (last.status) {
    case "signed":
      return last.result;
    case "denied":
      throw walletError(CODE_DENIED, `owner denied request #${last.request_id}`, { requestId: last.request_id });
    case "pending":
      throw walletError(
        CODE_PENDING,
        `waiting for the owner to approve request #${last.request_id} (${last.summary || kind}) on the Wallet page — ` +
          "stop here, report it, and retry the same action after it is approved",
        { requestId: last.request_id },
      );
    default:
      throw walletError(CODE_DENIED, last.error || "wallet request failed", { requestId: last.request_id });
  }
}

function pickChain(cfg, family, wanted) {
  if (wanted) return wanted;
  const fromRpc = Object.keys(cfg.rpc || {}).find((c) => c.startsWith(`${family}:`));
  return fromRpc || (family === "solana" ? "solana:mainnet" : "evm:1");
}

async function rpcCall(cfg, chain, method, params) {
  const url = (cfg.rpc || {})[chain];
  if (!url) throw walletError(CODE_UNSUPPORTED, `no RPC URL for ${chain} (owner: Wallet page → wallets)`);
  const r = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  const j = await r.json();
  if (j.error) throw walletError(j.error.code || -32000, j.error.message || "rpc error");
  return j.result;
}

const READ_ONLY_FORBIDDEN = new Set(["eth_sign", "eth_signTypedData", "eth_signTypedData_v3"]);

/// Handles one call from the page provider (runs in Node).
function makeHandler(opts) {
  let evmChain = null;
  return async (source, call) => {
    const cfg = config();
    const origin = (() => {
      try {
        return new URL(source.page.url()).origin;
      } catch {
        return "";
      }
    })();
    const reason = opts.reason || "";
    const waitMs = opts.waitMs;
    const sol = pickChain(cfg, "solana", opts.solana);
    evmChain = evmChain || pickChain(cfg, "evm", opts.evm);
    const ask = (chain, kind, payload, send = false) =>
      request({ chain, kind, payload, send, reason, origin }, { waitMs });
    const p = call.params || [];
    switch (call.method) {
      case "config":
        return {
          solana: cfg.addresses?.solana || null,
          evm: cfg.addresses?.evm || null,
          solanaChain: sol,
          evmChainId: Number(evmChain.split(":")[1]),
        };
      // Solana
      case "sol_signTransaction":
        return ask(sol, "sol_transaction", p[0]);
      case "sol_signAndSendTransaction":
        return ask(sol, "sol_transaction", p[0], true);
      case "sol_signMessage":
        return ask(sol, "sol_message", p[0]);
      // EVM
      case "eth_chainId":
        return `0x${Number(evmChain.split(":")[1]).toString(16)}`;
      case "wallet_switchEthereumChain": {
        const id = parseInt(p[0]?.chainId, 16);
        if (!id) throw walletError(-32602, "bad chainId");
        evmChain = `evm:${id}`;
        return null;
      }
      case "personal_sign": {
        const r = await ask(evmChain, "evm_personal_sign", p[0]);
        return r.signature;
      }
      case "eth_signTypedData_v4": {
        const r = await ask(evmChain, "evm_typed_data", typeof p[1] === "string" ? p[1] : JSON.stringify(p[1]));
        return r.signature;
      }
      case "eth_sendTransaction": {
        const r = await ask(evmChain, "evm_transaction", p[0], true);
        return r.hash;
      }
      case "eth_signTransaction": {
        const r = await ask(evmChain, "evm_transaction", p[0]);
        return r.raw;
      }
      default:
        if (READ_ONLY_FORBIDDEN.has(call.method)) {
          throw walletError(CODE_UNSUPPORTED, `${call.method} is not supported (blind signing)`);
        }
        return rpcCall(cfg, evmChain, call.method, p);
    }
  };
}

// Runs in the page. Talks to Node through the exposed binding only.
function pageProvider() {
  const call = async (method, params) => {
    const r = await window.__susutakuWallet({ method, params });
    if (r && r.err) throw Object.assign(new Error(r.err.message), { code: r.err.code });
    return r ? r.ok : undefined;
  };
  const listeners = {};
  const emit = (ev, ...a) => (listeners[ev] || []).forEach((f) => { try { f(...a); } catch {} });
  const on = (ev, f) => ((listeners[ev] = listeners[ev] || []).push(f), undefined);
  const off = (ev, f) => (listeners[ev] = (listeners[ev] || []).filter((x) => x !== f));
  const b64 = (u8) => btoa(String.fromCharCode(...u8));
  const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
  const B58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
  const unb58 = (s) => {
    let bytes = [];
    for (const c of s) {
      let carry = B58.indexOf(c);
      for (let i = 0; i < bytes.length; i++) { carry += bytes[i] * 58; bytes[i] = carry & 255; carry >>= 8; }
      while (carry) { bytes.push(carry & 255); carry >>= 8; }
    }
    for (const c of s) { if (c === "1") bytes.push(0); else break; }
    return Uint8Array.from(bytes.reverse());
  };
  let cfgP = null;
  const cfg = () => (cfgP = cfgP || call("config", []));
  const pk = (addr) => ({
    toBase58: () => addr,
    toString: () => addr,
    toBytes: () => unb58(addr),
    toBuffer: () => unb58(addr),
    equals: (o) => String(o) === addr,
  });
  const serializeTx = (tx) => {
    try {
      return tx.serialize({ requireAllSignatures: false, verifySignatures: false });
    } catch {
      return tx.serialize();
    }
  };
  const rebuild = (tx, bytes) => {
    const C = tx.constructor;
    if (typeof C.deserialize === "function") return C.deserialize(bytes);
    if (typeof C.from === "function") return C.from(bytes);
    return bytes;
  };

  const solana = {
    isPhantom: true,
    isSusutaku: true,
    publicKey: null,
    isConnected: false,
    async connect() {
      const c = await cfg();
      if (!c.solana) throw Object.assign(new Error("this agent has no Solana wallet"), { code: 4100 });
      solana.publicKey = pk(c.solana);
      solana.isConnected = true;
      emit("connect", solana.publicKey);
      return { publicKey: solana.publicKey };
    },
    async disconnect() {
      solana.isConnected = false;
      emit("disconnect");
    },
    async signTransaction(tx) {
      const r = await call("sol_signTransaction", [b64(serializeTx(tx))]);
      return rebuild(tx, unb64(r.signed_tx));
    },
    async signAllTransactions(txs) {
      const out = [];
      for (const tx of txs) out.push(await solana.signTransaction(tx));
      return out;
    },
    async signAndSendTransaction(tx) {
      const r = await call("sol_signAndSendTransaction", [b64(serializeTx(tx))]);
      return { signature: r.signature, publicKey: solana.publicKey };
    },
    async signMessage(msg) {
      const bytes = typeof msg === "string" ? new TextEncoder().encode(msg) : msg;
      const r = await call("sol_signMessage", [b64(bytes)]);
      return { signature: unb58(r.signature), publicKey: solana.publicKey };
    },
    async request({ method, params }) {
      if (method === "connect") return solana.connect();
      if (method === "signMessage") return solana.signMessage(params?.message);
      throw Object.assign(new Error(`unsupported ${method}`), { code: 4200 });
    },
    on,
    off,
    removeListener: off,
  };

  const ethereum = {
    isSusutaku: true,
    isMetaMask: false,
    async request({ method, params }) {
      const c = await cfg();
      switch (method) {
        case "eth_requestAccounts":
        case "eth_accounts":
          if (!c.evm) {
            if (method === "eth_accounts") return [];
            throw Object.assign(new Error("this agent has no EVM wallet"), { code: 4100 });
          }
          if (method === "eth_requestAccounts") emit("connect", { chainId: await call("eth_chainId", []) });
          return [c.evm.toLowerCase()];
        case "net_version":
          return String(parseInt(await call("eth_chainId", []), 16));
        case "wallet_switchEthereumChain": {
          const r = await call(method, params || []);
          emit("chainChanged", params[0].chainId);
          return r;
        }
        default:
          return call(method, params || []);
      }
    },
    enable() {
      return ethereum.request({ method: "eth_requestAccounts" });
    },
    on,
    removeListener: off,
    off,
  };

  window.solana = solana;
  window.phantom = { solana };
  window.ethereum = ethereum;
  const info = {
    uuid: "4e0f8a0c-5c34-4d55-9d0a-5b1d0e7a0a11",
    name: "susutaku agent wallet",
    icon: "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1 1'/%3E",
    rdns: "dev.susutaku.wallet",
  };
  const announce = () =>
    window.dispatchEvent(new CustomEvent("eip6963:announceProvider", { detail: Object.freeze({ info, provider: ethereum }) }));
  window.addEventListener("eip6963:requestProvider", announce);
  announce();
}

/// Give every page of `context` the wallet providers.
async function attachWallet(context, opts = {}) {
  config();
  const handle = makeHandler(opts);
  // errors cross into the page as data so their EIP-1193 code survives
  await context.exposeBinding("__susutakuWallet", async (source, c) => {
    try {
      return { ok: await handle(source, c) };
    } catch (e) {
      return { err: { code: e.code ?? -32603, message: String(e.message || e) } };
    }
  });
  await context.addInitScript(`(${pageProvider.toString()})()`);
  return context;
}

module.exports = { attachWallet, request, config, CODE_DENIED, CODE_PENDING, CODE_UNSUPPORTED };
