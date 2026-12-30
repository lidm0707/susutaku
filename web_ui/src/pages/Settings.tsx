import { useEffect, useRef, useState } from "react";
import {
  KeyRound,
  Monitor,
  Cpu,
  Server,
  Globe,
  User,
  Zap,
  Code2,
  HardDrive,
  Pencil,
  Plus,
  Trash2,
  RefreshCw,
  Hand,
  Clock,
  Bell,
  HelpCircle,
  Variable,
} from "lucide-react";
import { Modal } from "../ui/Overlay.jsx";
import { toast } from "../ui/Toast.jsx";
import { SplitLayout, type SideItem } from "../ui/SplitLayout.jsx";
import CodexLogin from "../components/CodexLogin.tsx";
import ClaudeLogin from "../components/ClaudeLogin.tsx";
import McpConnections from "../features/connections/McpConnections.tsx";
import SearchEngineSettings from "../features/search/SearchEngineSettings.tsx";
import SandboxLimitsSettings from "../features/sandbox/SandboxLimitsSettings.tsx";
import VoiceSettings from "../features/voice/VoiceSettings.tsx";
import DotSettings from "../features/dot/DotSettings.tsx";
import DefaultAgentSettings from "../features/agents/DefaultAgentSettings.tsx";
import {
  fetch_users,
  register_user,
  type UserInfo,
  fetch_zai_settings,
  zai_model_action,
  fetch_client_env,
  save_client_env,
  fetch_models,
  select_model,
  pretty_name,
  type ZaiSettings,
  type ZaiModel,
  type ZaiModelAction,
  type ClientEnv,
  type ModelInfo,
  set_query_param,
  fetch_local_settings,
  fetch_providers,
  type ProviderInfo,
  save_local_settings,
  fetch_zai_quota,
  zai_say_hi,
  save_zai_schedule,
  type ZaiQuota,
  fetch_alert_settings,
  save_alert_settings,
  fetch_env_vars,
  set_env_var,
  remove_env_var,
  type EnvVar,
} from "../lib.js";

type Tab =
  | "client"
  | "agent"
  | "dot"
  | "providers"
  | "alerts"
  | "timezone"
  | "users"
  | "envvars"
  | "connections"
  | "search"
  | "sandbox"
  | "voice";

const ZAI_MODELS = ["glm-4.6", "glm-4.6v", "glm-4.5", "glm-4.5-air", "glm-4.5-flash", "glm-4.5v"] as const;

const TABS: { id: Tab; label: string }[] = [
  { id: "client", label: "client env" },
  { id: "agent", label: "default agent" },
  { id: "dot", label: "dot" },
  { id: "providers", label: "ai providers" },
  { id: "connections", label: "MCP" },
  { id: "search", label: "web search" },
  { id: "sandbox", label: "sandbox" },
  { id: "alerts", label: "alerts" },
  { id: "voice", label: "voice" },
  { id: "timezone", label: "timezone" },
  { id: "users", label: "users" },
  { id: "envvars", label: "env vars" },
];

/// `?tab=<id>` opens a tab directly (e.g. routines → alerts).
export const SETTINGS_TAB_PARAM = "tab";

function initial_tab(): Tab {
  const want = new URLSearchParams(window.location.search).get(SETTINGS_TAB_PARAM);
  return TABS.find((t) => t.id === want)?.id ?? "client";
}

export default function Settings() {
  const [tab, setTab] = useState<Tab>(initial_tab);
  const tabs = useRef<HTMLDivElement>(null);

  // a reload or a shared link comes back to the same tab
  function pick(next: Tab) {
    setTab(next);
    set_query_param(SETTINGS_TAB_PARAM, next);
  }

  // on a phone the tabs are one scrolling line: keep the open one in view
  useEffect(() => {
    tabs.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest", inline: "center" });
  }, [tab]);

  return (
    <main className="chat settings-page">
      <header>
        <h1>settings</h1>
      </header>
      <section className="log">
        <div className="settings-tabs" role="tablist" aria-label="settings" ref={tabs}>
          {TABS.map((t) => (
            <button
              key={t.id}
              role="tab"
              aria-selected={tab === t.id}
              onClick={() => pick(t.id)}
            >
              {t.label}
            </button>
          ))}
        </div>
        {tab === "client" && <ClientEnvTab />}
        {tab === "agent" && <DefaultAgentSettings />}
        {tab === "dot" && <DotSettings />}
        {tab === "providers" && <ProvidersTab />}
        {tab === "alerts" && <AlertsTab />}
        {tab === "voice" && <VoiceSettings />}
        {tab === "timezone" && <TimezoneTab />}
        {tab === "users" && <UsersTab />}
        {tab === "envvars" && <EnvVarsTab />}
        {tab === "connections" && <McpConnections />}
        {tab === "search" && <SearchEngineSettings />}
        {tab === "sandbox" && <SandboxLimitsSettings />}
      </section>
    </main>
  );
}

/* --- client env --- */

function ClientEnvTab() {
  const [env, setEnv] = useState<ClientEnv | null>(null);
  const [workspacePath, setWorkspacePath] = useState("");
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [pane, setPane] = useState("host");

  useEffect(() => {
    fetch_client_env()
      .then((e: ClientEnv) => {
        setEnv(e);
        setWorkspacePath(e.workspace_path || "");
      })
      .catch((err: unknown) => setError(err instanceof Error ? err.message : String(err)));
  }, []);

  async function share(e: React.FormEvent) {
    e.preventDefault();
    setStatus("");
    setError("");
    try {
      const saved: ClientEnv = await save_client_env({
        user_agent: navigator.userAgent,
        platform: navigator.platform || "",
        language: navigator.language || "",
        timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || "",
        screen: `${window.screen.width}x${window.screen.height}`,
        workspace_path: workspacePath,
      });
      setEnv(saved);
      setStatus("shared with backend");
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  const items: SideItem[] = [
    { id: "host", name: "host machine", desc: env?.hostname || "server", icon: <Server size={16} /> },
    ...(env?.reported
      ? [{ id: "browser", name: "browser client", desc: env.platform || "web", icon: <Globe size={16} /> }]
      : []),
  ];

  return (
    <SplitLayout items={items} active={pane} on_pick={setPane} label="client environment">
      {pane === "host" && (
        <div className="env-share-pane">
          <section className="env-card env-card-wide" aria-label="host machine">
            <h3>
              <Server size={14} /> host machine
            </h3>
            <dl>
              <dt>hostname</dt>
              <dd>{env?.hostname || "—"}</dd>
              <dt>os</dt>
              <dd>{env?.os || "—"}</dd>
              <dt>arch</dt>
              <dd>{env?.arch || "—"}</dd>
              <dt>workspace path</dt>
              <dd>{env?.reported && env.workspace_path ? env.workspace_path : "—"}</dd>
            </dl>
          </section>
          <form className="settings-form env-share-form" onSubmit={share}>
            <label htmlFor="workspace-path">
              <Monitor size={14} /> workspace path on this computer
            </label>
            <div className="form-row">
              <input
                id="workspace-path"
                name="workspace_path"
                value={workspacePath}
                onChange={(e: React.ChangeEvent<HTMLInputElement>) => setWorkspacePath(e.target.value)}
                placeholder="e.g. /Users/you/dev/workspace"
                autoComplete="off"
              />
              <button type="submit" disabled={!workspacePath.trim()} title="browsers can't detect local paths — type the folder you want to share">
                share env with backend
              </button>
            </div>
            {status && <span className="saved-mark">{status}</span>}
          </form>
          {error && <p className="error">{error}</p>}
        </div>
      )}
      {pane === "browser" && env?.reported && (
        <section className="env-card env-card-wide" aria-label="browser client">
          <h3>
            <Globe size={14} /> browser client
          </h3>
          <dl>
            <dt>platform</dt>
            <dd>{env.platform || "—"}</dd>
            <dt>language</dt>
            <dd>{env.language || "—"}</dd>
            <dt>timezone</dt>
            <dd>{env.timezone || "—"}</dd>
            <dt>screen</dt>
            <dd>{env.screen || "—"}</dd>
          </dl>
        </section>
      )}
    </SplitLayout>
  );
}

/* --- ai providers --- */

type ProviderTab = "zai" | "codex" | "claude" | "local";

const PROVIDER_ITEMS: (SideItem & { id: ProviderTab })[] = [
  { id: "local", name: "local", desc: "llama.cpp · LM Studio", icon: <HardDrive size={16} /> },
  { id: "zai", name: "z.ai", desc: "cloud api key", icon: <Zap size={16} /> },
  { id: "claude", name: "claude", desc: "claude.ai oauth", icon: <Code2 size={16} /> },
  { id: "codex", name: "codex", desc: "chatgpt oauth", icon: <Code2 size={16} /> },
];

function ProvidersTab() {
  const [provider, setProvider] = useState<ProviderTab>("local");
  const [status, setStatus] = useState<ProviderInfo[]>([]);
  const [tz, set_tz] = useState<string>(localStorage.getItem(TZ_KEY) || TZ_LOCAL);

  useEffect(() => {
    fetch_zai_settings()
      .then((s: ZaiSettings) => {
        if (s.timezone) {
          set_tz(s.timezone);
          localStorage.setItem(TZ_KEY, s.timezone);
        }
      })
      .catch(() => {});
    fetch_providers()
      .then(setStatus)
      .catch(() => setStatus([]));
  }, [provider]);

  // live status under each provider: ready / logged in / unreachable
  const items = PROVIDER_ITEMS.map((it) => {
    const s = status.find((p) => p.id === it.id);
    return s ? { ...it, desc: `${s.ready ? "● " : "○ "}${s.status}` } : it;
  });

  return (
    <SplitLayout items={items} active={provider} on_pick={(id) => setProvider(id as ProviderTab)} label="ai providers">
      {provider === "zai" && <ZaiProvider tz={tz} />}
      {provider === "codex" && <CodexProvider />}
      {provider === "claude" && <ClaudeProvider />}
      {provider === "local" && <LocalProvider />}
    </SplitLayout>
  );
}

type ZaiModal = { mode: "create" } | { mode: "key"; model: string } | null;

const ALERT_ITEMS: (SideItem & { id: "discord" })[] = [
  { id: "discord", name: "discord", desc: "webhook alerts", icon: <Bell size={16} /> },
];

function AlertsTab() {
  const [channel, setChannel] = useState<string>("discord");

  return (
    <SplitLayout items={ALERT_ITEMS} active={channel} on_pick={(id) => setChannel(id)} label="alerts">
      {channel === "discord" && <AlertsProvider />}
    </SplitLayout>
  );
}

/// Own tab: timezone dropdown plus a comparison of what the frontend
/// detects vs what the backend has stored (null = backend uses its own
/// server-local time for the schedule).
function TimezoneTab() {
  const [tz, setTz] = useState<string>(localStorage.getItem(TZ_KEY) || TZ_LOCAL);
  const [backendTz, setBackendTz] = useState<string | null>(null);
  const [hiTime, setHiTime] = useState("");
  const [hiInterval, setHiInterval] = useState<number | null>(null);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const browserTz = Intl.DateTimeFormat().resolvedOptions().timeZone || "unknown";

  useEffect(() => {
    fetch_zai_settings()
      .then((s: ZaiSettings) => {
        setBackendTz(s.timezone);
        setHiTime(s.say_hi_time || "");
        setHiInterval(s.say_hi_interval_mins);
        if (s.timezone) {
          setTz(s.timezone);
          localStorage.setItem(TZ_KEY, s.timezone);
        }
      })
      .catch(() => {});
  }, []);

  async function saveSchedule(nextTz: string) {
    setStatus("");
    setError("");
    try {
      // echo the stored say-hi time back — the backend clears the schedule
      // when say_hi_time arrives as null.
      const s = await save_zai_schedule(hiTime || null, hiInterval, nextTz === TZ_LOCAL ? null : nextTz);
      setBackendTz(s.timezone);
      setTz(s.timezone || TZ_LOCAL);
      localStorage.setItem(TZ_KEY, s.timezone || TZ_LOCAL);
      setStatus("saved");
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <div className="timezone-layout">
      <section className="provider-section" aria-label="timezone">
        <h3>
          <Globe size={14} /> timezone
        </h3>
        <div className="form-row tz-field" title="what is timezone? — the IANA zone used to fire the daily say hi and to show quota reset times">
          <select
            aria-label="timezone"
            value={tz}
            onChange={(e: React.ChangeEvent<HTMLSelectElement>) => {
              setTz(e.target.value);
              void saveSchedule(e.target.value);
            }}
          >
            <option value={TZ_LOCAL}>local time</option>
            {timezone_options().map((z) => (
              <option key={z} value={z}>{z}</option>
            ))}
          </select>
          <HelpCircle size={13} />
        </div>
        {status && <span className="saved-mark">{status}</span>}
        {error && <span className="error">{error}</span>}
      </section>
      <section className="provider-section" aria-label="timezone sources">
        <h3>detected vs stored</h3>
        <dl className="tz-source-list">
          <div>
            <dt>frontend detects</dt>
            <dd>{browserTz}</dd>
          </div>
          <div>
            <dt>backend receives</dt>
            <dd>{backendTz ?? "not set — backend uses server-local time"}</dd>
          </div>
        </dl>
      </section>
    </div>
  );
}

function AlertsProvider() {
  const [url, setUrl] = useState("");
  const [webhookSet, setWebhookSet] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    fetch_alert_settings()
      .then((s) => setWebhookSet(s.webhook_set))
      .catch(() => setWebhookSet(false));
  }, []);

  async function save(webhook_url: string | null) {
    setStatus("");
    setError("");
    try {
      const res = await save_alert_settings(webhook_url);
      setWebhookSet(res.webhook_set);
      setUrl("");
      setStatus(webhook_url ? "saved" : "cleared");
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  function submit(e: React.FormEvent) {
    e.preventDefault();
    void save(url.trim() ? url.trim() : null);
  }

  return (
    <section className="provider-section" aria-label="alerts">
      <h3>discord webhook alerts</h3>
      <p className="sub">
        {webhookSet
          ? "webhook set — agent finishes and routine finishes post here (each routine sets its own mention on the routines page)"
          : "no webhook — agent and routine finish events stay in-app"}
      </p>
      <form onSubmit={submit}>
        <div className="form-row">
          <input
            type="password"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder={webhookSet ? "replace webhook url…" : "discord webhook url…"}
            autoComplete="off"
          />
        </div>
        <div className="form-row">
          <button type="submit">{webhookSet ? "update" : "save"}</button>
          {webhookSet && (
            <button type="button" onClick={() => void save(null)}>
              clear
            </button>
          )}
          {status && <span className="saved-mark">{status}</span>}
          {error && <span className="error">{error}</span>}
        </div>
      </form>
    </section>
  );
}

function ZaiProvider({ tz }: { tz: string }) {
  const [entries, setEntries] = useState<ZaiModel[]>([]);
  const [active, setActive] = useState("");
  const [keySet, setKeySet] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [modal, setModal] = useState<ZaiModal>(null);
  const [draftModel, setDraftModel] = useState("");
  const [draftKey, setDraftKey] = useState("");
  const [hiTime, setHiTime] = useState("");
  const [hiInterval, setHiInterval] = useState("");
  const [schedStatus, setSchedStatus] = useState("");
  const [schedError, setSchedError] = useState("");

  const suggestions: string[] = [...new Set([...ZAI_MODELS, ...entries.map((m) => m.model)])];

  useEffect(() => {
    fetch_zai_settings()
      .then((s: ZaiSettings) => {
        setKeySet(s.api_key_set);
        setEntries(s.models);
        setActive(s.model);
        setHiTime(s.say_hi_time || "");
        setHiInterval(s.say_hi_interval_mins != null ? String(s.say_hi_interval_mins) : "");
      })
      .catch((err: unknown) => setError(err instanceof Error ? err.message : String(err)));
  }, []);

  function apply(s: ZaiSettings) {
    setKeySet(s.api_key_set);
    setEntries(s.models);
    setActive(s.model);
  }

  async function run(req: ZaiModelAction, done: () => void) {
    setStatus("");
    setError("");
    try {
      apply(await zai_model_action(req));
      setStatus("saved");
      done();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  function close() {
    setModal(null);
    setDraftModel("");
    setDraftKey("");
  }

  function createEntry(e: React.FormEvent) {
    e.preventDefault();
    run({ action: "add", model: draftModel.trim(), api_key: draftKey.trim() }, close);
  }

  function saveKey(e: React.FormEvent) {
    e.preventDefault();
    if (modal?.mode !== "key") return;
    run({ action: "set_key", model: modal.model, api_key: draftKey.trim() }, close);
  }

  async function saveSchedule(nextHiTime: string, nextInterval: string = hiInterval) {
    setSchedStatus("");
    setSchedError("");
    const mins = Number(nextInterval);
    const interval = Number.isFinite(mins) && mins >= 1 ? Math.floor(mins) : null;
    try {
      const s = await save_zai_schedule(nextHiTime || null, interval, tz === TZ_LOCAL ? null : tz);
      setHiTime(s.say_hi_time || "");
      setHiInterval(s.say_hi_interval_mins != null ? String(s.say_hi_interval_mins) : "");
      setSchedStatus("saved");
    } catch (err: unknown) {
      setSchedError(err instanceof Error ? err.message : String(err));
    }
  }

  const creating = modal?.mode === "create";

  return (
    <div className="settings-form">
      <h2 className="sub">
        <KeyRound size={14} /> z.ai · {keySet ? "key saved" : "no key"}
      </h2>
      {entries.length === 0 && <p className="model-empty">no models — create one to use z.ai</p>}
      <ul className="model-list">
        {entries.map((m) => (
          <li key={m.model} className={m.model === active ? "active" : ""}>
            <button
              type="button"
              className="model-pick"
              title="set active"
              onClick={() =>
                m.model !== active && run({ action: "set_active", model: m.model }, () => {})
              }
            >
              <span className="model-name">{m.model}</span>
              <em className={m.api_key_set ? "saved-mark" : "model-empty"}>
                {m.api_key_set ? "token set" : "no token"}
              </em>
            </button>
            <span className="model-actions">
              {m.model === active && <em className="saved-mark">active</em>}
              <button
                type="button"
                className="icon-btn"
                title={`edit token for ${m.model}`}
                onClick={() => {
                  setDraftModel(m.model);
                  setModal({ mode: "key", model: m.model });
                }}
              >
                <Pencil size={14} />
              </button>
              <button
                type="button"
                className="icon-btn"
                title={`remove ${m.model}`}
                onClick={() => run({ action: "remove", model: m.model }, () => {})}
              >
                <Trash2 size={14} />
              </button>
            </span>
          </li>
        ))}
      </ul>
      <div className="form-row">
        <button
          type="button"
          onClick={() => {
            setDraftModel("");
            setModal({ mode: "create" });
          }}
        >
          <Plus size={14} /> create
        </button>
      </div>
      {status && <span className="saved-mark">{status}</span>}
      {error && <p className="error">{error}</p>}
      <ZaiQuotaBlock tz={tz} />
      <section className="provider-section" aria-label="zai schedule">
        <h3>daily say hi</h3>
        <p className="sub">
          {hiTime
            ? `z.ai say hi at ${hiTime}${tz === TZ_LOCAL ? " (local time)" : ` (${tz})`}${hiInterval ? `, every ${hiInterval} min` : ""}`
            : "no daily say hi scheduled"}
        </p>
        <form
          onSubmit={(e: React.FormEvent) => {
            e.preventDefault();
            void saveSchedule(hiTime);
          }}
        >
          <div className="form-row">
            <input
              type="time"
              aria-label="say hi start time"
              value={hiTime}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setHiTime(e.target.value)}
            />
            <input
              type="number"
              aria-label="say hi repeat every (minutes)"
              min={1}
              step={1}
              className="say-hi-interval"
              title="repeat every N minutes after the start time (empty = once a day)"
              placeholder="every …"
              value={hiInterval}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setHiInterval(e.target.value)}
            />
            <button type="submit" disabled={!hiTime}>save</button>
            {hiTime && (
              <button
                type="button"
                onClick={() => {
                  setHiTime("");
                  setHiInterval("");
                  void saveSchedule("", "");
                }}
              >
                clear
              </button>
            )}
          </div>
          {schedStatus && <span className="saved-mark">{schedStatus}</span>}
          {schedError && <span className="error">{schedError}</span>}
        </form>
      </section>
      <Modal
        open={modal !== null}
        title={creating ? "create z.ai model" : "edit token"}
        on_close={close}
      >
        <form className="settings-form" onSubmit={creating ? createEntry : saveKey}>
          <label htmlFor="zai-model-name">model</label>
          <input
            id="zai-model-name"
            value={draftModel}
            onChange={(e: React.ChangeEvent<HTMLInputElement>) => setDraftModel(e.target.value)}
            placeholder="glm-4.6"
            list="zai-model-list"
            disabled={!creating}
          />
          <datalist id="zai-model-list">
            {suggestions.map((m) => (
              <option key={m} value={m} />
            ))}
          </datalist>
          <label htmlFor="zai-model-key">api key</label>
          <input
            id="zai-model-key"
            type="password"
            value={draftKey}
            onChange={(e: React.ChangeEvent<HTMLInputElement>) => setDraftKey(e.target.value)}
            placeholder={creating ? "paste api key for this model" : "•••••••• (type to replace)"}
            autoComplete="off"
          />
          <div className="form-row">
            <button type="submit" disabled={!draftModel.trim() || !draftKey.trim()}>
              {creating ? "create" : "save"}
            </button>
          </div>
          {error && <p className="error">{error}</p>}
        </form>
      </Modal>
    </div>
  );
}

type QuotaState = { quota: ZaiQuota } | { error: true } | null;

const QUOTA_MINT_MAX = 50;
const QUOTA_LEMON_MAX = 80;
const REPLY_PREVIEW_LEN = 120;
const TZ_LOCAL = "local";
const TZ_KEY = "susutaku:tz";

function timezone_options(): string[] {
  const supported = (Intl as unknown as { supportedValuesOf?: (k: string) => string[] })
    .supportedValuesOf?.("timeZone");
  return supported ? supported.filter((z) => z.includes("/")) : [TZ_LOCAL];
}

function quota_mood(pct: number): string {
  if (pct < QUOTA_MINT_MAX) return "genki";
  if (pct < QUOTA_LEMON_MAX) return "mma...";
  return "abunai!";
}

function reset_time(ms: number, tz: string): string {
  const fmt = new Intl.DateTimeFormat("en-GB", {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
    ...(tz !== TZ_LOCAL ? { timeZone: tz } : {}),
  });
  return fmt.format(new Date(ms));
}

/// Short UTC offset of the display timezone, e.g. "UTC+7".
function tz_label(tz: string): string {
  const zone = tz === TZ_LOCAL ? Intl.DateTimeFormat().resolvedOptions().timeZone : tz;
  try {
    const parts = new Intl.DateTimeFormat("en-GB", { timeZone: zone, timeZoneName: "shortOffset" }).formatToParts();
    return parts.find((p) => p.type === "timeZoneName")?.value || "";
  } catch {
    return "";
  }
}

function ZaiQuotaBlock({ tz }: { tz: string }) {
  const [state, setState] = useState<QuotaState>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    fetch_zai_quota()
      .then((quota) => setState({ quota }))
      .catch(() => setState({ error: true }));
  }, []);

  async function refresh() {
    setBusy(true);
    try {
      setState({ quota: await fetch_zai_quota() });
    } catch (err: unknown) {
      toast(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setBusy(false);
    }
  }

  async function say_hi() {
    setBusy(true);
    try {
      const res = await zai_say_hi();
      toast(res.reply.slice(0, REPLY_PREVIEW_LEN), "success");
      setState({ quota: await fetch_zai_quota() });
    } catch (err: unknown) {
      toast(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setBusy(false);
    }
  }

  if (state === null) return null;
  if ("error" in state) return <p className="model-empty zai-quota-note">quota unavailable</p>;

  const { tokens_used_pct, time_limit_reset_ms } = state.quota;
  const mood = quota_bar_class(tokens_used_pct);

  return (
    <section className="zai-quota" aria-label="z.ai quota">
      <div className="zai-quota-bar" role="progressbar" aria-valuenow={tokens_used_pct} aria-valuemin={0} aria-valuemax={100}>
        <span className={`zai-quota-fill ${mood}`} style={{ width: `${Math.min(100, Math.max(0, tokens_used_pct))}%` }} />
      </div>
      <p className="zai-quota-label">
        <span>{tokens_used_pct}% used · {quota_mood(tokens_used_pct)}</span>
        {time_limit_reset_ms !== null && (
          <span>
            <Clock size={12} /> window resets {reset_time(time_limit_reset_ms, tz)} ({tz_label(tz)})
          </span>
        )}
        <span className="zai-quota-actions">
          <button type="button" className="icon-btn" title="refresh quota" disabled={busy} onClick={refresh}>
            <RefreshCw size={14} />
          </button>
          <button type="button" className="icon-btn" title="say hi" disabled={busy} onClick={say_hi}>
            <Hand size={14} /> say hi
          </button>
        </span>
      </p>
    </section>
  );
}

function quota_bar_class(pct: number): string {
  return pct < QUOTA_MINT_MAX ? "mint" : pct < QUOTA_LEMON_MAX ? "lemon" : "pink";
}


function CodexProvider() {
  return (
    <form className="settings-form">
      <h2 className="sub">codex cli</h2>
      <CodexLogin />
    </form>
  );
}

function ClaudeProvider() {
  return (
    <form className="settings-form">
      <h2 className="sub">claude</h2>
      <ClaudeLogin />
    </form>
  );
}

/// Where common local servers listen. Base URL only — the client adds
/// `/v1/models` and `/v1/chat/completions`.
const LOCAL_PRESETS = [
  { name: "llama.cpp", url: "http://127.0.0.1:8080", hint: "llama-server -m model.gguf --port 8080" },
  { name: "LM Studio", url: "http://127.0.0.1:1234", hint: "Developer → Start server (port 1234)" },
  { name: "Ollama", url: "http://127.0.0.1:11434", hint: "ollama serve (OpenAI API at /v1)" },
] as const;

/// Local provider: point the harness at any OpenAI-compatible server —
/// no model runs inside susutaku itself.
function LocalProvider() {
  const [endpoint, setEndpoint] = useState("");
  const [keySet, setKeySet] = useState(false);
  const [apiKey, setApiKey] = useState("");
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [selected, setSelected] = useState("");
  const [probe, setProbe] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  async function load_models(): Promise<boolean> {
    try {
      const list = await fetch_models();
      setModels(list);
      setSelected(list.find((m) => m.selected)?.name || "");
      setProbe({ ok: true, text: `connected — ${list.length} model${list.length === 1 ? "" : "s"}` });
      return true;
    } catch (err: unknown) {
      setModels([]);
      setProbe({ ok: false, text: `can't reach the server: ${err instanceof Error ? err.message : String(err)}` });
      return false;
    }
  }

  useEffect(() => {
    fetch_local_settings()
      .then((s) => {
        setEndpoint(s.endpoint);
        setKeySet(s.api_key_set);
      })
      .catch(() => {});
    void load_models();
  }, []);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      const s = await save_local_settings(endpoint.trim(), apiKey ? apiKey : undefined);
      setKeySet(s.api_key_set);
      setApiKey("");
      if (await load_models()) toast("local provider saved", "success");
    } catch (err: unknown) {
      toast(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setBusy(false);
    }
  }

  async function clear_key() {
    const s = await save_local_settings(endpoint.trim(), "");
    setKeySet(s.api_key_set);
    toast("api key cleared", "success");
  }

  async function pick(e: React.ChangeEvent<HTMLSelectElement>) {
    const name = e.target.value;
    await select_model(name);
    setSelected(name);
    toast(`default local model: ${name}`, "success");
  }

  return (
    <form className="settings-form" onSubmit={save} aria-label="local provider">
      <h2 className="sub">
        <Cpu size={14} /> local provider · {selected ? pretty_name(selected) : "no model selected"}
      </h2>
      <p className="hint">
        Run a model with llama.cpp, LM Studio or Ollama on this machine (or your network) and point the harness at it.
        Anything that speaks the OpenAI API works.
      </p>
      <div className="local-presets" role="group" aria-label="server presets">
        {LOCAL_PRESETS.map((p) => (
          <button key={p.name} type="button" title={p.hint} onClick={() => setEndpoint(p.url)}>
            {p.name}
          </button>
        ))}
      </div>
      <label htmlFor="local-endpoint">server URL</label>
      <input
        id="local-endpoint"
        value={endpoint}
        onChange={(e) => setEndpoint(e.target.value)}
        placeholder="http://127.0.0.1:8080"
        spellCheck={false}
      />
      <label htmlFor="local-api-key">API key {keySet ? "(stored)" : "(optional)"}</label>
      <input
        id="local-api-key"
        type="password"
        value={apiKey}
        onChange={(e) => setApiKey(e.target.value)}
        placeholder={keySet ? "•••••••• — leave blank to keep" : "only if the server was started with --api-key"}
        autoComplete="off"
      />
      <div className="local-actions">
        <button type="submit" disabled={busy || !endpoint.trim()}>
          save &amp; test connection
        </button>
        {keySet && (
          <button type="button" onClick={() => void clear_key()}>
            clear key
          </button>
        )}
      </div>
      {probe && (
        <p className={probe.ok ? "local-probe ok" : "local-probe fail"} role="status">
          {probe.text}
        </p>
      )}
      {models.length > 0 && (
        <>
          <label htmlFor="local-model">default model</label>
          <select id="local-model" value={selected} onChange={pick}>
            <option value="" disabled>
              select a model
            </option>
            {models.map((m) => (
              <option key={m.name} value={m.name}>
                {m.name}
              </option>
            ))}
          </select>
        </>
      )}
    </form>
  );
}

/* --- users --- */

const USER_ROLES = ["viewer", "editor", "admin", "super_admin", "owner"] as const;
const MIN_PASSWORD_LEN = 8;

function UsersTab() {
  const [users, set_users] = useState<UserInfo[]>([]);
  const [selected, set_selected] = useState<string | null>(null);
  const [creating, set_creating] = useState(false);
  const [error, set_error] = useState("");

  useEffect(() => {
    reload().catch((err: unknown) => set_error(err instanceof Error ? err.message : String(err)));
  }, []);

  async function reload(): Promise<void> {
    const list = await fetch_users();
    set_users(list);
    set_selected((cur) => (cur && list.some((u) => u.username === cur) ? cur : list[0]?.username ?? null));
  }

  const active = users.find((u) => u.username === selected) ?? null;

  const items: SideItem[] = users.map((u) => ({
    id: u.username,
    name: u.username,
    desc: u.role,
    icon: <User size={16} />,
  }));

  return (
    <>
      <SplitLayout
        items={items}
        active={selected ?? ""}
        on_pick={set_selected}
        label="users"
        footer={
          <button type="button" className="split-item split-new" onClick={() => set_creating(true)}>
            <span className="split-item-icon">
              <Plus size={16} />
            </span>
            <span className="split-item-text">
              <span className="split-item-name">create user</span>
            </span>
          </button>
        }
      >
        {active ? (
          <section className="env-card env-card-wide" aria-label="user detail">
            <h3>
              <User size={14} /> {active.username}
            </h3>
            <dl>
              <dt>username</dt>
              <dd>{active.username}</dd>
              <dt>role</dt>
              <dd>{active.role}</dd>
            </dl>
          </section>
        ) : (
          <p className="empty">no user selected — create one to get started</p>
        )}
        {error && <p className="error">{error}</p>}
      </SplitLayout>
      <CreateUserModal open={creating} on_close={() => set_creating(false)} on_done={reload} />
    </>
  );
}

function CreateUserModal({
  open,
  on_close,
  on_done,
}: {
  open: boolean;
  on_close: () => void;
  on_done: () => Promise<void>;
}) {
  const [username, set_username] = useState("");
  const [password, set_password] = useState("");
  const [role, set_role] = useState<string>("viewer");
  const [status, set_status] = useState("");
  const [error, set_error] = useState("");

  useEffect(() => {
    if (open) {
      set_username("");
      set_password("");
      set_role("viewer");
      set_status("");
      set_error("");
    }
  }, [open]);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    set_status("");
    set_error("");
    try {
      await register_user(username.trim(), password, role);
      set_status(`created ${username.trim()}`);
      await on_done();
      on_close();
    } catch (err: unknown) {
      set_error(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <Modal open={open} title="create user" on_close={on_close}>
      <form className="modal-form" onSubmit={submit}>
        <label htmlFor="new-user-name">username</label>
        <input
          id="new-user-name"
          value={username}
          onChange={(e: React.ChangeEvent<HTMLInputElement>) => set_username(e.target.value)}
          autoComplete="off"
        />
        <label htmlFor="new-user-password">password</label>
        <input
          id="new-user-password"
          type="password"
          value={password}
          onChange={(e: React.ChangeEvent<HTMLInputElement>) => set_password(e.target.value)}
          placeholder={`min ${MIN_PASSWORD_LEN} chars (user must change on first login)`}
          autoComplete="new-password"
        />
        <label htmlFor="new-user-role">role</label>
        <select
          id="new-user-role"
          value={role}
          onChange={(e: React.ChangeEvent<HTMLSelectElement>) => set_role(e.target.value)}
        >
          {USER_ROLES.map((r) => (
            <option key={r} value={r}>
              {r}
            </option>
          ))}
        </select>
        <button type="submit" disabled={!username.trim() || password.length < MIN_PASSWORD_LEN}>
          create user
        </button>
        {status && <span className="saved-mark">{status}</span>}
        {error && <p className="error">{error}</p>}
      </form>
    </Modal>
  );
}

/* --- env vars --- */

type EnvVarDraft = { name: string; value: string; secret: boolean };

const EMPTY_DRAFT: EnvVarDraft = { name: "", value: "", secret: false };

function EnvVarsTab() {
  const [vars, setVars] = useState<EnvVar[]>([]);
  const [draft, setDraft] = useState<EnvVarDraft>(EMPTY_DRAFT);
  const [editing, setEditing] = useState<string | null>(null);
  const [editValue, setEditValue] = useState("");
  const [loading, setLoading] = useState(true);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    fetch_env_vars()
      .then(setVars)
      .catch((err: unknown) => setError(err instanceof Error ? err.message : String(err)))
      .finally(() => setLoading(false));
  }, []);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setStatus("");
    setError("");
    try {
      const next = await set_env_var(draft.name.trim(), draft.value, draft.secret);
      setVars(next);
      setDraft(EMPTY_DRAFT);
      setStatus(`saved ${draft.name.trim()}`);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function saveEdit(v: EnvVar) {
    setStatus("");
    setError("");
    try {
      // empty field keeps the stored secret; empty non-secret clears it
      const next = await set_env_var(
        v.name,
        editValue || (v.secret_set ? undefined : ""),
        v.secret_set
      );
      setVars(next);
      setEditing(null);
      setEditValue("");
      setStatus(`saved ${v.name}`);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function remove(v: EnvVar) {
    if (!window.confirm(`remove ${v.name}? its value cannot be brought back`)) return;
    setStatus("");
    setError("");
    try {
      const next = await remove_env_var(v.name);
      setVars(next);
      setStatus(`removed ${v.name}`);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <section className="provider-section" aria-label="environment variables">
      <h3>
        <Variable size={14} /> environment variables
      </h3>
      <p className="sub">
        handed to agent sandbox runs — secret values are write-only, the API
        returns a mask
      </p>
      <form className="envvar-form" onSubmit={submit}>
        <div className="form-row">
          <input
            aria-label="variable name"
            value={draft.name}
            onChange={(e: React.ChangeEvent<HTMLInputElement>) =>
              setDraft({ ...draft, name: e.target.value })
            }
            placeholder="NAME"
            autoComplete="off"
            spellCheck={false}
          />
          <input
            aria-label="variable value"
            value={draft.value}
            onChange={(e: React.ChangeEvent<HTMLInputElement>) =>
              setDraft({ ...draft, value: e.target.value })
            }
            placeholder={draft.secret ? "secret value…" : "value…"}
            type={draft.secret ? "password" : "text"}
            autoComplete="off"
            spellCheck={false}
          />
          <label className="envvar-secret">
            <input
              type="checkbox"
              checked={draft.secret}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) =>
                setDraft({ ...draft, secret: e.target.checked })
              }
            />
            secret
          </label>
          <button type="submit" disabled={!draft.name.trim()}>
            <Plus size={14} /> add
          </button>
        </div>
      </form>
      {loading && <p className="sub">loading…</p>}
      {status && <span className="saved-mark">{status}</span>}
      {error && <span className="error">{error}</span>}
      <ul className="envvar-list">
        {vars.map((v) => (
          <li key={v.name} className="envvar-row">
            {editing === v.name ? (
              <form
                className="form-row"
                onSubmit={(e) => {
                  e.preventDefault();
                  void saveEdit(v);
                }}
              >
                <code className="envvar-name">{v.name}</code>
                <input
                  aria-label={`new value for ${v.name}`}
                  value={editValue}
                  onChange={(e: React.ChangeEvent<HTMLInputElement>) => setEditValue(e.target.value)}
                  placeholder={v.secret_set ? "leave empty to keep secret…" : "value…"}
                  type={v.secret_set ? "password" : "text"}
                  autoComplete="off"
                  autoFocus
                />
                <button type="submit">save</button>
                <button type="button" onClick={() => setEditing(null)}>
                  cancel
                </button>
              </form>
            ) : (
              <div className="form-row">
                <code className="envvar-name">{v.name}</code>
                <span className="envvar-value">
                  {v.secret_set && (
                    <span className="token-set-mark">
                      <KeyRound size={12} /> secret
                    </span>
                  )}
                  {v.value || <em className="sub">(empty)</em>}
                </span>
                <button
                  type="button"
                  aria-label={`edit ${v.name}`}
                  onClick={() => {
                    setEditing(v.name);
                    setEditValue(v.secret_set ? "" : v.value);
                  }}
                >
                  <Pencil size={14} />
                </button>
                <button
                  type="button"
                  aria-label={`remove ${v.name}`}
                  onClick={() => void remove(v)}
                >
                  <Trash2 size={14} />
                </button>
              </div>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}
