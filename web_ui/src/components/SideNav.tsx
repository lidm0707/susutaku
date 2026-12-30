import { VoiceSwitch } from "../features/voice/VoiceSettings.js";
import { use_voice_events } from "../features/voice/use_voice.js";
import { useEffect, useState } from "react";
import { NavLink, useNavigate } from "react-router-dom";
import {
  Activity,
  Bot,
  CircleUserRound,
  Layers,
  KanbanSquare,
  CalendarClock,
  KeyRound,
  LogOut,
  Monitor,
  Settings,
  MessageSquareText,
  Paperclip,
  Repeat,
  Gauge,
  Folder,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  TrendingUp,
  Wallet,
} from "lucide-react";
import { use_workspaces } from "./WorkspaceContext.tsx";
import {
  change_password,
  clear_token,
  create_project,
  create_workspace,
  fetch_agent_logs,
  fetch_activity,
  get_token,
  logout,
  type ActivityEntry,
  type AgentLogs,
} from "../lib.js";
import { ActivityModal } from "./ActivityModal.tsx";
import { Modal, PromptModal } from "../ui/Overlay.js";
import { AgentInspect, MachinesModal } from "./MachinesModal.tsx";
import { SandboxMonitorOverlay, type SandboxMonitorTarget } from "./SandboxMonitor.tsx";

import { toast } from "../ui/Toast.js";
import { use_projects } from "./ProjectContext.tsx";
import QuotaBoard from "./QuotaBoard.tsx";
import ApprovalsInbox, { use_inbox } from "./ApprovalsInbox.tsx";

const ITEMS = [
  { to: "/task", title: "task", Icon: KanbanSquare },
  { to: "/routines", title: "routines", Icon: CalendarClock },
  { to: "/loops", title: "loops", Icon: Repeat },
  { to: "/approvals", title: "approvals", Icon: ShieldCheck },
  { to: "/agents", title: "agents", Icon: Bot },
  { to: "/experience", title: "experience", Icon: TrendingUp },
  { to: "/artifacts", title: "artifacts", Icon: Sparkles },
  { to: "/files", title: "files", Icon: Folder },
  { to: "/wallet", title: "wallet", Icon: Wallet },
  { to: "/settings", title: "settings", Icon: Settings },
];

const MIN_PASSWORD_LEN = 8;
const ACTIVITY_POLL_MS = 15000;
const ACTIVITY_SEEN_KEY = "susutaku_activity_seen_id";

function read_seen_activity_id(): number {
  return Number(localStorage.getItem(ACTIVITY_SEEN_KEY) ?? 0);
}

function latest_activity_id(entries: ActivityEntry[]): number {
  return entries.reduce((max, e) => Math.max(max, e.id), 0);
}

function AgentLogsModal({ agent, on_close }: { agent: string | null; on_close: () => void }) {
  const [logs, set_logs] = useState<AgentLogs | null>(null);
  const [error, set_error] = useState("");

  useEffect(() => {
    if (!agent) return;
    set_logs(null);
    set_error("");
    fetch_agent_logs(agent)
      .then(set_logs)
      .catch((err: unknown) => set_error(err instanceof Error ? err.message : String(err)));
  }, [agent]);

  return (
    <Modal open={agent != null} title={`logs — ${agent ?? ""}`} on_close={on_close} wide>
      {error && <p className="error">{error}</p>}
      {!error && !logs && <p className="empty">loading…</p>}
      {logs && agent != null && (
        <div className="agent-logs">
          <div className="agent-logs-meta">
            <span className="agent-logs-label">agent {logs.agent} on {logs.machine}</span>
            <code className="dock-agent-path" title={logs.work_tree}>{logs.work_tree}</code>
            <span className="agent-logs-label">{logs.runs} runs</span>
          </div>
          <AgentInspect agent={agent} />
          <p className="agent-logs-result">last result: {logs.last_result ?? "—"}</p>
          {logs.transcript.length === 0 ? (
            <p className="empty">no transcript yet</p>
          ) : (
            <pre className="agent-logs-pre">{logs.transcript.join("\n")}</pre>
          )}
        </div>
      )}
    </Modal>
  );
}


export default function SideNav({ on_chat, chat_open, shifted }: { on_chat: () => void; chat_open: boolean; shifted: boolean }) {
  const nav = useNavigate();
  const [scope_open, set_scope_open] = useState(false);
  const [profile_open, set_profile_open] = useState(false);
  const [pw_open, set_pw_open] = useState(false);
  const [machines_open, set_machines_open] = useState(false);
  const [monitor, set_monitor] = useState<SandboxMonitorTarget | null>(null);

  const [logs_agent, set_logs_agent] = useState<string | null>(null);
  const [activity_open, set_activity_open] = useState(false);
  const [quota_open, set_quota_open] = useState(false);
  const [inbox_open, set_inbox_open] = useState(false);
  const inbox = use_inbox();
  use_voice_events(inbox);
  const inbox_count = inbox.items.length + inbox.unread;
  const [latest_activity, set_latest_activity] = useState(0);
  const [seen_activity, set_seen_activity] = useState(read_seen_activity_id);
  const has_new_activity = latest_activity > seen_activity;

  useEffect(() => {
    if (!get_token()) return;
    const tick = () => {
      fetch_activity()
        .then((entries: ActivityEntry[]) => set_latest_activity(latest_activity_id(entries)))
        .catch(() => {});
    };
    tick();
    const timer = setInterval(tick, ACTIVITY_POLL_MS);
    return () => clearInterval(timer);
  }, []);

  if (!get_token()) return null;

  async function do_logout() {
    set_profile_open(false);
    await logout();
    nav("/", { replace: true });
  }

  function toggle_machines() {
    set_machines_open((v) => !v);
  }

  function toggle_activity() {
    set_activity_open((v) => !v);
    if (!activity_open && latest_activity > seen_activity) {
      set_seen_activity(latest_activity);
      localStorage.setItem(ACTIVITY_SEEN_KEY, String(latest_activity));
    }
  }

  return (
    <nav className={`dock-nav ${shifted ? "shifted" : ""}`} aria-label="main navigation">
      <div className="dock-out-left">
        <div className="dock-profile">
          <button
            className={`dock-profile-btn ${scope_open ? "open" : ""}`}
            onClick={() => set_scope_open((v) => !v)}
            aria-label="workspace & project"
            aria-haspopup="menu"
            aria-expanded={scope_open}
          >
            <Layers size={16} />
            <span className="dock-label">workspace &amp; project</span>
          </button>
          {scope_open && <ScopeMenu on_close={() => set_scope_open(false)} />}
        </div>
      </div>
      {ITEMS.map(({ to, title, Icon }) => (
        <NavLink
          key={to}
          to={to}
          aria-label={title}
          className={({ isActive }) => (isActive ? "active" : "")}
        >
          <Icon size={16} />
          <span className="dock-label">{title}</span>
        </NavLink>
      ))}
      <div className="dock-out">
        <NavLink
          to="/attachments"
          aria-label="attachments"
          className={({ isActive }) => `chat-dock-btn ${isActive ? "active" : ""}`}
        >
          <Paperclip size={16} />
          <span className="dock-label">attachments</span>
        </NavLink>
        <button
          type="button"
          className={`chat-dock-btn quota-dock-btn ${quota_open ? "open" : ""}`}
          onClick={() => set_quota_open((v) => !v)}
          aria-label="toggle quota board"
          aria-expanded={quota_open}
        >
          <Gauge size={16} />
          <span className="dock-label">quota board</span>
        </button>
        <button
          type="button"
          className={`chat-dock-btn inbox-dock-btn ${inbox.items.length > 0 ? "waiting" : inbox.unread > 0 ? "unread" : ""}`}
          onClick={() => set_inbox_open(true)}
          aria-label={`inbox, ${inbox.items.length} waiting, ${inbox.unread} finished`}
          aria-haspopup="dialog"
        >
          <ShieldAlert size={16} />
          <span className="dock-label">
            {inbox_count > 0 ? `inbox: ${inbox.items.length} waiting on you, ${inbox.unread} finished` : "inbox: nothing waiting on you"}
          </span>
          {inbox_count > 0 && <span className="inbox-count">{inbox_count}</span>}
        </button>
        <button
          type="button"
          className={`chat-dock-btn ${chat_open ? "active" : ""}`}
          onClick={on_chat}
          aria-label="toggle chat"
          aria-expanded={chat_open}
        >
          <MessageSquareText size={16} />
          <span className="dock-label">chat</span>
        </button>
      </div>
      <div className="dock-tools">
        <div className="dock-profile">
          <button
            className={`dock-profile-btn ${machines_open ? "open" : ""}`}
            onClick={toggle_machines}
            aria-label="runtime"
            aria-haspopup="dialog"
            aria-expanded={machines_open}
          >
            <Monitor size={16} />
            <span className="dock-label">runtime</span>
          </button>
        </div>

        <div className="dock-profile">
          <button
            className={`dock-profile-btn ${activity_open ? "open" : ""}`}
            onClick={toggle_activity}
            aria-label="activity"
            aria-haspopup="dialog"
            aria-expanded={activity_open}
          >
            <Activity size={16} />
            <span className="dock-label">activity</span>
            {has_new_activity && <span className="activity-alert-dot" aria-label="new activity" />}
          </button>
        </div>
        <div className="dock-profile">
          <button
            className={`dock-profile-btn ${profile_open ? "open" : ""}`}
            onClick={() => set_profile_open(true)}
            aria-label="profile"
            aria-haspopup="dialog"
            aria-expanded={profile_open}
          >
            <CircleUserRound size={16} />
            <span className="dock-label">profile</span>
          </button>
        </div>
      </div>
      <QuotaBoard open={quota_open} on_close={() => set_quota_open(false)} />
      <ProfileModal open={profile_open} on_close={() => set_profile_open(false)} on_logout={do_logout} on_change_password={() => { set_profile_open(false); set_pw_open(true); }} />
      <ChangePasswordModal open={pw_open} on_close={() => set_pw_open(false)} on_done={() => nav("/", { replace: true })} />
      <AgentLogsModal agent={logs_agent} on_close={() => set_logs_agent(null)} />
      <MachinesModal open={machines_open} on_close={() => set_machines_open(false)} on_monitor={set_monitor} />
      <SandboxMonitorOverlay target={monitor} on_close={() => set_monitor(null)} />

      <ActivityModal open={activity_open} on_close={() => set_activity_open(false)} />
      <ApprovalsInbox
        open={inbox_open}
        on_close={() => set_inbox_open(false)}
        inbox={inbox}
        navigate={(to) => nav(to)}
      />
    </nav>
  );
}

function ScopeMenu({ on_close }: { on_close: () => void }) {
  const { workspaces, ws_id, pick } = use_workspaces();
  const { projects, project_id, pick_project } = use_projects();
  const [creating, set_creating] = useState<null | "workspace" | "project">(null);

  async function submit_create(name: string) {
    if (!creating) return;
    try {
      if (creating === "workspace") {
        const res = await create_workspace(name);
        if (!res.ok) throw new Error(await res.text());
        toast(`workspace "${name}" created`, "success");
      } else if (ws_id != null) {
        const res = await create_project(ws_id, name);
        if (!res.ok) throw new Error(await res.text());
        toast(`project "${name}" created`, "success");
      }
    } catch (err: unknown) {
      toast(err instanceof Error ? err.message : String(err), "error");
    } finally {
      set_creating(null);
    }
  }

  return (
    <div className="dock-scope-menu" role="menu" aria-label="workspace and project">
      <section className="profile-scope" aria-label="workspace">
        <header className="profile-scope-head">
          <span className="agent-logs-label">workspace</span>
          <button
            className="dock-mini"
            onClick={() => set_creating("workspace")}
            title="new workspace"
            aria-label="new workspace"
          >+</button>
        </header>
        <select
          className="dock-scope-select"
          aria-label="workspaces"
          value={ws_id ?? ""}
          onChange={(e: React.ChangeEvent<HTMLSelectElement>) => {
            pick(Number(e.target.value));
            on_close();
          }}
        >
          {workspaces.length === 0 && <option value="">no workspaces</option>}
          {workspaces.map((w) => (
            <option key={w.id} value={w.id}>{w.name}</option>
          ))}
        </select>
      </section>
      <section className="profile-scope" aria-label="project">
        <header className="profile-scope-head">
          <span className="agent-logs-label">project</span>
          <button
            className="dock-mini"
            onClick={() => set_creating("project")}
            disabled={ws_id == null}
            title="new project"
            aria-label="new project"
          >+</button>
        </header>
        <select
          className="dock-scope-select"
          aria-label="projects"
          value={project_id ?? ""}
          disabled={ws_id == null}
          onChange={(e: React.ChangeEvent<HTMLSelectElement>) => {
            pick_project(Number(e.target.value));
            on_close();
          }}
        >
          {projects.length === 0 && <option value="">no projects</option>}
          {projects.map((p) => (
            <option key={p.id} value={p.id}>{p.name}</option>
          ))}
        </select>
      </section>
      <PromptModal
        open={creating != null}
        title={creating === "project" ? "new project" : "new workspace"}
        placeholder="name…"
        on_close={() => set_creating(null)}
        on_submit={(v: string) => submit_create(v)}
      />
    </div>
  );
}

function ProfileModal({
  open,
  on_close,
  on_logout,
  on_change_password,
}: {
  open: boolean;
  on_close: () => void;
  on_logout: () => void;
  on_change_password: () => void;
}) {
  return (
    <Modal open={open} title="profile" on_close={on_close}>
      <section className="profile-actions" aria-label="account actions">
        <VoiceSwitch />
        <button onClick={on_change_password}>
          <KeyRound size={14} /> change password
        </button>
        <button className="danger" onClick={on_logout}>
          <LogOut size={14} /> logout
        </button>
      </section>
    </Modal>
  );
}

function ChangePasswordModal({
  open,
  on_close,
  on_done,
}: {
  open: boolean;
  on_close: () => void;
  on_done: () => void;
}) {
  const [old_pw, set_old_pw] = useState("");
  const [new_pw, set_new_pw] = useState("");
  const [busy, set_busy] = useState(false);
  const [error, set_error] = useState("");

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    set_busy(true);
    set_error("");
    try {
      const res = await change_password(old_pw, new_pw);
      if (!res.ok) throw new Error(await res.text());
      toast("password changed — please login again", "success");
      on_close();
      clear_token();
      on_done();
    } catch (err: unknown) {
      set_error(err instanceof Error ? err.message : String(err));
    } finally {
      set_busy(false);
    }
  }

  return (
    <Modal open={open} title="change password" on_close={on_close}>
      <form className="modal-form" onSubmit={submit}>
        <input
          type="password"
          value={old_pw}
          onChange={(e: React.ChangeEvent<HTMLInputElement>) => set_old_pw(e.target.value)}
          placeholder="current password"
          autoComplete="current-password"
        />
        <input
          type="password"
          value={new_pw}
          onChange={(e: React.ChangeEvent<HTMLInputElement>) => set_new_pw(e.target.value)}
          placeholder={`new password (min ${MIN_PASSWORD_LEN} chars)`}
          autoComplete="new-password"
        />
        {error && <p className="error">{error}</p>}
        <button type="submit" disabled={busy || !old_pw || new_pw.length < MIN_PASSWORD_LEN}>
          change password
        </button>
      </form>
    </Modal>
  );
}
