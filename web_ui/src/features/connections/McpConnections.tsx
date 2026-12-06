import { useEffect, useState } from "react";
import { Plug, Plus, RefreshCw, Pencil, Trash2, Power } from "lucide-react";
import { toast } from "../../ui/Toast.jsx";
import {
  fetch_mcp_servers,
  save_mcp_server,
  remove_mcp_server,
  test_mcp_server,
  MCP_SECRET_MASK,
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
}

const EMPTY: Draft = { name: "", kind: "stdio", enabled: true, command: "", args: "", secrets: "", url: "" };

/// Starting points; Gmail / Blender are just ordinary servers.
const PRESETS: { label: string; hint: string; draft: Draft }[] = [
  {
    label: "Blender",
    hint: "blender-mcp via uvx — needs the Blender add-on running",
    draft: { ...EMPTY, name: "blender", command: "uvx", args: "blender-mcp" },
  },
  {
    label: "Gmail",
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
    : { ...base, transport: "http", url: d.url.trim(), headers: parse_pairs(d.secrets, HEADER_SEP) };
}

function to_draft(s: McpServerView): Draft {
  return s.transport === "stdio"
    ? { ...EMPTY, name: s.name, enabled: s.enabled, command: s.command, args: s.args.join(" "), secrets: pairs_text(s.env, ENV_SEP) }
    : { ...EMPTY, name: s.name, enabled: s.enabled, kind: "http", url: s.url, secrets: pairs_text(s.headers, HEADER_SEP) };
}

function summary(s: McpServerView): string {
  return s.transport === "stdio" ? [s.command, ...s.args].join(" ") : s.url;
}

function light(s: McpServerView): { cls: string; text: string } {
  if (!s.enabled) return { cls: "off", text: "disabled" };
  if (s.connected) return { cls: "ok", text: `connected · ${s.tools.length} tool${s.tools.length === 1 ? "" : "s"}` };
  return { cls: "fail", text: s.error ? `error: ${s.error}` : "not connected yet" };
}

export default function McpConnections() {
  const [servers, setServers] = useState<McpServerView[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [busy, setBusy] = useState("");
  const [denied, setDenied] = useState("");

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

  async function remove(name: string) {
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
