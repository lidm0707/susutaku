import { useCallback, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  AlertTriangle,
  Check,
  KanbanSquare,
  KeyRound,
  Plus,
  RefreshCw,
  ShieldCheck,
  Trash2,
  Wallet as WalletIcon,
  X,
} from "lucide-react";
import {
  PARAM_CARD,
  answer_wallet_request,
  connect_events,
  create_wallet,
  delete_wallet,
  fetch_agents,
  fetch_wallet_balance,
  fetch_wallet_grants,
  fetch_wallet_requests,
  fetch_wallet_rpc,
  fetch_wallet_signatures,
  fetch_wallets,
  fmt_units,
  native_unit,
  revoke_wallet_grant,
  save_wallet_rpc,
  to_base_units,
  type Agent,
  type WalletGrant,
  type WalletGrantForm,
  type WalletKey,
  type WalletRequest,
  type WalletSignature,
} from "../lib.js";
import { SlideOver } from "../ui/Overlay.js";
import { Button } from "../ui/controls.js";
import { toast } from "../ui/Toast.js";

/// Tabs of the page, each renders itself.
enum Tab {
  Requests = "requests",
  Grants = "grants",
  History = "history",
  Wallets = "wallets",
}

const TABS: { id: Tab; label: string }[] = [
  { id: Tab.Requests, label: "requests" },
  { id: Tab.Grants, label: "grants" },
  { id: Tab.History, label: "history" },
  { id: Tab.Wallets, label: "wallets" },
];

/// How long an "always for this task" grant lasts.
enum GrantSpan {
  Hour = "1h",
  Day = "24h",
  UntilDone = "done",
}

const GRANT_SPANS: {
  id: GrantSpan;
  label: string;
  hours: number | null;
  card_only: boolean;
}[] = [
  { id: GrantSpan.Hour, label: "for 1 hour", hours: 1, card_only: false },
  { id: GrantSpan.Day, label: "for 24 hours", hours: 24, card_only: false },
  {
    id: GrantSpan.UntilDone,
    label: "until the task is done",
    hours: null,
    card_only: true,
  },
];

/// Pending requests refresh this often even without a websocket event.
const POLL_MS = 5000;
const FAMILIES = ["solana", "evm"] as const;

function when(iso: string | null): string {
  return iso ? new Date(iso).toLocaleString() : "—";
}

function scope_label(scope: string, card_id: number | null): string {
  if (card_id != null) return `task #${card_id}`;
  return scope.startsWith("chat:") ? "chat" : scope;
}

function amount(native: string, chain: string): string {
  const { unit, decimals } = native_unit(chain);
  return native && native !== "0"
    ? `${fmt_units(native, decimals)} ${unit}`
    : "—";
}

function short(s: string, n = 6): string {
  return s.length > n * 2 + 1 ? `${s.slice(0, n)}…${s.slice(-n)}` : s;
}

// ── requests ────────────────────────────────────────────────────────────

function GrantPicker({
  req,
  on_done,
}: {
  req: WalletRequest;
  on_done: () => void;
}) {
  const { unit, decimals } = native_unit(req.chain);
  // "until done" only makes sense for a task that is still going
  const card = req.card_id != null && !req.task_done;
  const [span, set_span] = useState<GrantSpan>(
    card ? GrantSpan.UntilDone : GrantSpan.Hour,
  );
  const [max_signs, set_max_signs] = useState("10");
  const [per_tx, set_per_tx] = useState(
    req.decoded.native !== "0" ? fmt_units(req.decoded.native, decimals) : "",
  );
  const [per_day, set_per_day] = useState("");
  const [only_targets, set_only_targets] = useState(true);
  const [busy, set_busy] = useState(false);

  async function give() {
    let form: WalletGrantForm;
    try {
      const s = GRANT_SPANS.find((g) => g.id === span)!;
      form = {
        hours: s.hours,
        until_done: s.id === GrantSpan.UntilDone,
        max_signs: max_signs.trim() ? Number(max_signs) : null,
        max_native_per_tx: to_base_units(per_tx, decimals),
        max_native_per_day: to_base_units(per_day, decimals),
        allowed_targets: only_targets ? req.decoded.targets : [],
      };
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e));
      return;
    }
    set_busy(true);
    try {
      await answer_wallet_request(req.id, "grant", form);
      toast(
        `approved — later requests of ${scope_label(req.scope, req.card_id)} pass within the caps`,
        "success",
      );
      on_done();
    } catch {
      /* api() already toasted */
    } finally {
      set_busy(false);
    }
  }

  return (
    <fieldset className="wallet-grant" disabled={busy}>
      <legend>always for this {req.card_id != null ? "task" : "chat"}</legend>
      <label>
        lasts
        <select
          value={span}
          onChange={(e) => set_span(e.target.value as GrantSpan)}
        >
          {GRANT_SPANS.filter((g) => card || !g.card_only).map((g) => (
            <option key={g.id} value={g.id}>
              {g.label}
            </option>
          ))}
        </select>
      </label>
      <label>
        max signatures
        <input
          inputMode="numeric"
          value={max_signs}
          onChange={(e) => set_max_signs(e.target.value)}
          placeholder="no cap"
        />
      </label>
      <label>
        max per transaction ({unit})
        <input
          inputMode="decimal"
          value={per_tx}
          onChange={(e) => set_per_tx(e.target.value)}
          placeholder="no cap"
        />
      </label>
      <label>
        max per 24 h ({unit})
        <input
          inputMode="decimal"
          value={per_day}
          onChange={(e) => set_per_day(e.target.value)}
          placeholder="no cap"
        />
      </label>
      {req.decoded.targets.length > 0 && (
        <label className="wallet-check">
          <input
            type="checkbox"
            checked={only_targets}
            onChange={(e) => set_only_targets(e.target.checked)}
          />
          only{" "}
          {req.decoded.targets.length === 1
            ? "this program / contract"
            : "these programs / contracts"}
          : {req.decoded.targets.map((t) => short(t)).join(", ")}
        </label>
      )}
      <Button variant="primary" onClick={() => void give()}>
        <ShieldCheck size={13} /> approve + grant
      </Button>
    </fieldset>
  );
}

function RequestDetail({
  req,
  on_done,
}: {
  req: WalletRequest;
  on_done: () => void;
}) {
  const navigate = useNavigate();
  const [busy, set_busy] = useState(false);
  const pending = req.status === "pending";

  async function answer(decision: "approve_once" | "deny") {
    set_busy(true);
    try {
      await answer_wallet_request(req.id, decision);
      toast(
        decision === "deny"
          ? `request #${req.id} denied`
          : `request #${req.id} approved once`,
        "success",
      );
      on_done();
    } catch {
      /* api() already toasted */
    } finally {
      set_busy(false);
    }
  }

  return (
    <div className="wallet-detail">
      <p className={`wallet-status s-${req.status}`}>{req.status}</p>
      <h3>{req.decoded.summary}</h3>
      {req.decoded.risky && (
        <p className="wallet-risky" role="alert">
          <AlertTriangle size={14} /> {req.decoded.risky} — always asked, a
          grant never covers it
        </p>
      )}
      <dl className="artifact-facts">
        <dt>agent</dt>
        <dd>{req.agent}</dd>
        <dt>from</dt>
        <dd>
          {req.card_id != null ? (
            <button
              type="button"
              className="link"
              onClick={() => navigate(`/task?${PARAM_CARD}=${req.card_id}`)}
            >
              <KanbanSquare size={12} /> task #{req.card_id}
            </button>
          ) : (
            scope_label(req.scope, req.card_id)
          )}
        </dd>
        <dt>chain</dt>
        <dd>{req.chain}</dd>
        <dt>amount</dt>
        <dd>{amount(req.decoded.native, req.chain)}</dd>
        {req.origin && (
          <>
            <dt>page</dt>
            <dd>{req.origin}</dd>
          </>
        )}
        <dt>asked</dt>
        <dd>{when(req.created_at)}</dd>
        {req.decided_by && (
          <>
            <dt>answered</dt>
            <dd>
              {req.decided_by} · {when(req.decided_at)}
            </dd>
          </>
        )}
        {req.grant_id != null && (
          <>
            <dt>grant</dt>
            <dd>#{req.grant_id}</dd>
          </>
        )}
      </dl>
      {req.reason && (
        <blockquote className="wallet-reason">
          <span className="sub">agent's reason</span>
          {req.reason}
        </blockquote>
      )}
      <section aria-label="what gets signed">
        <h4>what gets signed</h4>
        <ol className="wallet-lines">
          {req.decoded.lines.map((l, i) => (
            <li key={i}>{l}</li>
          ))}
        </ol>
        {req.decoded.targets.length > 0 && (
          <p className="sub">touches: {req.decoded.targets.join(", ")}</p>
        )}
        <details>
          <summary>raw payload</summary>
          <pre className="files-preview">{req.payload}</pre>
        </details>
      </section>
      {req.error && <p className="error">{req.error}</p>}
      {pending && (
        <>
          <footer className="wallet-actions">
            <Button
              variant="primary"
              disabled={busy}
              onClick={() => void answer("approve_once")}
            >
              <Check size={13} /> approve once
            </Button>
            <Button
              variant="danger"
              disabled={busy}
              onClick={() => void answer("deny")}
            >
              <X size={13} /> deny
            </Button>
          </footer>
          {!req.decoded.risky && <GrantPicker req={req} on_done={on_done} />}
        </>
      )}
    </div>
  );
}

function Requests({
  rows,
  on_open,
}: {
  rows: WalletRequest[];
  on_open: (r: WalletRequest) => void;
}) {
  if (rows.length === 0) {
    return (
      <div className="routine-empty">
        <WalletIcon size={28} />
        <p className="routine-empty-title">no wallet requests</p>
        <p className="routine-empty-hint">
          when an agent asks to sign, it waits here for you
        </p>
      </div>
    );
  }
  return (
    <>
      {rows.map((r) => (
        <article key={r.id} className={`artifact-row wallet-row s-${r.status}`}>
          <button
            type="button"
            className="artifact-row-main"
            onClick={() => on_open(r)}
          >
            <span className={`wallet-status s-${r.status}`}>{r.status}</span>
            {r.decoded.risky && <AlertTriangle size={13} aria-label="risky" />}
            <span className="artifact-row-name">{r.decoded.summary}</span>
            <span className="artifact-row-meta">
              {r.agent} · {scope_label(r.scope, r.card_id)} · {r.chain} ·{" "}
              {when(r.created_at)}
            </span>
          </button>
        </article>
      ))}
    </>
  );
}

// ── grants ──────────────────────────────────────────────────────────────

function grant_state(g: WalletGrant): string {
  if (g.revoked) return "revoked";
  if (g.limits.expires_at && new Date(g.limits.expires_at) < new Date())
    return "expired";
  if (g.limits.max_signs != null && g.uses >= g.limits.max_signs)
    return "used up";
  if (g.limits.until_done && g.task_done) return "task done";
  return "active";
}

function Grants({ rows, reload }: { rows: WalletGrant[]; reload: () => void }) {
  async function revoke(g: WalletGrant) {
    if (
      !window.confirm(
        `revoke grant #${g.id}? ${g.agent} will have to ask again`,
      )
    )
      return;
    try {
      await revoke_wallet_grant(g.id);
      toast(`grant #${g.id} revoked`, "success");
      reload();
    } catch {
      /* api() already toasted */
    }
  }
  if (rows.length === 0)
    return (
      <p className="empty">
        no grants — give one from a request with "always for this task"
      </p>
    );
  return (
    <table className="attachments-table wallet-table">
      <thead>
        <tr>
          <th scope="col">#</th>
          <th scope="col">agent</th>
          <th scope="col">for</th>
          <th scope="col">chain</th>
          <th scope="col">ends</th>
          <th scope="col">used</th>
          <th scope="col">caps</th>
          <th scope="col">state</th>
          <th scope="col" aria-label="actions" />
        </tr>
      </thead>
      <tbody>
        {rows.map((g) => {
          const state = grant_state(g);
          const l = g.limits;
          const caps = [
            l.max_native_per_tx &&
              `≤ ${amount(l.max_native_per_tx, g.chain)} / tx`,
            l.max_native_per_day &&
              `≤ ${amount(l.max_native_per_day, g.chain)} / 24 h`,
            l.allowed_targets.length > 0 &&
              `${l.allowed_targets.length} target(s)`,
          ].filter(Boolean);
          return (
            <tr key={g.id} className={state === "active" ? "" : "wallet-dim"}>
              <td>{g.id}</td>
              <td>{g.agent}</td>
              <td>{scope_label(g.scope, g.card_id)}</td>
              <td>{g.chain}</td>
              <td>
                {[
                  l.expires_at && when(l.expires_at),
                  l.until_done && "task done",
                ]
                  .filter(Boolean)
                  .join(" or ")}
              </td>
              <td>
                {g.uses}
                {l.max_signs != null ? ` / ${l.max_signs}` : ""}
              </td>
              <td>{caps.join(" · ") || "—"}</td>
              <td>
                <span className={`wallet-status s-${state.replace(" ", "-")}`}>
                  {state}
                </span>
              </td>
              <td>
                {!g.revoked && (
                  <button
                    type="button"
                    onClick={() => void revoke(g)}
                    title="revoke"
                    aria-label={`revoke grant ${g.id}`}
                  >
                    <X size={14} /> revoke
                  </button>
                )}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

// ── history ─────────────────────────────────────────────────────────────

function History({ rows }: { rows: WalletSignature[] }) {
  if (rows.length === 0) return <p className="empty">nothing signed yet</p>;
  return (
    <table className="attachments-table wallet-table">
      <thead>
        <tr>
          <th scope="col">when</th>
          <th scope="col">agent</th>
          <th scope="col">for</th>
          <th scope="col">chain</th>
          <th scope="col">what</th>
          <th scope="col">amount</th>
          <th scope="col">by</th>
          <th scope="col">tx</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((s) => (
          <tr key={s.id}>
            <td>{when(s.created_at)}</td>
            <td>{s.agent}</td>
            <td>{scope_label(s.scope, s.card_id)}</td>
            <td>{s.chain}</td>
            <td>{s.summary}</td>
            <td>{amount(s.native, s.chain)}</td>
            <td>
              {s.grant_id != null ? `grant #${s.grant_id}` : "approved once"}
            </td>
            <td title={s.tx_ref ?? ""}>
              {s.tx_ref ? (
                <button
                  type="button"
                  className="link"
                  onClick={() =>
                    void navigator.clipboard.writeText(s.tx_ref ?? "")
                  }
                >
                  {short(s.tx_ref)}
                </button>
              ) : (
                "—"
              )}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

// ── wallets + RPC ───────────────────────────────────────────────────────

function Balance({ w, chains }: { w: WalletKey; chains: string[] }) {
  const mine = chains.filter((c) => c.startsWith(w.family));
  const [chain, set_chain] = useState(mine[0] ?? "");
  const [shown, set_shown] = useState("");
  useEffect(() => set_chain((c) => c || mine[0] || ""), [mine.join()]); // eslint-disable-line react-hooks/exhaustive-deps
  if (mine.length === 0)
    return <span className="sub">add an RPC URL to see the balance</span>;
  async function check() {
    try {
      const b = await fetch_wallet_balance(w.id, chain);
      set_shown(`${fmt_units(b.balance, b.decimals)} ${b.unit}`);
    } catch {
      set_shown("");
    }
  }
  return (
    <span className="wallet-balance">
      <select
        value={chain}
        onChange={(e) => (set_chain(e.target.value), set_shown(""))}
        aria-label="chain"
      >
        {mine.map((c) => (
          <option key={c}>{c}</option>
        ))}
      </select>
      <button
        type="button"
        onClick={() => void check()}
        title="check balance"
        aria-label="check balance"
      >
        <RefreshCw size={12} />
      </button>
      {shown}
    </span>
  );
}

function Wallets({
  wallets,
  reload,
}: {
  wallets: WalletKey[];
  reload: () => void;
}) {
  const [agents, set_agents] = useState<Agent[]>([]);
  const [agent, set_agent] = useState("");
  const [family, set_family] = useState<(typeof FAMILIES)[number]>("solana");
  const [secret, set_secret] = useState("");
  const [rpc, set_rpc] = useState<[string, string][]>([]);
  const [busy, set_busy] = useState(false);

  useEffect(() => {
    fetch_agents()
      .then((list) => set_agents(list.filter((a) => a.id !== "new")))
      .catch(() => {});
    fetch_wallet_rpc()
      .then((m) => set_rpc(Object.entries(m)))
      .catch(() => {});
  }, []);

  async function add(e: React.FormEvent) {
    e.preventDefault();
    set_busy(true);
    try {
      const w = await create_wallet(agent, family, secret);
      set_secret("");
      toast(`${w.family} wallet for ${w.agent}: ${w.address}`, "success");
      reload();
    } catch {
      /* api() already toasted */
    } finally {
      set_busy(false);
    }
  }

  async function remove(w: WalletKey) {
    const ok = window.confirm(
      `delete the ${w.family} wallet of ${w.agent} (${w.address})?\n\nThe key is gone for good: anything still in it is lost unless you have the secret elsewhere.`,
    );
    if (!ok) return;
    try {
      await delete_wallet(w.id);
      toast("wallet deleted", "success");
      reload();
    } catch {
      /* api() already toasted */
    }
  }

  async function save_rpc(e: React.FormEvent) {
    e.preventDefault();
    try {
      const saved = await save_wallet_rpc(
        Object.fromEntries(rpc.filter(([c]) => c.trim())),
      );
      set_rpc(Object.entries(saved));
      toast("RPC URLs saved", "success");
    } catch {
      /* api() already toasted */
    }
  }

  const chains = rpc.map(([c]) => c).filter(Boolean);
  return (
    <div className="wallet-keys">
      {wallets.length === 0 ? (
        <p className="empty">
          no wallets yet — an agent can only ask to sign once it has one
        </p>
      ) : (
        <table className="attachments-table wallet-table">
          <thead>
            <tr>
              <th scope="col">agent</th>
              <th scope="col">family</th>
              <th scope="col">address</th>
              <th scope="col">balance</th>
              <th scope="col" aria-label="actions" />
            </tr>
          </thead>
          <tbody>
            {wallets.map((w) => (
              <tr key={w.id}>
                <td>{w.agent}</td>
                <td>{w.family}</td>
                <td>
                  <button
                    type="button"
                    className="link mono"
                    title="copy"
                    onClick={() =>
                      void navigator.clipboard.writeText(w.address)
                    }
                  >
                    {w.address}
                  </button>
                </td>
                <td>
                  <Balance w={w} chains={chains} />
                </td>
                <td>
                  <button
                    type="button"
                    onClick={() => void remove(w)}
                    title="delete"
                    aria-label={`delete wallet of ${w.agent}`}
                  >
                    <Trash2 size={14} />
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}

      <form
        className="settings-form wallet-form"
        onSubmit={add}
        aria-label="add wallet"
      >
        <h3>
          <KeyRound size={14} /> add a wallet
        </h3>
        <p className="sub">
          The key is sealed in the backend; the agent never sees it. Use a
          wallet made for the agent, holding only what it needs.
        </p>
        <label htmlFor="w-agent">agent</label>
        <select
          id="w-agent"
          value={agent}
          onChange={(e) => set_agent(e.target.value)}
          required
        >
          <option value="">— pick —</option>
          {agents.map((a) => (
            <option key={a.id} value={a.name}>
              {a.name}
            </option>
          ))}
        </select>
        <label htmlFor="w-family">family</label>
        <select
          id="w-family"
          value={family}
          onChange={(e) =>
            set_family(e.target.value as (typeof FAMILIES)[number])
          }
        >
          {FAMILIES.map((f) => (
            <option key={f}>{f}</option>
          ))}
        </select>
        <label htmlFor="w-secret">import secret (optional)</label>
        <input
          id="w-secret"
          type="password"
          autoComplete="off"
          value={secret}
          onChange={(e) => set_secret(e.target.value)}
          placeholder={
            family === "solana"
              ? "base58 key or [byte array] — blank = new"
              : "0x private key — blank = new"
          }
        />
        <div className="local-actions">
          <button type="submit" disabled={busy || !agent}>
            <Plus size={13} /> {secret ? "import" : "create"}
          </button>
        </div>
      </form>

      <form
        className="settings-form wallet-form"
        onSubmit={save_rpc}
        aria-label="RPC URLs"
      >
        <h3>RPC URLs</h3>
        <p className="sub">
          Needed to send transactions and show balances. Chains:{" "}
          <code>solana:mainnet</code>, <code>solana:devnet</code>,{" "}
          <code>evm:1</code>, <code>evm:8453</code>…
        </p>
        {rpc.map(([c, u], i) => (
          <div key={i} className="wallet-rpc-row">
            <input
              aria-label="chain"
              value={c}
              placeholder="evm:8453"
              onChange={(e) =>
                set_rpc(
                  rpc.map((r, j) => (j === i ? [e.target.value, r[1]] : r)),
                )
              }
            />
            <input
              aria-label="url"
              value={u}
              placeholder="https://…"
              onChange={(e) =>
                set_rpc(
                  rpc.map((r, j) => (j === i ? [r[0], e.target.value] : r)),
                )
              }
            />
            <button
              type="button"
              onClick={() => set_rpc(rpc.filter((_, j) => j !== i))}
              aria-label="remove"
            >
              <X size={13} />
            </button>
          </div>
        ))}
        <div className="local-actions">
          <button type="button" onClick={() => set_rpc([...rpc, ["", ""]])}>
            <Plus size={13} /> chain
          </button>
          <button type="submit">save</button>
        </div>
      </form>
    </div>
  );
}

// ── page ────────────────────────────────────────────────────────────────

/// Agent wallets: requests waiting for you, grants you gave, what was
/// signed, and the wallets themselves.
export default function Wallet() {
  const [tab, set_tab] = useState(Tab.Requests);
  const [only_pending, set_only_pending] = useState(true);
  const [requests, set_requests] = useState<WalletRequest[] | null>(null);
  const [grants, set_grants] = useState<WalletGrant[]>([]);
  const [sigs, set_sigs] = useState<WalletSignature[]>([]);
  const [wallets, set_wallets] = useState<WalletKey[]>([]);
  const [open, set_open] = useState<WalletRequest | null>(null);

  const load = useCallback(async () => {
    const [r, g, s, w] = await Promise.all([
      fetch_wallet_requests(only_pending ? "pending" : undefined).catch(
        () => [] as WalletRequest[],
      ),
      fetch_wallet_grants().catch(() => [] as WalletGrant[]),
      fetch_wallet_signatures().catch(() => [] as WalletSignature[]),
      fetch_wallets().catch(() => [] as WalletKey[]),
    ]);
    set_requests(r);
    set_grants(g);
    set_sigs(s);
    set_wallets(w);
    set_open((cur) => (cur ? (r.find((x) => x.id === cur.id) ?? cur) : cur));
  }, [only_pending]);

  useEffect(() => {
    void load();
    const t = window.setInterval(() => void load(), POLL_MS);
    const off = connect_events((e) => {
      if (e.kind === "wallet") void load();
    });
    return () => {
      window.clearInterval(t);
      off();
    };
  }, [load]);

  const waiting = (requests ?? []).filter((r) => r.status === "pending").length;
  const active_grants = grants.filter(
    (g) => grant_state(g) === "active",
  ).length;

  function body() {
    switch (tab) {
      case Tab.Requests:
        return (
          <>
            <div className="artifacts-filters wallet-sub">
              <div
                role="radiogroup"
                aria-label="which requests"
                className="seg"
              >
                <button
                  role="radio"
                  aria-checked={only_pending}
                  onClick={() => set_only_pending(true)}
                >
                  waiting
                </button>
                <button
                  role="radio"
                  aria-checked={!only_pending}
                  onClick={() => set_only_pending(false)}
                >
                  all
                </button>
              </div>
            </div>
            {requests === null ? (
              <p className="empty">loading…</p>
            ) : (
              <Requests rows={requests} on_open={set_open} />
            )}
          </>
        );
      case Tab.Grants:
        return <Grants rows={grants} reload={() => void load()} />;
      case Tab.History:
        return <History rows={sigs} />;
      case Tab.Wallets:
        return <Wallets wallets={wallets} reload={() => void load()} />;
    }
  }

  return (
    <main className="chat artifacts-page wallet-page">
      <header>
        <h1>wallet</h1>
        <span className="sub">
          {waiting} waiting · {active_grants} active grant
          {active_grants === 1 ? "" : "s"}
        </span>
      </header>
      <nav className="artifacts-filters" aria-label="wallet sections">
        <div role="tablist" className="seg">
          {TABS.map((t) => (
            <button
              key={t.id}
              role="tab"
              aria-selected={tab === t.id}
              onClick={() => set_tab(t.id)}
            >
              {t.label}
              {t.id === Tab.Requests && waiting > 0 && (
                <span className="wallet-count">{waiting}</span>
              )}
            </button>
          ))}
        </div>
      </nav>
      <section className="log artifacts-list" aria-label={tab}>
        {body()}
      </section>
      <SlideOver
        open={open != null}
        title={open ? `request #${open.id}` : ""}
        on_close={() => set_open(null)}
        size="half"
      >
        {open && (
          <RequestDetail
            req={open}
            on_done={() => {
              set_open(null);
              void load();
            }}
          />
        )}
      </SlideOver>
    </main>
  );
}
