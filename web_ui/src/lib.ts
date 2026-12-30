import { toast } from "./ui/Toast.jsx";

export const API_BASE = import.meta.env.VITE_API_BASE || "";

export const PARAM_CARD = "card";
export const PARAM_PROJECT = "project";

export function set_query_param(key: string, value: string | null) {
  const url = new URL(window.location.href);
  if (value == null) url.searchParams.delete(key);
  else url.searchParams.set(key, value);
  window.history.replaceState(null, "", url);
}

export function query_param(key: string): string | null {
  return new URLSearchParams(window.location.search).get(key);
}

const TOKEN_KEY = "susutaku_token";

export class ApiError extends Error {
  status: number;
  constructor(status: number, body: string) {
    super(`${status} ${body}`);
    this.status = status;
  }
}

export interface ModelInfo {
  name: string;
  engine: string;
  bytes: number;
  loadable: boolean;
  selected: boolean;
}

export interface CodexModel {
  id: string;
  label: string;
}

export interface ChatReply {
  reply?: string;
  model?: string;
  prompt_tokens?: number;
  decode_tokens?: number;
  prompt_tps?: number;
  decode_tps?: number;
  searched?: boolean;
  tokenizer?: string;
  status?: string;
  tools?: ChatToolUse[];
  [key: string]: unknown;
}

export interface ChatToolUse {
  tool: string;
  input?: string;
  ok?: boolean;
  summary?: string;
  /// Files the call produced (also attached to the turn's target card).
  artifacts?: ChatArtifact[];
}

export interface ChatArtifact {
  /// "image" | "text" | "file"
  kind: string;
  /// Workspace-relative path.
  path: string;
  /// Stored artifact id (images and HTML pages) — show it with `ArtifactView`.
  id?: number | null;
}

export interface Agent {
  id: number | "new";
  name: string;
  model: string;
  persona: string;
  prompt: string;
  output: string;
  /// Tool allow-list (search|fetch|shell|board|coding|mcp); empty/omitted = all tools.
  allowed_tools?: string[];
  /// false = the agent must never receive images (screenshots).
  receive_images?: boolean;
  /// Reasoning depth: "off" (default) | "low" | "medium" | "high".
  thinking?: string;
  /// Context-window budget in tokens (default 128000).
  ctx_limit?: number;
  /// Full-context behaviour: "compact" (default, Zed-style) | "warn" | "new_thread" | "keep_going".
  ctx_policy?: string;
  /// Claude Code-style permission policy; omitted on update = keep stored.
  permissions?: AgentPermissions;
}

/// Agent tool permissions, Claude Code style: deny wins, then ask, then
/// allow; unmatched calls fall back to the mode. Rules look like
/// `Shell(cargo test*)`, `Fetch(domain:github.com)`, `Coding(src/**)`.
export interface AgentPermissions {
  mode: "default" | "acceptEdits" | "auto" | "autoSkip" | "plan" | "bypassPermissions";
  allow: string[];
  ask: string[];
  deny: string[];
}

export interface Workspace {
  id: number;
  name: string;
}

export interface Project {
  id: number;
  name: string;
  /// Bound git repository; card runs start with it cloned.
  repo_url?: string | null;
}

export interface Card {
  id: number;
  title: string;
  description: string;
  column_id: string;
  priority: string;
  project_id?: number | null;
  agent_name?: string;
  agent_state?: unknown;
  /** Last recorded run status; a record, not a preference. */
  run_status?: string;
  /** Agent that executed the most recent run. */
  last_agent?: string | null;
  assignee?: string | null;
  image?: string | null;
  cron?: string | null;
  deadline?: string | null;
  labels: string | null;
  checklist: string | null;
  estimate: number | null;
}

export interface ChecklistItem {
  text: string;
  done: boolean;
}

/// needs_approval: the run stopped on a tool call its policy asks about;
/// the card waits in review for the user's answer.
export type RunStatus = "ok" | "failed" | "needs_approval";

export interface CardRunStage {
  node: string;
  stage: string;
  status: RunStatus;
  note: string;
}

export interface CardRun {
  status: RunStatus;
  stages?: CardRunStage[];
  output?: string | null;
  finished_at: string;
  /// set when status is needs_approval
  pending_approval?: PendingCall | null;
}

export function run_of(card: Card): CardRun | null {
  if (!card.agent_state || typeof card.agent_state !== "object") return null;
  const run = (card.agent_state as Record<string, unknown>).run;
  return run && typeof run === "object" ? (run as CardRun) : null;
}

/// An answer was just given and the run that goes on with it has not started
/// yet: the parked run is gone from the card, `run_status` still says error.
export function is_resuming(card: Card): boolean {
  if (!card.agent_state || typeof card.agent_state !== "object" || run_of(card)) return false;
  const calls = (card.agent_state as Record<string, unknown>).approved_calls;
  return card.run_status !== "running" && Array.isArray(calls) && calls.length > 0;
}

export interface RunProgress {
  round: number;
  rounds: number;
  last_tool: string;
  last_output?: string;
  /** true while the run is waiting to retry inference */
  retry?: boolean;
  /** true while the run waits out a provider rate limit (no round/rounds; last_output says how long) */
  rate_limited?: boolean;
  updated_at: string;
}

export function progress_of(card: Card): RunProgress | null {
  if (!card.agent_state || typeof card.agent_state !== "object") return null;
  const p = (card.agent_state as Record<string, unknown>).progress;
  return p && typeof p === "object" ? (p as RunProgress) : null;
}

export interface CronJob {
  card_id: number;
  title: string;
  cron: string;
  next_run: number;
}

export interface Comment {
  id: number;
  card_id: number;
  author: string;
  body: string;
  created_at: string;
}

export interface SandboxDir {
  pid: number;
  path: string;
  alive: boolean;
}

export interface ZaiModel {
  model: string;
  api_key_set: boolean;
}

export interface ZaiSettings {
  api_key_set: boolean;
  model: string;
  models: ZaiModel[];
  say_hi_time: string | null;
  say_hi_interval_mins: number | null;
  timezone: string | null;
}

export type ZaiModelAction =
  | { action: "add"; model: string; api_key: string }
  | { action: "set_key"; model: string; api_key: string }
  | { action: "remove"; model: string }
  | { action: "set_active"; model: string };

export interface ClientEnv {
  reported: boolean;
  user_agent: string;
  platform: string;
  language: string;
  timezone: string;
  screen: string;
  workspace_path: string;
  hostname: string;
  os: string;
  arch: string;
}

export type ClientEnvInput = Pick<ClientEnv, "user_agent" | "platform" | "language" | "timezone" | "screen" | "workspace_path">;

export async function fetch_client_env(): Promise<ClientEnv> {
  const res = await authed_fetch(`${API_BASE}/api/settings/client-env`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function save_client_env(
  env: ClientEnvInput
): Promise<ClientEnv> {
  const res = await authed_fetch(`${API_BASE}/api/settings/client-env`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(env),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export interface EnvVar {
  name: string;
  value: string;
  secret_set: boolean;
}

export async function fetch_env_vars(): Promise<EnvVar[]> {
  const res = await authed_fetch(`${API_BASE}/api/settings/env-vars`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  const body = await res.json();
  return body.vars as EnvVar[];
}

export async function set_env_var(
  name: string,
  value?: string,
  secret = false
): Promise<EnvVar[]> {
  const res = await authed_fetch(`${API_BASE}/api/settings/env-vars`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, value, secret }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  const body = await res.json();
  return body.vars as EnvVar[];
}

export async function remove_env_var(name: string): Promise<EnvVar[]> {
  const res = await authed_fetch(
    `${API_BASE}/api/settings/env-vars/${encodeURIComponent(name)}`,
    { method: "DELETE" }
  );
  if (!res.ok) throw new ApiError(res.status, await res.text());
  const body = await res.json();
  return body.vars as EnvVar[];
}

export interface PromptSection {
  role: string;
  body: string;
}

export interface RenderedPrompt {
  rendered: string;
  chars: number;
  max_chars: number;
}

export interface UserInfo {
  username: string;
  role: string;
}

export function get_token(): string {
  return localStorage.getItem(TOKEN_KEY) || "";
}

export function save_token(token: string): void {
  localStorage.setItem(TOKEN_KEY, token);
}

export function clear_token(): void {
  localStorage.removeItem(TOKEN_KEY);
}

export interface BoardEvent {
  kind: "card" | "cron" | "attachment" | "notification" | "artifact" | "wallet" | "experience" | "dot";
}

const WS_RECONNECT_MS = 5000;

/// Subscribe to backend board events over websocket. Returns an unsubscribe
/// function; reconnects automatically until unsubscribed. `on_reconnect` runs
/// when a dropped connection is back: events in between were lost.
export function connect_events(
  on_event: (e: BoardEvent) => void,
  on_reconnect?: () => void,
): () => void {
  let ws: WebSocket | null = null;
  let dropped = false;
  let closed = false;
  let retry: number | null = null;
  const connect = () => {
    const ws_base = API_BASE
      ? API_BASE.replace(/^http/, "ws")
      : `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}`;
    const token = encodeURIComponent(get_token());
    ws = new WebSocket(`${ws_base}/api/events?token=${token}`);
    ws.onmessage = (m) => {
      try {
        on_event(JSON.parse(m.data));
      } catch {
        // ignore malformed frames
      }
    };
    ws.onopen = () => {
      if (dropped) on_reconnect?.();
      dropped = false;
    };
    ws.onclose = () => {
      dropped = true;
      if (!closed) retry = window.setTimeout(connect, WS_RECONNECT_MS);
    };
  };
  connect();
  return () => {
    closed = true;
    if (retry != null) window.clearTimeout(retry);
    ws?.close();
  };
}

/// `fetch` plus the login token: same Response, no throwing, no toast. Every
/// `/api` route needs a login, so raw calls (streams, status-specific handling)
/// go through this instead of bare `fetch`.
export function authed_fetch(url: string, init: RequestInit = {}): Promise<Response> {
  const headers = new Headers(init.headers);
  const token = get_token();
  if (token && !headers.has("Authorization")) headers.set("Authorization", `Bearer ${token}`);
  return fetch(url, { ...init, headers });
}

async function api(path: string, opts: RequestInit = {}, silent = false): Promise<Response> {
  const token = get_token();
  const headers: Record<string, string> = { ...(opts.headers as Record<string, string> | undefined) };
  if (token) headers.Authorization = `Bearer ${token}`;
  const res = await fetch(`${API_BASE}${path}`, { ...opts, headers });
  if (!res.ok) {
    // a late answer to a request from before the login says nothing about
    // the token in use now: it must not log the user out again
    if (res.status === 401 && get_token() === token) {
      clear_token();
      window.dispatchEvent(new Event("susutaku:unauthorized"));
    }
    const err = new ApiError(res.status, await res.text());
    if (err.status !== 401 && !silent) toast(err.message, "error");
    throw err;
  }
  return res;
}

export async function login(
  username: string,
  password: string
): Promise<{ token: string; username: string; role: string; must_change_password: boolean }> {
  const res = await api("/api/auth/login", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ username, password }),
  });
  const data = await res.json();
  save_token(data.token);
  return data;
}

export async function logout(): Promise<void> {
  try {
    await api("/api/auth/logout", { method: "POST" });
  } finally {
    clear_token();
  }
}

export async function fetch_bootstrap(): Promise<{ needs_setup: boolean }> {
  return (await api("/api/auth/bootstrap")).json();
}

export async function change_password(old_password: string, new_password: string): Promise<Response> {
  return api("/api/auth/change-password", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ old_password, new_password }),
  });
}

export async function register_user(
  username: string,
  password: string,
  role: string
): Promise<UserInfo> {
  const res = await api("/api/auth/users", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ username, password, role }),
  });
  return res.json();
}

/// Usernames for assignee pickers — open to every signed-in role (the full
/// user list with roles is admin-only).
export async function fetch_usernames(): Promise<string[]> {
  return (await api("/api/auth/usernames", {}, true)).json();
}

export async function fetch_users(): Promise<UserInfo[]> {
  return (await api("/api/auth/users")).json();
}

const GIB = 1024 ** 3;

export function pretty_name(name: string): string {
  const S = "\u0001";
  return name
    .replace(/Q\d_[KLS](?:_M)?/g, (q) => q.replace(/_/g, S))
    .replace(/[-_]/g, " ")
    .replace(/(\d)b\b/g, "$1B")
    .replace(/\ba4b\b/i, "A4B")
    .replace(/\bit\b/i, "instruct")
    .replace(/(^|\s)q(?=\d)/gi, "$1Q")
    .replace(/\bgemma\b/i, "Gemma")
    .trim()
    .replace(new RegExp(S, "g"), "_");
}

export function size_label(bytes: number): string {
  return `${(bytes / GIB).toFixed(1)} GB`;
}

export function gib_label(bytes: number): string {
  return `${(bytes / GIB).toFixed(1)} GiB`;
}

export async function fetch_host_spec(): Promise<HostSpec> {
  return (await api("/api/host")).json();
}

export async function fetch_models(): Promise<ModelInfo[]> {
  const res = await authed_fetch(`${API_BASE}/api/models`);
  if (!res.ok) throw new Error(`${res.status} fetching models`);
  return res.json();
}

export async function select_model(name: string): Promise<void> {
  const res = await authed_fetch(`${API_BASE}/api/models/select`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name }),
  });
  if (!res.ok) throw new Error(await res.text());
}

export async function codex_start(): Promise<{ authorize_url: string }> {
  const res = await authed_fetch(`${API_BASE}/api/auth/codex/start`, { method: "POST" });
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}

export interface CodexStatus {
  status: "logged_in" | "expired" | "missing" | "awaiting_login";
  cli_available?: boolean;
  error?: string;
}

export async function codex_status(): Promise<CodexStatus> {
  const res = await authed_fetch(`${API_BASE}/api/auth/codex/status`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function fetch_codex_models(): Promise<CodexModel[]> {
  const res = await authed_fetch(`${API_BASE}/api/auth/codex/models`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function chat_codex(
  message: string,
  model: string,
  thread_id?: number,
  card_id?: number
): Promise<ChatReply> {
  const res = await authed_fetch(`${API_BASE}/api/chat/codex`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ message, model, thread_id, card_id }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function claude_start(): Promise<{ authorize_url: string }> {
  const res = await authed_fetch(`${API_BASE}/api/auth/claude/start`, { method: "POST" });
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}

export async function claude_callback(code: string): Promise<void> {
  const res = await authed_fetch(`${API_BASE}/api/auth/claude/callback`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code }),
  });
  if (!res.ok) throw new Error(await res.text());
}

export async function claude_status(): Promise<CodexStatus> {
  const res = await authed_fetch(`${API_BASE}/api/auth/claude/status`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function chat_claude(message: string): Promise<ChatReply> {
  const res = await authed_fetch(`${API_BASE}/api/chat/claude`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ message }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export interface AlertSettings {
  webhook_set: boolean;
}

export async function fetch_alert_settings(): Promise<AlertSettings> {
  const res = await authed_fetch(`${API_BASE}/api/settings/alerts`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function save_alert_settings(webhook_url: string | null): Promise<AlertSettings> {
  const res = await authed_fetch(`${API_BASE}/api/settings/alerts`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ webhook_url }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function fetch_zai_settings(): Promise<ZaiSettings> {
  const res = await authed_fetch(`${API_BASE}/api/settings/zai`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function save_zai_schedule(
  say_hi_time: string | null,
  say_hi_interval_mins: number | null,
  timezone: string | null
): Promise<ZaiSettings> {
  const res = await authed_fetch(`${API_BASE}/api/settings/zai`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ say_hi_time, say_hi_interval_mins, timezone }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function save_zai_settings(api_key: string, model: string): Promise<ZaiSettings> {
  const res = await authed_fetch(`${API_BASE}/api/settings/zai`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ api_key, model }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

/// Model providers. An agent's `model` is `provider:model`.
export type ProviderId = "local" | "zai" | "claude" | "codex";
export const PROVIDER_IDS: readonly ProviderId[] = ["local", "zai", "claude", "codex"];

export interface ProviderInfo {
  id: ProviderId;
  label: string;
  /// "local" | "api" (key) | "oauth" (login)
  auth: string;
  /// configured and reachable / logged in
  ready: boolean;
  status: string;
  models: { value: string; name: string }[];
}

export async function fetch_providers(): Promise<ProviderInfo[]> {
  return (await api("/api/providers", {}, true)).json();
}

/// `provider:model` → parts; null for a bare legacy name. Only the first
/// ':' separates (model ids such as `llama3:8b` keep theirs).
export function parse_model_ref(value: string): { provider: ProviderId; model: string } | null {
  const i = value.indexOf(":");
  if (i < 0) return null;
  const provider = value.slice(0, i) as ProviderId;
  const model = value.slice(i + 1).trim();
  return PROVIDER_IDS.includes(provider) && model ? { provider, model } : null;
}

/// Local provider: any OpenAI-compatible server (llama.cpp, LM Studio, …).
export interface LocalModelSettings {
  endpoint: string;
  /// whether a bearer key is stored (the key itself is never returned)
  api_key_set: boolean;
}

export async function fetch_local_settings(): Promise<LocalModelSettings> {
  return (await api("/api/settings/local")).json();
}

/// Save the Local provider. `api_key`: undefined keeps the stored key,
/// "" clears it.
export async function save_local_settings(endpoint: string, api_key?: string): Promise<LocalModelSettings> {
  return (
    await api("/api/settings/local", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ endpoint, api_key }),
    })
  ).json();
}

export async function zai_model_action(req: ZaiModelAction): Promise<ZaiSettings> {
  const res = await authed_fetch(`${API_BASE}/api/settings/zai/models`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(req),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export interface ZaiQuota {
  tokens_used_pct: number;
  time_limit_reset_ms: number | null;
  time_limit_pct: number | null;
}

export interface PlatformQuota {
  platform: string;
  available: boolean;
  reason: string | null;
  tokens_used_pct: number | null;
  window_reset_ms: number | null;
  window_used_pct: number | null;
}

export async function fetch_quota_board(): Promise<PlatformQuota[]> {
  const res = await authed_fetch(`${API_BASE}/api/quota`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return (await res.json()).platforms;
}

export async function fetch_zai_quota(): Promise<ZaiQuota> {
  const res = await authed_fetch(`${API_BASE}/api/settings/zai/quota`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function zai_say_hi(): Promise<{ ok: boolean; reply: string }> {
  const res = await authed_fetch(`${API_BASE}/api/settings/zai/hi`, { method: "POST" });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function chat_zai(
  message: string,
  model: string,
  system?: PromptSection[],
  agent?: string,
  thread_id?: number,
  image?: string,
  project_id?: number
): Promise<ChatReply> {
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  const token = get_token();
  if (token) headers.Authorization = `Bearer ${token}`;
  const res = await authed_fetch(`${API_BASE}/api/chat/zai`, {
    method: "POST",
    headers,
    body: JSON.stringify({ message, model: model || undefined, system, agent, thread_id, image, project_id }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export type ChatStreamEvent =
  | { type: "turn" }
  | { type: "delta"; text: string }
  | { type: "tool"; tool: string; input: string; ok: boolean; summary: string }
  | { type: "approval"; id: string; call: PendingCall }
  | { type: "done"; reply: ChatReply }
  | { type: "error"; error: string };

/// A tool call waiting for the user's yes/no.
export interface PendingCall {
  tool: string;
  subject: string;
  /// The rule or mode that asked, e.g. "mode:default".
  reason: string;
  /// The same in plain words.
  why?: string;
  /// Rule "Always allow" saves; null = only allow once is safe.
  suggested_rule: string | null;
  agent: string | null;
}

export type ApprovalDecision = "allow_once" | "always" | "deny";

async function post_approval(path: string, decision: ApprovalDecision, rule?: string): Promise<void> {
  const res = await api(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ decision, rule }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
}

/// Tool calls waiting for an answer in live chat turns.
export async function list_approvals(): Promise<{ id: string; call: PendingCall }[]> {
  const res = await api("/api/approvals");
  if (!res.ok) return [];
  const rows = (await res.json()) as (PendingCall & { id: string })[];
  return rows.map(({ id, ...call }) => ({ id, call }));
}

/// One thing waiting on the user: a live chat call, a parked card run or a
/// parked routine run.
export interface InboxItem {
  kind: "chat" | "card" | "routine";
  /// chat approval id ("" for cards and routines)
  id: string;
  card_id: number | null;
  routine_id: number | null;
  /// The stored request a routine item answers (`kind === "routine"`).
  request_id: number | null;
  title: string;
  call: PendingCall;
}

/// Everything waiting on the user (editor+). Silent: polled by the dock.
export async function fetch_inbox(): Promise<InboxItem[]> {
  return (await api("/api/approvals/inbox", {}, true)).json();
}

export type ApprovalStatus = "pending" | "allowed" | "denied" | "timed_out";
export type ApprovalSource = "chat" | "card" | "routine";

/// One approval round as the Approvals page lists it.
export interface ApprovalRequest {
  /// Stored request id (0 for a live chat call).
  id: number;
  /// The live chat approval id; null for cards and routines.
  chat_id: string | null;
  source: ApprovalSource;
  card_id: number | null;
  routine_id: number | null;
  /// Card title or routine name.
  title: string;
  call: PendingCall;
  status: ApprovalStatus;
  created_at: string;
  answered_at: string | null;
}

export interface ApprovalRequestsQuery {
  status?: ApprovalStatus;
  source?: ApprovalSource;
  limit?: number;
  offset?: number;
}

export interface ApprovalRequestsPage {
  requests: ApprovalRequest[];
  total: number;
  /// Waiting right now, every source.
  waiting: number;
  limit: number;
  offset: number;
}

/// Approval rounds, newest first.
export async function fetch_approval_requests(
  q: ApprovalRequestsQuery = {},
): Promise<ApprovalRequestsPage> {
  const qs = new URLSearchParams();
  if (q.status) qs.set("status", q.status);
  if (q.source) qs.set("source", q.source);
  if (q.limit != null) qs.set("limit", String(q.limit));
  if (q.offset) qs.set("offset", String(q.offset));
  const suffix = qs.toString() ? `?${qs}` : "";
  const res = await api(`/api/approvals/requests${suffix}`, {}, true);
  if (!res.ok) return { requests: [], total: 0, waiting: 0, limit: 0, offset: 0 };
  return res.json();
}

/// Answer a stored approval round (a card or routine run).
export async function answer_request(
  id: number,
  decision: ApprovalDecision,
  rule?: string,
): Promise<void> {
  await post_approval(`/api/approvals/requests/${id}`, decision, rule);
}

/// A finished card run or routine run, kept in the inbox until read.
export interface FinishNote {
  id: number;
  kind: "card_run" | "routine_run" | "wallet_request";
  card_id: number | null;
  routine_id: number | null;
  title: string;
  status: "ok" | "failed";
  summary: string;
  read: boolean;
  created_at: string;
}

/// Newest finish notifications. Silent: polled by the dock.
export async function fetch_notifications(): Promise<FinishNote[]> {
  return (await api("/api/notifications", {}, true)).json();
}

export async function read_notification(id: number): Promise<void> {
  await api(`/api/notifications/${id}/read`, { method: "POST" });
}

export async function read_all_notifications(): Promise<void> {
  await api("/api/notifications/read-all", { method: "POST" });
}

export interface RuleError {
  list: "mode" | "allow" | "ask" | "deny";
  index: number;
  message: string;
}

export interface PermissionVerdict {
  decision: "allow" | "ask" | "deny";
  reason: string;
  why: string;
}

/// Validate a policy draft and optionally try one call against it.
export async function check_permissions(
  permissions: AgentPermissions,
  probe?: { tool: string; subject: string },
): Promise<{ errors: RuleError[]; verdict: PermissionVerdict | null }> {
  const res = await api(
    "/api/permissions/check",
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ permissions, probe }),
    },
    true,
  );
  return res.json();
}

/// Answer a live chat approval (the waiting turn resumes).
export function answer_approval(id: string, decision: ApprovalDecision, rule?: string): Promise<void> {
  return post_approval(`/api/approvals/${encodeURIComponent(id)}`, decision, rule);
}

/// Start a new run of the card with a message as its task; answers as soon
/// as the run started. A question the last run waited on is dropped.
export async function send_card_message(id: number, text: string): Promise<void> {
  await api(`/api/tasks/${id}/message`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ text }),
  });
}

/// Answer the call a card run is parked on (allow resumes the run).
export function answer_card_approval(card_id: number, decision: ApprovalDecision, rule?: string): Promise<void> {
  return post_approval(`/api/tasks/${card_id}/approval`, decision, rule);
}

/// POST /api/chat/zai/stream and parse the SSE body, invoking `on_event` per
/// server event. Resolves with the final reply from the `done` event.
export async function chat_zai_stream(
  message: string,
  model: string,
  system: PromptSection[] | undefined,
  agent: string | undefined,
  thread_id: number | undefined,
  image: string | undefined,
  on_event: (ev: ChatStreamEvent) => void,
  run_id?: string,
  project_id?: number,
  card_id?: number
): Promise<ChatReply> {
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  const token = get_token();
  if (token) headers.Authorization = `Bearer ${token}`;
  const res = await authed_fetch(`${API_BASE}/api/chat/zai/stream`, {
    method: "POST",
    headers,
    body: JSON.stringify({ message, model: model || undefined, system, agent, thread_id, image, run_id, project_id, card_id }),
  });
  if (!res.ok || !res.body) throw new ApiError(res.status, await res.text());
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  let reply: ChatReply | null = null;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    buffer += decoder.decode(value, { stream: true });
    let sep = buffer.indexOf("\n\n");
    while (sep !== -1) {
      const frame = buffer.slice(0, sep);
      buffer = buffer.slice(sep + 2);
      sep = buffer.indexOf("\n\n");
      const ev = parse_sse_frame(frame);
      if (!ev) continue;
      on_event(ev);
      if (ev.type === "done") reply = ev.reply;
      if (ev.type === "error") throw new Error(ev.error);
    }
  }
  if (!reply) throw new ApiError(0, "stream ended without a done event");
  return reply;
}

const SSE_EVENT_LINE = /^event: (.*)$/;
const SSE_DATA_PREFIX = "data: ";

/// Ask the backend to abort a streamed chat run (engine checks the flag per
/// delta and before each tool round).
export async function cancel_chat_run(run_id: string): Promise<void> {
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  const token = get_token();
  if (token) headers.Authorization = `Bearer ${token}`;
  await authed_fetch(`${API_BASE}/api/chat/zai/cancel`, {
    method: "POST",
    headers,
    body: JSON.stringify({ run_id }),
  }).catch(() => {});
}

function parse_sse_frame(frame: string): ChatStreamEvent | null {
  let event = "";
  let data = "";
  for (const line of frame.split("\n")) {
    if (line.startsWith(SSE_DATA_PREFIX)) {
      data = line.slice(SSE_DATA_PREFIX.length);
    } else {
      const m = line.match(SSE_EVENT_LINE);
      if (m) event = m[1].trim();
    }
  }
  switch (event) {
    case "turn":
      return { type: "turn" };
    case "delta":
      return { type: "delta", text: JSON.parse(data).text ?? "" };
    case "tool": {
      const d = JSON.parse(data);
      return {
        type: "tool",
        tool: d.kind ?? "",
        input: d.input ?? "",
        ok: d.ok !== false,
        summary: d.summary ?? "",
      };
    }
    case "approval": {
      const d = JSON.parse(data);
      return {
        type: "approval",
        id: d.id,
        call: {
          tool: d.tool ?? "",
          subject: d.subject ?? "",
          reason: d.reason ?? "",
          why: d.why ?? "",
          suggested_rule: d.suggested_rule ?? null,
          agent: d.agent ?? null,
        },
      };
    }
    case "done":
      return { type: "done", reply: JSON.parse(data) as ChatReply };
    case "error":
      return { type: "error", error: JSON.parse(data).error ?? "unknown error" };
    default:
      return null;
  }
}

export interface ChatThreadRow {
  id: number;
  agent: string;
  title: string;
  created_at: string;
  updated_at: string;
}

export interface ChatMessageRow {
  id: number;
  thread_id: number;
  role: string;
  text: string;
  created_at: string;
}

export async function fetch_chat_threads(project_id?: number | null): Promise<ChatThreadRow[]> {
  const qs = project_id == null ? "" : `?project_id=${project_id}`;
  const res = await authed_fetch(`${API_BASE}/api/chat/threads${qs}`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function create_chat_thread(
  agent: string,
  title: string,
  project_id?: number | null
): Promise<ChatThreadRow> {
  const res = await authed_fetch(`${API_BASE}/api/chat/threads`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ agent, title, project_id: project_id ?? null }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function fetch_chat_messages(thread_id: number): Promise<ChatMessageRow[]> {
  const res = await authed_fetch(`${API_BASE}/api/chat/threads/${thread_id}`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

/// A turn still running in a thread (backend `LiveTurn`): survives a reload.
export interface LiveTurn {
  id: number;
  agent: string | null;
  /// Text of the current inference round so far.
  text: string;
}

export async function fetch_live_turns(thread_id: number): Promise<LiveTurn[]> {
  const res = await authed_fetch(`${API_BASE}/api/chat/threads/${thread_id}/live`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

/// Zed-style compaction: the backend summarizes the transcript and collapses
/// the stored history into that summary; returns the summary text.
export async function compact_chat_thread(thread_id: number): Promise<string> {
  const res = await authed_fetch(`${API_BASE}/api/chat/threads/${thread_id}/compact`, {
    method: "POST",
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  const data = await res.json();
  return data.summary as string;
}

export async function delete_chat_thread(thread_id: number): Promise<void> {
  const res = await authed_fetch(`${API_BASE}/api/chat/threads/${thread_id}`, { method: "DELETE" });
  if (!res.ok) throw new ApiError(res.status, await res.text());
}

export async function render_prompt(sections: PromptSection[]): Promise<RenderedPrompt> {
  const res = await authed_fetch(`${API_BASE}/api/prompts/render`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ sections }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function fetch_system_prompt(): Promise<string> {
  const res = await authed_fetch(`${API_BASE}/api/settings/system-prompt`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return (await res.json()).prompt;
}

export async function save_system_prompt(prompt: string): Promise<string> {
  const res = await authed_fetch(`${API_BASE}/api/settings/system-prompt`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ prompt }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return (await res.json()).prompt;
}

export async function fetch_sandboxes(): Promise<SandboxDir[]> {
  const res = await authed_fetch(`${API_BASE}/api/sandbox`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function purge_sandbox(pid: number): Promise<{ removed: boolean }> {
  const res = await authed_fetch(`${API_BASE}/api/sandbox/purge`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ pid }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function sweep_sandboxes(): Promise<{ removed: number }> {
  const res = await authed_fetch(`${API_BASE}/api/sandbox/sweep`, { method: "POST" });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export type JailResetReply = {
  agent: string;
  finished: number;
  profile_removed: boolean;
};

/** Tears down every sandbox of an agent and deletes its browser profile
 *  (cookies, logins). The next run starts from a clean jail. */
export async function reset_agent_jail(agent: string): Promise<JailResetReply> {
  return (
    await api(`/api/manager/agents/${encodeURIComponent(agent)}/reset`, { method: "POST" })
  ).json();
}

export type SandboxBuildState = "idle" | "running" | "done" | "failed";

export interface SandboxBuildJob {
  state: SandboxBuildState;
  fresh: boolean;
  started_at: string | null;
  finished_at: string | null;
  /** Build id of a finished build, or why it failed. */
  result: string | null;
  log: string[];
}

export interface SandboxImageStatus {
  image: string;
  exists: boolean;
  created: string | null;
  build: string | null;
  context_build: string | null;
  /** The sandbox build files changed since the image was built. */
  outdated: boolean;
  caches: { agent: string; build: string | null; current: boolean }[];
  job: SandboxBuildJob;
}

/** The default sandbox image, its agent caches and the last rebuild. */
export async function fetch_sandbox_image(): Promise<SandboxImageStatus> {
  return (await api("/api/sandbox/image")).json();
}

/** Rebuilds the default sandbox image in the background (owner only). */
export async function rebuild_sandbox_image(fresh: boolean): Promise<SandboxBuildJob> {
  return (
    await api("/api/sandbox/image/rebuild", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ fresh }),
    })
  ).json();
}

export interface SandboxLogEntry {
  role: string;
  content: string;
}

export async function fetch_sandbox_logs(path: string): Promise<SandboxLogEntry[]> {
  const res = await authed_fetch(`${API_BASE}/api/sandbox/logs?path=${encodeURIComponent(path)}`);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function fetch_workspaces(): Promise<Workspace[]> {
  return (await api("/api/workspaces")).json();
}

export async function create_workspace(name: string): Promise<Response> {
  return api("/api/workspaces", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name }),
  });
}

export async function fetch_projects(workspace_id: number): Promise<Project[]> {
  return (await api(`/api/workspaces/${workspace_id}/projects`)).json();
}

export async function create_project(workspace_id: number, name: string): Promise<Response> {
  return api(`/api/workspaces/${workspace_id}/projects`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name }),
  });
}

/// `null` unbinds; accepts an https URL or GitHub `owner/name`.
export async function set_project_repo(id: number, repo_url: string | null): Promise<Project> {
  const res = await api(`/api/projects/${id}/repo`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ repo_url }),
  });
  return res.json();
}

export async function fetch_tasks(project_id: number | null): Promise<Card[]> {
  const qs = project_id == null ? "" : `?project_id=${project_id}`;
  return (await api(`/api/tasks${qs}`)).json();
}

export async function set_task_status(id: number, status: string): Promise<Response> {
  return api(`/api/tasks/${id}/status`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ status }),
  });
}

export async function create_task(
  project_id: number | null,
  title: string,
  description: string,
  priority: string
): Promise<Response> {
  return api("/api/tasks", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ project_id, title, description, priority }),
  });
}

export async function fetch_cards(project_id: number | null): Promise<Card[]> {
  const qs = project_id == null ? "" : `?project_id=${project_id}`;
  return (await api(`/api/task/cards${qs}`)).json();
}

export interface CardRunRecord {
  id: number;
  trigger: string;
  agent: string;
  ok: boolean;
  summary: string;
  started_at: string;
  finished_at: string | null;
}

export async function fetch_card_runs(card_id: number): Promise<CardRunRecord[]> {
  return (await api(`/api/task/cards/${card_id}/runs`)).json();
}

/** One entry of the persisted agent run stream (gen/tool/output/retry). */
export interface RunEvent {
  id: number;
  card_id: number;
  kind: string;
  text: string;
  created_at: string;
}

export async function fetch_card_events(card_id: number, after = 0): Promise<RunEvent[]> {
  return (await api(`/api/tasks/${card_id}/events?after=${after}`)).json();
}

export interface ActiveRun {
  card: Card;
  progress: { round: number; rounds: number; last_tool: string; rate_limited?: boolean } | null;
}

export async function fetch_active_runs(silent = false): Promise<ActiveRun[]> {
  return (await api(`/api/runs/active`, {}, silent)).json();
}

export async function create_card(
  project_id: number,
  column_id: string,
  title: string,
  description: string,
  priority: string,
  labels?: string[],
  checklist?: ChecklistItem[],
  estimate?: number | null
): Promise<Response> {
  return api("/api/task/cards", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      project_id,
      column_id,
      title,
      description,
      priority,
      labels: labels ? JSON.stringify(labels) : null,
      checklist: checklist ? JSON.stringify(checklist) : null,
      estimate: estimate ?? null,
    }),
  });
}

export async function move_card(id: number, column_id: string, position: number): Promise<Response> {
  return api(`/api/task/cards/${id}/move`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ column_id, position }),
  });
}

export async function remove_card(id: number): Promise<Response> {
  return api(`/api/task/cards/${id}`, { method: "DELETE" });
}

export async function update_card(
  id: number,
  title: string,
  description: string,
  assignee: string | null,
  priority?: string,
  deadline?: string | null,
  labels?: string[],
  checklist?: ChecklistItem[],
  estimate?: number | null
): Promise<Card> {
  const res = await api(`/api/task/cards/${id}`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      title,
      description,
      assignee,
      priority,
      deadline,
      labels: labels ? JSON.stringify(labels) : null,
      checklist: checklist ? JSON.stringify(checklist) : null,
      estimate: estimate ?? null,
    }),
  });
  return res.json();
}

export async function fetch_comments(card_id: number): Promise<Comment[]> {
  return (await api(`/api/task/cards/${card_id}/comments`)).json();
}

export async function add_comment(card_id: number, body: string): Promise<Comment> {
  const res = await api(`/api/task/cards/${card_id}/comments`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ body }),
  });
  return res.json();
}

const CHAT_MAX_TOKENS = 1024;

/// Ask the agent engine a question (same backend as the Chat page).
/// `card_id` targets a task card: tool artifacts attach to it as resources.
export async function chat(
  message: string,
  card_id?: number,
  agent?: string
): Promise<ChatReply> {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
  };
  const token = get_token();
  if (token) headers["Authorization"] = `Bearer ${token}`;
  const res = await authed_fetch(`${API_BASE}/api/chat`, {
    method: "POST",
    headers,
    body: JSON.stringify({
      message,
      max_tokens: CHAT_MAX_TOKENS,
      search: "auto",
      card_id,
      agent,
    }),
  });
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

/// Ask the backend to interrupt the card's in-flight agent run (it stops at
/// the next tool round, tears its slot down and posts the output comment).
export async function cancel_card_run(id: number): Promise<boolean> {
const headers: Record<string, string> = { "Content-Type": "application/json" };
const token = get_token();
if (token) headers.Authorization = `Bearer ${token}`;
const res = await authed_fetch(`${API_BASE}/api/task/cards/${id}/cancel`, {
  method: "POST",
  headers,
});
if (!res.ok) throw new ApiError(res.status, await res.text());
return res.json();
}

export interface HostSpec {
  hostname: string;
  os: string;
  arch: string;
  cpu_model: string;
  cpu_cores: number;
  memory_bytes: number;
}

export interface AgentBrief {
  name: string;
  runs: number;
  last_cmd: string | null;
}

export interface MachineView {
  hostname: string;
  os: string;
  arch: string;
  role: string;
  ram_gib: number;
  ok: boolean;
  local: boolean;
  agents: AgentBrief[];
  sandboxes: SandboxDir[];
}

export async function fetch_machines(): Promise<MachineView[]> {
  return (await api("/api/machines")).json();
}

export interface MachineAgent {
  agent: string;
  work_tree: string;
  runs: number;
  last_cmd: string | null;
}

export interface AgentLogs {
  agent: string;
  work_tree: string;
  runs: number;
  transcript: string[];
  last_result: string | null;
  machine: string;
}

export interface ActivityEntry { id: number; kind: string; message: string; created_at: string }

export async function fetch_activity(): Promise<ActivityEntry[]> {
  return (await api("/api/activity")).json();
}

export interface CardAgentState {
  name: string | null;
  state: { run?: CardRun } | null;
}

export async function fetch_card_agent(id: number): Promise<CardAgentState> {
  return (await api(`/api/task/cards/${id}/agent`)).json();
}

export async function fetch_machine_agents(): Promise<MachineAgent[]> {
  const data: { agents: MachineAgent[] } = await (await api("/api/manager/agents")).json();
  return data.agents;
}

export async function fetch_agent_logs(agent: string): Promise<AgentLogs> {
  return (await api(`/api/manager/agents/${encodeURIComponent(agent)}/logs`)).json();
}

export interface AgentWhere {
  agent: string;
  machine: string;
  local: boolean;
}

/** Which machine an agent runs on — works for local and remote agents. */
// Whereis is a status probe: a 404 just means "not running right now" and
// callers render that inline, so it must not raise the global error toast.
export async function fetch_agent_machine(agent: string): Promise<AgentWhere> {
  const res = await api(`/api/agents/whereis/${encodeURIComponent(agent)}`, {}, true);
  if (!res.ok) throw new ApiError(res.status, await res.text());
  return res.json();
}

export async function run_agent_command(agent: string, cmd: string): Promise<string> {
  const res: { agent: string; output: string } = await (
    await api(`/api/manager/agents/${encodeURIComponent(agent)}/run`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ cmd }),
    })
  ).json();
  return res.output;
}

export interface StoredOutcome {
  agent: string;
  result: string | null;
}

export async function finish_manager_agent(agent: string): Promise<StoredOutcome> {
  return (
    await api(`/api/manager/agents/${encodeURIComponent(agent)}/finish`, { method: "POST" })
  ).json();
}

// ---- Routines: recurring automation, separate entity from tasks ----

export enum RoutineKind {
  Agent = "agent",
  Script = "script",
  ScriptAgent = "script_agent",
}

export enum ScriptLang {
  Rust = "rust",
  Bash = "bash",
}

export interface Routine {
  id: number;
  name: string;
  cron: string;
  agent: string;
  instruction: string;
  enabled: boolean;
  /// Post finishes to the Discord alert webhook (Settings → alerts).
  discord_notify: boolean;
  /// Pings: @everyone, @here, user id, <@id>, <@&id>, role:id.
  discord_mention: string;
  /// What a run does: ask the agent, run the script, or script then agent.
  kind: RoutineKind;
  /// Script run in the podman sandbox (script kinds).
  script: string;
  /// Rust comes first; bash is for gluing a few commands.
  script_lang: ScriptLang;
  /// Sandbox image for the script; empty = default image.
  image: string;
  /// Outbound internet for the script (off by default).
  network: boolean;
  created_at: string;
}

export interface RoutineRun {
  id: number;
  routine_id: number;
  trigger: string;
  started_at: string;
  finished_at: string | null;
  ok: boolean;
  /// First 400 characters of `output`.
  summary: string;
  /// The run's full reply (empty on runs recorded before it was kept).
  output: string;
  /// The run stopped on a call that needs the owner's approval (no run row
  /// yet); it is in the approvals list.
  parked?: boolean;
}

export async function fetch_routines(): Promise<Routine[]> {
  return (await api("/api/routines")).json();
}

/// Create/update body; matches the backend `RoutineRequest`.
export type RoutineInput = Omit<Routine, "id" | "created_at">;

export async function create_routine(input: RoutineInput): Promise<Routine> {
  return (
    await api("/api/routines", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(input),
    })
  ).json();
}

export async function update_routine(id: number, input: RoutineInput): Promise<Routine> {
  return (
    await api(`/api/routines/${id}`, {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(input),
    })
  ).json();
}

export async function delete_routine(id: number): Promise<void> {
  await api(`/api/routines/${id}`, { method: "DELETE" });
}

export async function run_routine(id: number): Promise<RoutineRun> {
  return (
    await api(`/api/routines/${id}/run`, { method: "POST" })
  ).json();
}

/// Send what a run's HTML page submitted back to the agent: the routine runs
/// again with that run's output and the reply in its prompt (owner only).
export async function reply_routine(id: number, run_id: number, reply: string): Promise<RoutineRun> {
  return (
    await api(`/api/routines/${id}/run`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ run_id, reply }),
    })
  ).json();
}

/// One page of a routine's run history, newest first.
export interface RoutineRunPage {
  runs: RoutineRun[];
  /// All runs of the routine.
  total: number;
  limit: number;
  offset: number;
}

export async function fetch_routine_runs(id: number, limit: number, offset: number): Promise<RoutineRunPage> {
  return (await api(`/api/routines/${id}/runs?limit=${limit}&offset=${offset}`)).json();
}

export async function fetch_card_resources(
  card_id: number
): Promise<{ id: number; name: string; content: string; created_at: string }[]> {
  return (await api(`/api/task/cards/${card_id}/resources`)).json();
}

export interface UploadReply {
  path: string;
}

export async function upload_attachment(file: File): Promise<UploadReply> {
  const body = new FormData();
  body.append("file", file);
  const res = await api("/api/attachments", { method: "POST", body });
  return res.json();
}

export interface AttachmentCardRef {
  id: number;
  title: string;
  project_id: number | null;
}

export interface AttachmentInfo {
  path: string;
  name: string;
  size: number;
  modified: string | null;
  cards: AttachmentCardRef[];
}

export async function fetch_attachments(): Promise<AttachmentInfo[]> {
  return (await api("/api/attachments")).json();
}

export async function delete_attachment(path: string): Promise<Response> {
  return api(`/api/attachments?path=${encodeURIComponent(path)}`, { method: "DELETE" });
}

export async function fetch_attachment_blob(path: string): Promise<Blob> {
  const res = await api(`/api/attachments/file?path=${encodeURIComponent(path)}`);
  return res.blob();
}

export async function set_card_image(id: number, image: string | null): Promise<Response> {
  return api(`/api/task/cards/${id}/image`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ image }),
  });
}

export async function run_card(id: number): Promise<CardRun> {
  const res = await api(`/api/task/cards/${id}/run`, { method: "POST" });
  return res.json();
}

export async function retry_card_with_context(id: number): Promise<CardRun> {
  const res = await api(`/api/task/cards/${id}/retry`, { method: "POST" });
  return res.json();
}

export async function rename_card(card: Card, title: string): Promise<Response> {
  return api(`/api/task/cards/${card.id}`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      title,
      description: card.description,
      assignee: card.assignee ?? null,
      priority: card.priority,
      deadline: card.deadline ?? null,
      labels: card.labels,
      checklist: card.checklist,
      estimate: card.estimate,
    }),
  });
}

export async function set_card_schedule(id: number, cron: string | null): Promise<Response> {
  return api(`/api/task/cards/${id}/schedule`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ cron }),
  });
}

export async function fetch_cronjobs(): Promise<CronJob[]> {
  return (await api("/api/cronjobs")).json();
}

export async function fetch_agents(): Promise<Agent[]> {
  return (await api("/api/agents")).json();
}

export async function create_agent(fields: Omit<Agent, "id">): Promise<Agent> {
  const res = await api("/api/agents", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(fields),
  });
  return res.json();
}

export async function update_agent(
  id: number | "new",
  fields: Omit<Agent, "id">
): Promise<Response> {
  return api(`/api/agents/${id}`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(fields),
  });
}

export async function remove_agent(id: number | "new"): Promise<Response> {
  return api(`/api/agents/${id}`, { method: "DELETE" });
}

export async function set_agent(
  id: number,
  name: string,
  state: unknown
): Promise<Response> {
  return api(`/api/task/cards/${id}/agent`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, state }),
  });
}

export interface Skill {
  id: number;
  name: string;
  body: string;
}

export async function fetch_skills(): Promise<Skill[]> {
  return (await api("/api/skills")).json();
}

export async function create_skill(name: string, body: string): Promise<Skill> {
  const res = await api("/api/skills", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, body }),
  });
  return res.json();
}

export async function update_skill(
  id: number,
  name: string,
  body: string
): Promise<Response> {
  return api(`/api/skills/${id}`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, body }),
  });
}

export async function remove_skill(id: number): Promise<Response> {
  return api(`/api/skills/${id}`, { method: "DELETE" });
}

export async function fetch_agent_skills(agent_id: number): Promise<Skill[]> {
  return (await api(`/api/agents/${agent_id}/skills`)).json();
}

export async function attach_agent_skill(
  agent_id: number,
  skill_id: number
): Promise<Response> {
  return api(`/api/agents/${agent_id}/skills`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ skill_id }),
  });
}

export async function detach_agent_skill(
  agent_id: number,
  skill_id: number
): Promise<Response> {
  return api(`/api/agents/${agent_id}/skills/${skill_id}`, {
    method: "DELETE",
  });
}

// ── MCP connections (owner only) ──

export type McpTransport =
  | { transport: "stdio"; command: string; args: string[]; env: Record<string, string> }
  | { transport: "http"; url: string; headers: Record<string, string> };

/// OAuth sign-in of an HTTP server. `client_secret` and `refresh_token`
/// come back masked; a masked `refresh_token` means "signed in" (the API
/// never accepts a value for it).
export interface McpOAuthConfig {
  client_id: string;
  client_secret: string;
  auth_url: string;
  token_url: string;
  scopes: string[];
  redirect_uri: string;
  refresh_token?: string;
}

export type McpServerConfig = { name: string; enabled: boolean; oauth?: McpOAuthConfig } & McpTransport;

/// The backend route a provider redirects the browser to after consent.
export const MCP_OAUTH_CALLBACK_PATH = "/api/mcp/oauth/callback";

export interface McpToolInfo {
  name: string;
  description?: string;
}

/// A configured server (secret header/env values come back masked) with
/// its live status.
export type McpServerView = McpServerConfig & {
  connected: boolean;
  error: string | null;
  tools: McpToolInfo[];
};

/// What the API returns in place of a stored secret; sending it back keeps
/// the stored value.
export const MCP_SECRET_MASK = "••••••";

export async function fetch_mcp_servers(): Promise<McpServerView[]> {
  return (await api("/api/mcp/servers", {}, true)).json();
}

/// Save (add or replace by name) and connect; returns the full list.
export async function save_mcp_server(server: McpServerConfig): Promise<McpServerView[]> {
  return (
    await api("/api/mcp/servers", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(server),
    })
  ).json();
}

export async function remove_mcp_server(name: string): Promise<McpServerView[]> {
  return (await api(`/api/mcp/servers/${encodeURIComponent(name)}`, { method: "DELETE" })).json();
}

/// Reconnect and list tools.
export async function test_mcp_server(name: string): Promise<McpServerView> {
  return (await api(`/api/mcp/servers/${encodeURIComponent(name)}/test`, { method: "POST" })).json();
}

/// Start an OAuth sign-in: the provider's consent page URL.
export async function start_mcp_oauth(name: string): Promise<string> {
  const res = await api(`/api/mcp/servers/${encodeURIComponent(name)}/oauth`, { method: "POST" });
  return ((await res.json()) as { url: string }).url;
}

/// Finish a sign-in from the address the browser landed on after consent
/// (for a browser that could not reach the redirect URI itself).
export async function finish_mcp_oauth(url: string): Promise<McpServerView[]> {
  return (
    await api("/api/mcp/oauth/finish", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ url }),
    })
  ).json();
}

/// Sign out of a server (the backend forgets its refresh token).
export async function disconnect_mcp_oauth(name: string): Promise<McpServerView[]> {
  return (await api(`/api/mcp/servers/${encodeURIComponent(name)}/oauth`, { method: "DELETE" })).json();
}

// ── web search engine (owner only) ──

export type SearchEngineId = "duckduckgo" | "brave" | "searxng";

export interface SearchEngineSettings {
  engine: SearchEngineId;
  url: string;
  api_key_set: boolean;
}

export interface SearchHit {
  title: string;
  url: string;
  snippet: string;
}

export async function fetch_search_engine(): Promise<SearchEngineSettings> {
  return (await api("/api/settings/search", {}, true)).json();
}

/// `api_key` undefined keeps the stored Brave key.
export async function save_search_engine(
  engine: SearchEngineId,
  opts: { api_key?: string; url?: string } = {},
): Promise<SearchEngineSettings> {
  return (
    await api("/api/settings/search", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ engine, ...opts }),
    })
  ).json();
}

export async function test_search_engine(query: string): Promise<SearchHit[]> {
  return (
    await api("/api/settings/search/test", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ query }),
    })
  ).json();
}

// ── Default agent: runs cards / routines / chat turns that name none ──

export async function fetch_default_agent(): Promise<string | null> {
  return ((await api("/api/settings/default-agent")).json() as Promise<{ agent: string | null }>).then(
    (v) => v.agent,
  );
}

/// `null` clears the default.
export async function save_default_agent(agent: string | null): Promise<string | null> {
  const res = await api("/api/settings/default-agent", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ agent }),
  });
  return ((await res.json()) as { agent: string | null }).agent;
}

// ── Sandbox limits (owner): keep the host alive ──

/** Sizes in MiB; 0 = unlimited (not allowed for max_processes). */
export interface SandboxLimitsValues {
  max_memory_mb?: number;
  max_cpu_seconds?: number;
  max_file_size_mb?: number;
  max_work_tree_mb?: number;
  max_processes?: number;
}

export interface SandboxLimitsView {
  /** What setting.json holds (missing field = built-in default). */
  saved: SandboxLimitsValues;
  /** What every new sandbox command runs with now. */
  effective: Required<SandboxLimitsValues>;
}

export async function fetch_sandbox_limits(): Promise<SandboxLimitsView> {
  return (await api("/api/settings/sandbox", {}, true)).json();
}

export async function save_sandbox_limits(values: SandboxLimitsValues): Promise<SandboxLimitsView> {
  return (
    await api("/api/settings/sandbox", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(values),
    })
  ).json();
}

// ── Agent sessions: every sandbox an agent works in (chat + card runs) ──

export type AgentSessionStatus = "running" | "finished" | "interrupted";
export type AgentSessionKind = "chat" | "one_turn" | "card" | "agent_run";

export interface AgentSession {
  id: number;
  kind: AgentSessionKind;
  key: string;
  agent: string;
  work_tree: string;
  status: AgentSessionStatus;
  runs: number;
  last_cmd: string | null;
  context_path: string;
  started_at: string;
  updated_at: string;
  finished_at: string | null;
}

export interface AgentSessionList {
  running: number;
  by_kind: Partial<Record<AgentSessionKind, number>>;
  sessions: AgentSession[];
}

export async function fetch_agent_sessions(
  status: AgentSessionStatus | null = null,
  limit?: number,
): Promise<AgentSessionList> {
  const q = new URLSearchParams();
  if (status) q.set("status", status);
  if (limit) q.set("limit", String(limit));
  const qs = q.toString();
  return (await api(`/api/agent-sessions${qs ? `?${qs}` : ""}`)).json();
}

/** The session's context.md (live while running, archived after). */
export async function fetch_agent_session_context(id: number): Promise<string> {
  return (await api(`/api/agent-sessions/${id}/context`, {}, true)).text();
}

// ── Artifacts: images, videos + HTML pages agents produced (chat + card runs) ──

export type ArtifactKind = "image" | "video" | "html";

export interface ArtifactItem {
  id: number;
  kind: ArtifactKind;
  name: string;
  /// Path inside the work tree it came from.
  path: string;
  mime: string;
  size: number;
  source: "chat" | "card_run";
  agent: string;
  thread_id: string | null;
  card_id: number | null;
  project_id: number | null;
  created_at: string;
}

export interface ArtifactQuery {
  project_id?: number | null;
  card_id?: number | null;
  thread_id?: string | null;
  limit?: number;
}

export async function fetch_artifacts(q: ArtifactQuery = {}): Promise<ArtifactItem[]> {
  const params = new URLSearchParams();
  for (const [k, v] of Object.entries(q)) {
    if (v != null && v !== "") params.set(k, String(v));
  }
  const qs = params.toString();
  return (await api(`/api/artifacts${qs ? `?${qs}` : ""}`)).json();
}

/// Bytes need the bearer token, so the UI fetches a blob instead of
/// pointing <img>/<iframe> at the API.
export async function fetch_artifact_blob(id: number): Promise<Blob> {
  return (await api(`/api/artifacts/${id}/raw`, {}, true)).blob();
}

export async function delete_artifact(id: number): Promise<void> {
  await api(`/api/artifacts/${id}`, { method: "DELETE" });
}

/// Delete several artifacts at once; returns how many were really removed.
export async function delete_artifacts(ids: number[]): Promise<number> {
  const res = await api("/api/artifacts/delete", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ ids }),
  });
  return ((await res.json()) as { deleted: number }).deleted;
}

// ── Files: the workspace directory the backend runs in (same tree as OS + IDE) ──

export interface FileEntry {
  name: string;
  dir: boolean;
  size: number;
  /// RFC 3339, null when the OS gives no modified time.
  modified: string | null;
}

export interface FileListing {
  /// Absolute path of the managed root.
  root: string;
  /// Folder the listing is of ("" = root).
  path: string;
  entries: FileEntry[];
}

/// Extensions the UI shows as text instead of opening the raw bytes.
const FILE_TEXT_EXT_RE = /\.(txt|md|json|toml|ya?ml|rs|tsx?|jsx?|py|sh|html?|css|csv|xml)$/i;

export function file_is_text(name: string): boolean {
  return FILE_TEXT_EXT_RE.test(name);
}

export async function fetch_files(path = ""): Promise<FileListing> {
  const qs = path ? `?${new URLSearchParams({ path })}` : "";
  return (await api(`/api/files${qs}`)).json();
}

export async function fetch_file_blob(path: string): Promise<Blob> {
  const qs = new URLSearchParams({ path });
  return (await api(`/api/files/raw?${qs}`, {}, true)).blob();
}

export async function create_folder(path: string): Promise<void> {
  const qs = new URLSearchParams({ path });
  await api(`/api/files/dir?${qs}`, { method: "POST" });
}

export async function upload_file(dir: string, file: File): Promise<void> {
  const body = new FormData();
  body.append("file", file);
  const qs = dir ? `?${new URLSearchParams({ path: dir })}` : "";
  await api(`/api/files/content${qs}`, { method: "POST", body });
}

export async function rename_file(from: string, to: string): Promise<void> {
  await api("/api/files", {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ from, to }),
  });
}

export async function delete_file(path: string): Promise<void> {
  const qs = new URLSearchParams({ path });
  await api(`/api/files?${qs}`, { method: "DELETE" });
}

const HTML_EXT_RE = /\.html?$/i;
const VIDEO_EXT_RE = /\.(mp4|m4v|webm)$/i;

/// Display kind of a chat tool artifact (the trace only knows its path).
export function artifact_kind_of(path: string): ArtifactKind {
  if (HTML_EXT_RE.test(path)) return "html";
  if (VIDEO_EXT_RE.test(path)) return "video";
  return "image";
}

/// Tool artifacts that were kept (have an id), in order, without repeats.
export function stored_artifacts(tools: ChatToolUse[] | undefined): (ChatArtifact & { id: number })[] {
  const seen = new Set<number>();
  const out: (ChatArtifact & { id: number })[] = [];
  for (const t of tools ?? []) {
    for (const a of t.artifacts ?? []) {
      if (a.id == null || seen.has(a.id)) continue;
      seen.add(a.id);
      out.push({ ...a, id: a.id });
    }
  }
  return out;
}

/// One task by id (any role).
export async function fetch_task(id: number): Promise<Card> {
  return (await api(`/api/tasks/${id}`)).json();
}

/// One sandbox env var of an agent. A secret's value comes back masked;
/// sending the mask back (or no value) keeps the stored one.
export interface AgentEnvVar {
  name: string;
  value: string;
  secret: boolean;
}

export async function fetch_agent_env(agent_id: number): Promise<AgentEnvVar[]> {
  const res = await api(`/api/agents/${agent_id}/env`);
  const body = await res.json();
  return body.vars as AgentEnvVar[];
}

/// GitHub OAuth App used for agent sign-in (`client_id` empty = not set up).
export async function fetch_github_app(): Promise<string> {
  const res = await api(`/api/settings/github`);
  return ((await res.json()).client_id as string) ?? "";
}

/// Owner only: save the OAuth App client id (blank clears it).
export async function save_github_app(client_id: string): Promise<string> {
  const res = await api(`/api/settings/github`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ client_id }),
  });
  return ((await res.json()).client_id as string) ?? "";
}

export interface GithubConnect {
  flow_id: string;
  user_code: string;
  verification_uri: string;
  interval: number;
  expires_in: number;
}

export interface GithubPoll {
  status: "pending" | "connected" | "denied" | "expired" | "failed";
  interval: number;
  login?: string;
  error?: string;
}

/// Start a device-flow sign-in for the agent's own GitHub account.
export async function connect_agent_github(agent_id: number): Promise<GithubConnect> {
  const res = await api(`/api/agents/${agent_id}/github/connect`, { method: "POST" });
  return (await res.json()) as GithubConnect;
}

export async function poll_agent_github(agent_id: number, flow_id: string): Promise<GithubPoll> {
  const res = await api(`/api/agents/${agent_id}/github/poll`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ flow_id }),
  });
  return (await res.json()) as GithubPoll;
}

/// Remove GH_TOKEN + git identity from the agent's env.
export async function disconnect_agent_github(agent_id: number): Promise<AgentEnvVar[]> {
  const res = await api(`/api/agents/${agent_id}/github`, { method: "DELETE" });
  return (await res.json()).vars as AgentEnvVar[];
}

/// Replaces the agent's whole env list (variables left out are removed).
export async function save_agent_env(
  agent_id: number,
  vars: { name: string; value?: string; secret: boolean }[]
): Promise<AgentEnvVar[]> {
  const res = await api(`/api/agents/${agent_id}/env`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ vars }),
  });
  const body = await res.json();
  return body.vars as AgentEnvVar[];
}

// ── Agent wallets: requests the owner approves, grants, history, keys ──

export type WalletRequestStatus = "pending" | "approved" | "denied" | "signed" | "expired" | "failed";

export interface WalletDecoded {
  summary: string;
  lines: string[];
  /// lamports / wei leaving the wallet, as a decimal string
  native: string;
  targets: string[];
  /// set = always asked, a grant never covers it
  risky: string | null;
}

export interface WalletRequest {
  id: number;
  agent: string;
  scope: string;
  card_id: number | null;
  chain: string;
  kind: string;
  payload: string;
  send: boolean;
  reason: string;
  origin: string;
  decoded: WalletDecoded;
  status: WalletRequestStatus;
  result: string | null;
  error: string | null;
  grant_id: number | null;
  decided_by: string | null;
  created_at: string;
  decided_at: string | null;
  /// the task is done or failed (or gone)
  task_done: boolean;
}

export interface WalletGrantLimits {
  expires_at: string | null;
  until_done: boolean;
  max_signs: number | null;
  max_native_per_tx: string | null;
  max_native_per_day: string | null;
  allowed_targets: string[];
}

export interface WalletGrant {
  id: number;
  agent: string;
  scope: string;
  card_id: number | null;
  chain: string;
  limits: WalletGrantLimits;
  uses: number;
  revoked: boolean;
  request_id: number | null;
  created_by: string;
  created_at: string;
  revoked_at: string | null;
  /// the task is done or failed (or gone): an `until_done` grant is over
  task_done: boolean;
}

export interface WalletSignature {
  id: number;
  request_id: number;
  grant_id: number | null;
  agent: string;
  scope: string;
  card_id: number | null;
  chain: string;
  kind: string;
  native: string;
  summary: string;
  tx_ref: string | null;
  created_at: string;
}

export interface WalletKey {
  id: number;
  agent: string;
  family: "solana" | "evm";
  address: string;
  created_at: string;
}

export interface WalletGrantForm {
  hours: number | null;
  until_done: boolean;
  max_signs: number | null;
  max_native_per_tx: string | null;
  max_native_per_day: string | null;
  allowed_targets: string[];
}

export type WalletDecision = "approve_once" | "deny" | "grant";

const JSON_HEADERS = { "Content-Type": "application/json" };

export async function fetch_wallet_requests(status?: WalletRequestStatus): Promise<WalletRequest[]> {
  return (await api(`/api/wallet/requests${status ? `?status=${status}` : ""}`)).json();
}

export async function answer_wallet_request(
  id: number,
  decision: WalletDecision,
  grant?: WalletGrantForm,
): Promise<{ request: WalletRequest; grant_id: number | null }> {
  const res = await api(`/api/wallet/requests/${id}`, {
    method: "POST",
    headers: JSON_HEADERS,
    body: JSON.stringify({ decision, grant }),
  });
  return res.json();
}

export async function fetch_wallet_grants(): Promise<WalletGrant[]> {
  return (await api("/api/wallet/grants")).json();
}

export async function revoke_wallet_grant(id: number): Promise<void> {
  await api(`/api/wallet/grants/${id}`, { method: "DELETE" });
}

export async function fetch_wallet_signatures(card_id?: number): Promise<WalletSignature[]> {
  return (await api(`/api/wallet/signatures${card_id ? `?card_id=${card_id}` : ""}`)).json();
}

export async function fetch_wallets(): Promise<WalletKey[]> {
  return (await api("/api/wallet/wallets")).json();
}

/// `secret` blank = generate a new key. The secret is never returned.
export async function create_wallet(agent: string, family: string, secret?: string): Promise<WalletKey> {
  const res = await api("/api/wallet/wallets", {
    method: "POST",
    headers: JSON_HEADERS,
    body: JSON.stringify({ agent, family, import: secret || null }),
  });
  return res.json();
}

export async function delete_wallet(id: number): Promise<void> {
  await api(`/api/wallet/wallets/${id}`, { method: "DELETE" });
}

export async function fetch_wallet_balance(
  id: number,
  chain: string,
): Promise<{ chain: string; balance: string; unit: string; decimals: number }> {
  return (await api(`/api/wallet/wallets/${id}/balance?chain=${encodeURIComponent(chain)}`)).json();
}

export async function fetch_wallet_rpc(): Promise<Record<string, string>> {
  return (await api("/api/wallet/rpc")).json();
}

export async function save_wallet_rpc(urls: Record<string, string>): Promise<Record<string, string>> {
  const res = await api("/api/wallet/rpc", { method: "PUT", headers: JSON_HEADERS, body: JSON.stringify(urls) });
  return res.json();
}

/// `amount / 10^decimals` without float rounding (amounts are u128 strings).
export function fmt_units(amount: string, decimals: number): string {
  const digits = (amount || "0").replace(/^0+/, "") || "0";
  const padded = digits.padStart(decimals + 1, "0");
  const whole = padded.slice(0, padded.length - decimals);
  const frac = padded.slice(padded.length - decimals).replace(/0+$/, "");
  return frac ? `${whole}.${frac}` : whole;
}

/// Inverse of `fmt_units`: "1.5" SOL → "1500000000". Empty → null.
export function to_base_units(value: string, decimals: number): string | null {
  const v = value.trim();
  if (!v) return null;
  if (!/^\d+(\.\d+)?$/.test(v)) throw new Error(`"${value}" is not an amount`);
  const [whole, frac = ""] = v.split(".");
  if (frac.length > decimals) throw new Error(`at most ${decimals} decimals`);
  return (BigInt(whole) * 10n ** BigInt(decimals) + BigInt(frac.padEnd(decimals, "0") || "0")).toString();
}

/// Native coin of a chain string.
export function native_unit(chain: string): { unit: string; decimals: number } {
  return chain.startsWith("solana") ? { unit: "SOL", decimals: 9 } : { unit: "ETH", decimals: 18 };
}

// ── Experience: what card runs taught, and what follows from it ──

/// One agent with one model over the days asked for.
export interface AgentExperience {
  agent: string;
  /// "" for runs recorded before the model was kept.
  model: string;
  runs: number;
  ok: number;
  /// Failed by the agent's own doing.
  failed: number;
  /// Stopped to wait for an approval.
  parked: number;
  cancelled: number;
  /// Model unreachable, setup failed, denied: says nothing about the agent.
  other: number;
  avg_rounds: number | null;
  avg_secs: number | null;
  last_run: string | null;
  /// Chance that the next run succeeds, 0..1 (0.5 before any run).
  expected: number;
  /// How many runs' worth of evidence `expected` stands on.
  evidence: number;
  asked: number;
  denied: number;
}

export async function fetch_experience(days: number, project_id?: number | null): Promise<AgentExperience[]> {
  const query = new URLSearchParams({ days: String(days) });
  if (project_id != null) query.set("project_id", String(project_id));
  return (await api(`/api/experience/agents?${query}`)).json();
}

export interface DrivePull {
  drive: "priority" | "deadline" | "position" | "experience";
  pull: number;
}

/// A waiting card and why it stands where it does.
export interface NextCard {
  card_id: number;
  project_id: number | null;
  title: string;
  agent: string | null;
  score: number;
  pulls: DrivePull[];
  /// Autopilot may take it: an agent is pinned.
  runnable: boolean;
}

export async function fetch_next_cards(project_id?: number | null): Promise<NextCard[]> {
  const query = project_id != null ? `?project_id=${project_id}` : "";
  return (await api(`/api/experience/next${query}`)).json();
}

export interface ModelSuggestion {
  agent: string;
  current: string;
  current_expected: number;
  suggested: string;
  suggested_expected: number;
  chance: number;
}

export interface RuleSuggestion {
  agent: string;
  rule: string;
  times: number;
  tool: string;
  subject: string;
}

export interface ExperienceSuggestions {
  models: ModelSuggestion[];
  rules: RuleSuggestion[];
}

export async function fetch_suggestions(): Promise<ExperienceSuggestions> {
  return (await api("/api/experience/suggestions")).json();
}

/// Add a suggested rule to the agent's allow rules (editor+).
export async function apply_suggested_rule(agent: string, rule: string): Promise<void> {
  await api("/api/experience/suggestions/rule", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ agent, rule }),
  });
}

export type LessonStatus = "proposed" | "accepted" | "rejected";

export interface Lesson {
  id: number;
  agent: string;
  card_id: number | null;
  text: string;
  status: LessonStatus;
  created_at: string;
  answered_at: string | null;
}

export async function fetch_lessons(status: LessonStatus): Promise<Lesson[]> {
  return (await api(`/api/lessons?status=${status}`)).json();
}

/// Accept or reject a lesson (editor+); `text` rewords it.
export async function answer_lesson(id: number, decision: "accept" | "reject", text?: string): Promise<Lesson> {
  const res = await api(`/api/lessons/${id}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(text == null ? { decision } : { decision, text }),
  });
  return res.json();
}

export interface AutopilotSetting {
  enabled: boolean;
  max_per_day: number;
  /// Set while autopilot waits after failed runs; saving the setting ends it.
  paused_until?: string | null;
}

export async function fetch_autopilot(): Promise<AutopilotSetting> {
  return (await api("/api/settings/autopilot")).json();
}

/// Owner only.
export async function save_autopilot(setting: AutopilotSetting): Promise<AutopilotSetting> {
  const res = await api("/api/settings/autopilot", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ enabled: setting.enabled, max_per_day: setting.max_per_day }),
  });
  return res.json();
}

export type DotState = "off" | "idle" | "working" | "waiting";

/// The always-on helper bot (`/api/dot`).
export interface DotView {
  enabled: boolean;
  state: DotState;
  /// The saved choice; null = the default agent.
  agent: string | null;
  /// The agent it speaks as now.
  speaks_as: string | null;
  project_id: number | null;
  thread_id: number | null;
  max_per_day: number;
  runs_today: number;
  last: { id: number; text: string } | null;
}

export async function fetch_dot(): Promise<DotView> {
  return (await api("/api/dot", {}, true)).json();
}

/// The dot's chat (made again when it was deleted). Editor and up.
export async function open_dot_thread(): Promise<{ id: number; project_id: number | null }> {
  return (await api("/api/dot/thread", { method: "POST" })).json();
}

/// Owner only.
export async function save_dot(
  setting: Pick<DotView, "enabled" | "agent" | "project_id" | "max_per_day">,
): Promise<DotView> {
  const res = await api("/api/settings/dot", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(setting),
  });
  return res.json();
}

/// What driving the work loop again from a run's tape gave.
export interface TapeReplay {
  end: string;
  recorded: string;
  expected: string;
  passed: boolean;
  diverged: string | null;
  steps_used: number;
  steps_total: number;
  answer: string | null;
}

/// Replay the newest recorded run of a task; 404 when none was recorded.
export async function replay_task_tape(id: number): Promise<TapeReplay> {
  return (await api(`/api/tasks/${id}/tape/replay`, { method: "POST" })).json();
}

/// The newest tape of a task as a JSON string, ready to save as a bench case.
export async function fetch_task_tape(id: number): Promise<string> {
  const tape = await (await api(`/api/tasks/${id}/tape`)).json();
  return JSON.stringify(tape, null, 2);
}

/// A kind of scored task: its card runs again until a judge's score passes.
export interface LoopTypeDraft {
  name: string;
  criteria: string;
  pass_score: number;
  max_rounds: number;
  /// Agent that scores; null = the task's own agent.
  judge: string | null;
  refs: string[];
}

export interface LoopType extends LoopTypeDraft {
  id: number;
}

export interface LoopScore {
  id: number;
  round: number;
  score: number;
  pass_score: number;
  judge: string;
  feedback: string;
  created_at: string;
}

export interface TaskLoop {
  setting: { type: LoopType; refs: string[]; scored: number } | null;
  /// Newest first.
  scores: LoopScore[];
}

export async function fetch_loop_types(): Promise<LoopType[]> {
  return (await api("/api/loop-types")).json();
}

/// Creates the type, or changes it when `id` is given (editor+).
export async function save_loop_type(draft: LoopTypeDraft, id?: number): Promise<void> {
  await api(id == null ? "/api/loop-types" : `/api/loop-types/${id}`, {
    method: id == null ? "POST" : "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(draft),
  });
}

export async function delete_loop_type(id: number): Promise<void> {
  await api(`/api/loop-types/${id}`, { method: "DELETE" });
}

export async function fetch_task_loop(card_id: number): Promise<TaskLoop> {
  return (await api(`/api/tasks/${card_id}/loop`)).json();
}

/// Null takes the task out of its loop; saving starts its rounds over.
export async function save_task_loop(card_id: number, type_id: number | null, refs: string[]): Promise<TaskLoop> {
  const res = await api(`/api/tasks/${card_id}/loop`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ type_id, refs }),
  });
  return res.json();
}

/// One entry per line of a text box; empty lines dropped.
export function text_lines(text: string): string[] {
  return text.split("\n").map((l) => l.trim()).filter((l) => l !== "");
}
