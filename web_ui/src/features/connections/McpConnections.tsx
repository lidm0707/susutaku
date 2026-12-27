import { useEffect, useState } from "react";
import { Plug, Plus, RefreshCw, Pencil, Trash2, Power, LogIn, LogOut } from "lucide-react";
import { toast } from "../../ui/Toast.jsx";
import {
  fetch_mcp_servers,
  save_mcp_server,
  remove_mcp_server,
  test_mcp_server,
  start_mcp_oauth,
  finish_mcp_oauth,
  disconnect_mcp_oauth,
  MCP_SECRET_MASK,
  MCP_OAUTH_CALLBACK_PATH,
  type McpOAuthConfig,
  type McpServerConfig,
  type McpServerView,
} from "../../lib.js";

type Kind = "stdio" | "http";

interface Draft {
  name: string;
  kind: Kind;
  enabled: boolean;
  command: string;
  /// args on one line, split on spaces
  args: string;
  /// KEY=value per line (env) or Name: value per line (headers)
  secrets: string;
  url: string;
  /// OAuth sign-in (http only); null = static headers only
  oauth: OAuthDraft | null;
}

interface OAuthDraft {
  client_id: string;
  client_secret: string;
  auth_url: string;
  token_url: string;
  /// one scope per line
  scopes: string;
  redirect_uri: string;
}

const EMPTY: Draft = { name: "", kind: "stdio", enabled: true, command: "", args: "", secrets: "", url: "", oauth: null };

const LOOPBACK_HOSTS = ["localhost", "127.0.0.1", "[::1]"];
/// Where a host-run backend listens; the fallback redirect for a UI opened
/// by private IP (providers accept loopback redirects only without a domain).
const BACKEND_LOOPBACK_ORIGIN = "http://localhost:8991";

/// The redirect URI to register at the provider: this UI's own origin when
/// it is a loopback or https address, else the backend's loopback address
/// (the browser will not load it — paste the address back instead).
function default_redirect_uri(): string {
  const { origin, hostname, protocol } = window.location;
  const usable = LOOPBACK_HOSTS.includes(hostname) || protocol === "https:";
  return `${usable ? origin : BACKEND_LOOPBACK_ORIGIN}${MCP_OAUTH_CALLBACK_PATH}`;
}

function empty_oauth(): OAuthDraft {
  return { client_id: "", client_secret: "", auth_url: "https://", token_url: "https://", scopes: "", redirect_uri: default_redirect_uri() };
}

const GOOGLE_AUTH_URL = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL = "https://oauth2.googleapis.com/token";
const GMAIL_MCP_URL = "https://gmailmcp.googleapis.com/mcp/v1";
const GMAIL_READONLY_SCOPE = "https://www.googleapis.com/auth/gmail.readonly";

/// Starting points; Gmail / Blender are just ordinary servers.
const PRESETS: { label: string; hint: string; draft: Draft }[] = [
  {
    label: "Blender",
    hint: "blender-mcp via uvx — needs the Blender add-on running",
    draft: { ...EMPTY, name: "blender", command: "uvx", args: "blender-mcp" },
  },
  {
    label: "Gmail (Google)",
    hint: "Google's own Gmail MCP server — sign in with an OAuth client from your Google Cloud project",
    draft: {
      ...EMPTY,
      name: "gmail",
      kind: "http",
      url: GMAIL_MCP_URL,
      oauth: { ...empty_oauth(), auth_url: GOOGLE_AUTH_URL, token_url: GOOGLE_TOKEN_URL, scopes: GMAIL_READONLY_SCOPE },
    },
  },
  {
    label: "Gmail (community)",
    hint: "community Gmail server via npx — run its auth step once first",
    draft: { ...EMPTY, name: "gmail", command: "npx", args: "-y @gongrzhe/server-gmail-autoauth-mcp" },
  },
  {
    label: "HTTP server",
    hint: "a remote Streamable HTTP server with a bearer / OAuth token",
    draft: { ...EMPTY, name: "remote", kind: "http", url: "https://", secrets: "Authorization: Bearer " },
  },
];

const ENV_SEP = "=";
const HEADER_SEP = ":";

function parse_pairs(text: string, sep: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of text.split("\n")) {
    const i = line.indexOf(sep);
    if (i <= 0) continue;
    out[line.slice(0, i).trim()] = line.slice(i + 1).trim();
  }
  return out;
}

function pairs_text(map: Record<string, string>, sep: string): string {
  return Object.entries(map)
    .map(([k, v]) => `${k}${sep === HEADER_SEP ? ": " : sep}${v}`)
    .join("\n");
}

function to_config(d: Draft): McpServerConfig {
  const base = { name: d.name.trim(), enabled: d.enabled };
  return d.kind === "stdio"
    ? {
        ...base,
        transport: "stdio",
        command: d.command.trim(),
        args: d.args.split(/\s+/).filter(Boolean),
        env: parse_pairs(d.secrets, ENV_SEP),
      }
    : {
        ...base,
        transport: "http",
        url: d.url.trim(),
        headers: parse_pairs(d.secrets, HEADER_SEP),
        ...(d.oauth ? { oauth: to_oauth(d.oauth) } : {}),
      };
}

function to_oauth(o: OAuthDraft): McpOAuthConfig {
  return {
    client_id: o.client_id.trim(),
    client_secret: o.client_secret.trim(),
    auth_url: o.auth_url.trim(),
    token_url: o.token_url.trim(),
    scopes: o.scopes.split(/\s+/).filter(Boolean),
    redirect_uri: o.redirect_uri.trim(),
  };
}

function oauth_draft(o: McpOAuthConfig): OAuthDraft {
  return { ...o, scopes: o.scopes.join("\n") };
}

function signed_in(s: McpServerView): boolean {
  return !!s.oauth?.refresh_token;
}

function to_draft(s: McpServerView): Draft {
  return s.transport === "stdio"
    ? { ...EMPTY, name: s.name, enabled: s.enabled, command: s.command, args: s.args.join(" "), secrets: pairs_text(s.env, ENV_SEP) }
    : {
        ...EMPTY,
        name: s.name,
        enabled: s.enabled,
        kind: "http",
        url: s.url,
        secrets: pairs_text(s.headers, HEADER_SEP),
        oauth: s.oauth ? oauth_draft(s.oauth) : null,
      };
}

function summary(s: McpServerView): string {
  return s.transport === "stdio" ? [s.command, ...s.args].join(" ") : s.url;
}

function light(s: McpServerView): { cls: string; text: string } {
  if (!s.enabled) return { cls: "off", text: "disabled" };
  if (s.oauth && !signed_in(s)) return { cls: "fail", text: "not signed in — press sign in" };
  if (s.connected) return { cls: "ok", text: `connected · ${s.tools.length} tool${s.tools.length === 1 ? "" : "s"}` };
  return { cls: "fail", text: s.error ? `error: ${s.error}` : "not connected yet" };
}

export default function McpConnections() {
  const [servers, setServers] = useState<McpServerView[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [busy, setBusy] = useState("");
  const [denied, setDenied] = useState("");
  /// server waiting for its sign-in to come back, and the pasted address
  const [signing, setSigning] = useState("");
  const [pasted, setPasted] = useState("");

  useEffect(() => {
    fetch_mcp_servers()
      .then(setServers)
      .catch((err: unknown) => setDenied(err instanceof Error ? err.message : String(err)));
  }, []);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    if (!draft) return;
    setBusy(draft.name);
    try {
      const list = await save_mcp_server(to_config(draft));
      setServers(list);
      const saved = list.find((s) => s.name === draft.name.trim());
      setDraft(null);
      if (saved) toast(`${saved.name}: ${light(saved).text}`, saved.connected || !saved.enabled ? "success" : "error");
    } catch {
      /* api() already toasted the reason */
    } finally {
      setBusy("");
    }
  }

  async function test(name: string) {
    setBusy(name);
    try {
      const s = await test_mcp_server(name);
      setServers((list) => list.map((x) => (x.name === name ? s : x)));
      toast(`${name}: ${light(s).text}`, s.connected ? "success" : "error");
    } catch {
      /* toasted */
    } finally {
      setBusy("");
    }
  }

  async function toggle(s: McpServerView) {
    const d = to_draft(s);
    setBusy(s.name);
    try {
      setServers(await save_mcp_server(to_config({ ...d, enabled: !s.enabled })));
    } catch {
      /* toasted */
    } finally {
      setBusy("");
    }
  }

  /// Open the provider's consent page in a new tab; the tab comes back to
  /// the backend callback, or the owner pastes its address below.
  async function sign_in(name: string) {
    try {
      const url = await start_mcp_oauth(name);
      window.open(url, "_blank", "noopener");
      setSigning(name);
      setPasted("");
    } catch {
      /* toasted */
    }
  }

  function signed(list: McpServerView[], name: string) {
    setServers(list);
    const s = list.find((x) => x.name === name);
    if (s && signed_in(s)) {
      setSigning("");
      toast(`${name}: ${light(s).text}`, s.connected ? "success" : "error");
    }
    return s;
  }

  async function finish_paste(e: React.FormEvent) {
    e.preventDefault();
    try {
      signed(await finish_mcp_oauth(pasted.trim()), signing);
    } catch {
      /* toasted */
    }
  }

  /// "I finished in the other tab": reload and see whether it signed in.
  async function check_signed(name: string) {
    try {
      const s = signed(await fetch_mcp_servers(), name);
      if (s && !signed_in(s)) toast(`${name}: not signed in yet`, "error");
    } catch {
      /* toasted */
    }
  }

  async function sign_out(name: string) {
    try {
      setServers(await disconnect_mcp_oauth(name));
      toast(`${name}: signed out`, "success");
    } catch {
      /* toasted */
    }
  }

  async function remove(name: string) {
    if (!window.confirm(`remove the connection ${name}?`)) return;
    try {
      setServers(await remove_mcp_server(name));
      toast(`removed ${name}`, "success");
    } catch {
      /* toasted */
    }
  }

  if (denied) {
    return (
      <section className="provider-section" aria-label="mcp connections">
        <h3>
          <Plug size={14} /> MCP connections
        </h3>
        <p className="sub">Only the owner can manage MCP connections ({denied}).</p>
      </section>
    );
  }

  const editing = draft !== null && servers.some((s) => s.name === draft.name);

  return (
    <section className="provider-section mcp-connections" aria-label="mcp connections">
      <h3>
        <Plug size={14} /> MCP connections
      </h3>
      <p className="sub">
        Connect MCP servers — Gmail, Blender, GitHub, anything that speaks MCP. Agents with the <code>mcp</code> tool
        call them as <code>Mcp(server:tool)</code> and ask you first unless an allow rule says otherwise. Stdio servers
        run as processes on the backend host.
      </p>

      {draft === null ? (
        <div className="local-presets" role="group" aria-label="add a server">
          <button type="button" onClick={() => setDraft({ ...EMPTY })}>
            <Plus size={14} /> add server
          </button>
          {PRESETS.map((p) => (
            <button key={p.label} type="button" title={p.hint} onClick={() => setDraft({ ...p.draft })}>
              {p.label}
            </button>
          ))}
        </div>
      ) : (
        <form className="settings-form mcp-form" onSubmit={save} aria-label="mcp server">
          <label htmlFor="mcp-name">name (the model writes TOOL: MCP name.tool …)</label>
          <input
            id="mcp-name"
            value={draft.name}
            onChange={(e) => setDraft({ ...draft, name: e.target.value })}
            placeholder="gmail"
            disabled={editing}
            spellCheck={false}
          />
          <div className="mcp-kind" role="radiogroup" aria-label="transport">
            {(["stdio", "http"] as Kind[]).map((k) => (
              <label key={k}>
                <input type="radio" name="mcp-kind" checked={draft.kind === k} onChange={() => setDraft({ ...draft, kind: k })} />
                {k === "stdio" ? "command (stdio)" : "URL (http)"}
              </label>
            ))}
          </div>
          {draft.kind === "stdio" ? (
            <>
              <label htmlFor="mcp-command">command</label>
              <input
                id="mcp-command"
                value={draft.command}
                onChange={(e) => setDraft({ ...draft, command: e.target.value })}
                placeholder="uvx"
                spellCheck={false}
              />
              <label htmlFor="mcp-args">arguments</label>
              <input
                id="mcp-args"
                value={draft.args}
                onChange={(e) => setDraft({ ...draft, args: e.target.value })}
                placeholder="blender-mcp"
                spellCheck={false}
              />
            </>
          ) : (
            <>
              <label htmlFor="mcp-url">server URL</label>
              <input
                id="mcp-url"
                value={draft.url}
                onChange={(e) => setDraft({ ...draft, url: e.target.value })}
                placeholder="https://example.com/mcp"
                spellCheck={false}
              />
            </>
          )}
          <label htmlFor="mcp-secrets">
            {draft.kind === "stdio" ? "environment (KEY=value per line)" : "headers (Name: value per line, e.g. an OAuth bearer token)"}
            {" — "}stored values show as {MCP_SECRET_MASK}; leave them to keep
          </label>
          <textarea
            id="mcp-secrets"
            rows={3}
            value={draft.secrets}
            onChange={(e) => setDraft({ ...draft, secrets: e.target.value })}
            spellCheck={false}
          />
          {draft.kind === "http" && (
            <label className="envvar-secret">
              <input
                type="checkbox"
                checked={draft.oauth !== null}
                onChange={(e) => setDraft({ ...draft, oauth: e.target.checked ? empty_oauth() : null })}
              />
              sign in with OAuth (the backend keeps the token fresh)
            </label>
          )}
          {draft.kind === "http" && draft.oauth && (
            <OAuthFields oauth={draft.oauth} onChange={(oauth) => setDraft({ ...draft, oauth })} />
          )}
          <label className="envvar-secret">
            <input type="checkbox" checked={draft.enabled} onChange={(e) => setDraft({ ...draft, enabled: e.target.checked })} />
            enabled
          </label>
          <div className="local-actions">
            <button type="submit" disabled={!!busy || !draft.name.trim()}>
              {busy ? "connecting…" : "save & connect"}
            </button>
            <button type="button" onClick={() => setDraft(null)}>
              cancel
            </button>
          </div>
        </form>
      )}

      {servers.length === 0 && draft === null && <p className="sub">No servers yet — pick a preset above.</p>}
      <ul className="mcp-list">
        {servers.map((s) => {
          const l = light(s);
          return (
            <li key={s.name}>
              <article className="mcp-server" aria-label={`mcp server ${s.name}`}>
                <header>
                  <span className={`mcp-light ${l.cls}`} aria-hidden="true" />
                  <strong>{s.name}</strong>
                  <code className="mcp-cmd">{summary(s)}</code>
                  <span className="mcp-actions">
                    {s.oauth && !signed_in(s) && (
                      <button type="button" aria-label={`sign in ${s.name}`} title="sign in with the provider" onClick={() => void sign_in(s.name)}>
                        <LogIn size={14} />
                      </button>
                    )}
                    {s.oauth && signed_in(s) && (
                      <button type="button" aria-label={`sign out ${s.name}`} title="sign out (forget the token)" onClick={() => void sign_out(s.name)}>
                        <LogOut size={14} />
                      </button>
                    )}
                    <button type="button" aria-label={`test ${s.name}`} title="reconnect and list tools" disabled={busy === s.name} onClick={() => void test(s.name)}>
                      <RefreshCw size={14} />
                    </button>
                    <button type="button" aria-label={`${s.enabled ? "disable" : "enable"} ${s.name}`} title={s.enabled ? "disable" : "enable"} onClick={() => void toggle(s)}>
                      <Power size={14} />
                    </button>
                    <button type="button" aria-label={`edit ${s.name}`} onClick={() => setDraft(to_draft(s))}>
                      <Pencil size={14} />
                    </button>
                    <button type="button" aria-label={`remove ${s.name}`} onClick={() => void remove(s.name)}>
                      <Trash2 size={14} />
                    </button>
                  </span>
                </header>
                <p className={`mcp-status ${l.cls}`} role="status">
                  {busy === s.name ? "connecting…" : l.text}
                </p>
                {signing === s.name && (
                  <form className="settings-form mcp-form" onSubmit={finish_paste} aria-label={`finish sign in ${s.name}`}>
                    <p className="sub">
                      Finish in the tab that opened. If it ends on a page that will not load, copy that tab's whole
                      address and paste it here.
                    </p>
                    <label htmlFor="mcp-oauth-paste">address the sign-in ended on</label>
                    <input
                      id="mcp-oauth-paste"
                      value={pasted}
                      onChange={(e) => setPasted(e.target.value)}
                      placeholder={`${s.oauth?.redirect_uri ?? ""}?code=…`}
                      spellCheck={false}
                    />
                    <div className="local-actions">
                      <button type="submit" disabled={!pasted.trim()}>
                        finish sign in
                      </button>
                      <button type="button" onClick={() => void check_signed(s.name)}>
                        it said "Signed in"
                      </button>
                      <button type="button" onClick={() => setSigning("")}>
                        cancel
                      </button>
                    </div>
                  </form>
                )}
                {s.tools.length > 0 && (
                  <ul className="mcp-tools" aria-label={`${s.name} tools`}>
                    {s.tools.map((t) => (
                      <li key={t.name} title={t.description || ""}>
                        <code>{t.name}</code>
                      </li>
                    ))}
                  </ul>
                )}
              </article>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

function OAuthFields({ oauth, onChange }: { oauth: OAuthDraft; onChange: (o: OAuthDraft) => void }) {
  const set = (patch: Partial<OAuthDraft>) => onChange({ ...oauth, ...patch });
  return (
    <fieldset className="mcp-oauth">
      <legend>OAuth client</legend>
      <div className="local-presets" role="group" aria-label="oauth provider presets">
        <button
          type="button"
          title="Google endpoints with the Gmail read-only scope"
          onClick={() => set({ auth_url: GOOGLE_AUTH_URL, token_url: GOOGLE_TOKEN_URL, scopes: oauth.scopes.trim() || GMAIL_READONLY_SCOPE })}
        >
          Google
        </button>
      </div>
      <label htmlFor="mcp-oauth-client-id">client id</label>
      <input id="mcp-oauth-client-id" value={oauth.client_id} onChange={(e) => set({ client_id: e.target.value })} spellCheck={false} />
      <label htmlFor="mcp-oauth-client-secret">client secret — a stored one shows as {MCP_SECRET_MASK}; leave it to keep</label>
      <input
        id="mcp-oauth-client-secret"
        type="password"
        autoComplete="off"
        value={oauth.client_secret}
        onChange={(e) => set({ client_secret: e.target.value })}
      />
      <label htmlFor="mcp-oauth-auth-url">authorization URL</label>
      <input id="mcp-oauth-auth-url" value={oauth.auth_url} onChange={(e) => set({ auth_url: e.target.value })} spellCheck={false} />
      <label htmlFor="mcp-oauth-token-url">token URL</label>
      <input id="mcp-oauth-token-url" value={oauth.token_url} onChange={(e) => set({ token_url: e.target.value })} spellCheck={false} />
      <label htmlFor="mcp-oauth-scopes">scopes (one per line)</label>
      <textarea id="mcp-oauth-scopes" rows={2} value={oauth.scopes} onChange={(e) => set({ scopes: e.target.value })} spellCheck={false} />
      <label htmlFor="mcp-oauth-redirect">redirect URI — register exactly this on the OAuth client</label>
      <input id="mcp-oauth-redirect" value={oauth.redirect_uri} onChange={(e) => set({ redirect_uri: e.target.value })} spellCheck={false} />
    </fieldset>
  );
}
