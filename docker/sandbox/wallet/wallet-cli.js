#!/usr/bin/env node
// `wallet` — ask the agent's wallet for a signature from the shell.
// The key stays in the backend; the owner approves on the Wallet page.
"use strict";
const fs = require("fs");
const { request, config, CODE_PENDING } = require("/usr/local/lib/node_modules/susutaku-wallet");

const USAGE = `usage:
  wallet address                         addresses of this agent
  wallet sign-message <chain> <text>     solana:<cluster> or evm:<id>
  wallet sign-typed <evm:id> <file.json> EIP-712 typed data
  wallet send-evm <evm:id> <tx.json>     sign + send (to, value, data…)
  wallet sign-sol-tx <solana:c> <base64> [--send]
options: --reason "<why>" (shown to the owner), --wait <ms>`;

function flag(args, name) {
  const i = args.indexOf(name);
  if (i < 0) return undefined;
  const v = args[i + 1];
  args.splice(i, 2);
  return v;
}

async function main() {
  const args = process.argv.slice(2);
  const reason = flag(args, "--reason") || "";
  const wait = flag(args, "--wait");
  const send = args.includes("--send");
  const rest = args.filter((a) => a !== "--send");
  const [cmd, chain, arg] = rest;
  const opts = wait ? { waitMs: Number(wait) } : {};
  const go = (kind, payload, s = false) => request({ chain, kind, payload, send: s, reason }, opts);
  let out;
  switch (cmd) {
    case "address":
      out = config().addresses || {};
      break;
    case "sign-message":
      if (!chain || arg === undefined) throw new Error(USAGE);
      out = chain.startsWith("solana")
        ? await go("sol_message", Buffer.from(arg, "utf8").toString("base64"))
        : await go("evm_personal_sign", arg);
      break;
    case "sign-typed":
      out = await go("evm_typed_data", fs.readFileSync(arg, "utf8"));
      break;
    case "send-evm":
      out = await go("evm_transaction", JSON.parse(fs.readFileSync(arg, "utf8")), true);
      break;
    case "sign-sol-tx":
      out = await go("sol_transaction", arg, send);
      break;
    default:
      console.log(USAGE);
      return;
  }
  console.log(JSON.stringify(out, null, 2));
}

main().catch((e) => {
  console.error(`wallet: ${e.message}`);
  process.exit(e.code === CODE_PENDING ? 3 : 1);
});
