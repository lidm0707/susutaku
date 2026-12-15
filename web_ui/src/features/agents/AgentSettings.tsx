import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  Bot,
  ChevronDown,
  Cpu,
  FileText,
  Play,
  Plus,
  Save,
  ShieldCheck,
  Variable,
  Sparkles,
  Terminal,
  Trash2,
} from "lucide-react";
import {
  API_BASE,
  authed_fetch,
  attach_agent_skill,
  chat_codex,
  chat_zai,
  clear_token,
  create_agent,
  create_skill,
  detach_agent_skill,
  fetch_agent_skills,
  fetch_agents,
  fetch_codex_models,
  fetch_providers,
  parse_model_ref,
  type ProviderInfo,
  fetch_models,
  fetch_skills,
  fetch_system_prompt,
  pretty_name,
  remove_agent,
  remove_skill,
  select_model,
  render_prompt,
  save_system_prompt,
  update_agent,
  update_skill,
  type Agent,
  type AgentPermissions,
  type PermissionVerdict,
  type RuleError,
  check_permissions,
  type ChatReply,
  type ModelInfo,
  type RenderedPrompt,
  type Skill,
} from "../../lib.js";
import { Button, Field, Select, TextArea, TextInput } from "../../ui/controls.js";
import { Modal, PromptModal, SlideOver } from "../../ui/Overlay.js";
import { AgentEnvEditor } from "./AgentEnv.js";

const CUSTOM = "__custom__";

const OUTPUT_TEMPLATES: Record<string, string> = {
  text: "plain text, concise paragraphs",
  markdown: "## Summary\n\n- point one\n- point two",
  json: '{\n  "key": "value"\n}',
  table: "| column | column |\n|--------|--------|\n| cell   | cell   |",
  code: "```lang\n// code only, no prose\n```",
  list: "1. first\n2. second\n3. third",
};

const OUTPUT_TYPES = Object.keys(OUTPUT_TEMPLATES);

const TOOL_NAMES = [
  "search",
  "fetch",
  "shell",
  "board",
  "card",
  "routine",
  "coding",
  "mcp",
  "memory",
] as const;

const EMPTY = {
  name: "",
  model: "",
  persona: "",
  prompt: "",
  output: "",
  allowed_tools: [] as string[],
  receive_images: true,
  thinking: "off",
  ctx_limit: 128000 as number,
  ctx_policy: "compact",
  perm_mode: "default",
  perm_allow: "",
  perm_ask: "",
  perm_deny: "",
};

const PERMISSION_MODES = ["default", "acceptEdits", "plan", "bypassPermissions"] as const;
const PERMISSION_MODE_LABELS: Record<(typeof PERMISSION_MODES)[number], string> = {
  default: "default — read-only tools run, the rest need approval",
  acceptEdits: "accept edits — file writes run too",
  plan: "plan — read-only tools only",
  bypassPermissions: "bypass — run everything not denied (owner only)",
};

const PERM_RULE_ROWS = 2;
const PERM_LIST_LABELS = {
  allow: "allow — runs without asking",
  ask: "ask — waits for your approval",
  deny: "deny — never runs (wins over allow)",
} as const;

/// Starting points so a new agent never begins from blank boxes.
const PERMISSION_PRESETS: {
  name: string;
  hint: string;
  mode: AgentPermissions["mode"];
  allow: string[];
  ask: string[];
  deny: string[];
}[] = [
  {
    name: "read-only",
    hint: "search and read the board; nothing else",
    mode: "plan",
    allow: ["Search", "Board"],
    ask: [],
    deny: [],
  },
  {
    name: "researcher",
    hint: "search, read pages, manage cards; no shell or file writes",
    mode: "default",
    allow: ["Search", "Board", "Fetch", "Card", "Routine"],
    ask: [],
    deny: ["Shell", "Coding"],
  },
  {
    name: "coder",
    hint: "edit files, build/test, install deps; asks before pushing",
    mode: "acceptEdits",
    allow: ["Search", "Board", "Shell(cargo *)", "Shell(npm *)", "Shell(git status*)", "Shell(git diff*)", "Network"],
    ask: ["Shell(git push*)"],
    deny: ["Shell(rm -rf *)", "Coding(*.env)"],
  },
  {
    // For an agent holding a GH_TOKEN env var (docs/github-agent.md): git and
    // gh run without asking, online. Deny keeps out what cannot be undone
    // (forced pushes, repo deletion) and anything that would print the token.
    name: "github",
    hint: "full git + gh + browser on the agent's own GitHub account, online, no asks; force-push, repo delete and printing the token are denied",
    mode: "acceptEdits",
    allow: ["Search", "Board", "Fetch", "Shell(git *)", "Shell(gh *)", "Shell(browser *)", "Shell(node *)", "Shell(cargo *)", "Shell(npm *)", "Network"],
    ask: [],
    deny: [
      "Shell(git push*--force*)",
      "Shell(git push* -f*)",
      "Shell(git push* +*)",
      "Shell(gh repo delete*)",
      "Shell(gh auth token*)",
      "Shell(gh auth status*--show-token*)",
      "Shell(gh auth status* -t*)",
      "Shell(*GH_TOKEN*)",
      "Shell(*GITHUB_TOKEN*)",
      "Shell(printenv*)",
      "Shell(env)",
      "Shell(rm -rf /*)",
      "Shell(rm -rf ~*)",
      "Coding(*.env)",
    ],
  },
  {
    // Bypass mode never applies to unattended card runs, so "run without
    // asking" is spelled out as allow rules; deny (which always wins) keeps
    // system-level commands out.
    name: "yolo",
    hint: "runs everything without asking, even in unattended card runs; system commands (sudo, chmod, shutdown…) are denied",
    mode: "acceptEdits",
    allow: ["Search", "Board", "Fetch", "Shell", "Coding", "Card", "Routine", "Agent", "Network", "Mcp", "Memory", "MemoryShare"],
    ask: [],
    deny: [
      "Shell(sudo *)",
      "Shell(su *)",
      "Shell(doas *)",
      "Shell(rm -rf /*)",
      "Shell(rm -rf ~*)",
      "Shell(chmod *)",
      "Shell(chown *)",
      "Shell(mkfs*)",
      "Shell(dd *)",
      "Shell(shutdown*)",
      "Shell(reboot*)",
      "Shell(kill -9 1*)",
      "Shell(systemctl *)",
      "Shell(mount *)",
      "Shell(umount *)",
      "Coding(*.env)",
    ],
  },
];

/// Tools the "test a command" box can try.
const PROBE_TOOLS = ["Shell", "Fetch", "Coding", "Search", "Board", "Card", "Routine", "Agent", "Network", "Mcp", "Memory", "MemoryShare"] as const;
const PROBE_PLACEHOLDER: Record<(typeof PROBE_TOOLS)[number], string> = {
  Shell: "cargo test --all",
  Fetch: "https://docs.rs/serde",
  Coding: "src/main.rs",
  Search: "rust async runtime",
  Board: "BOARD_LIST",
  Card: "CARD_RUN",
  Routine: "ROUTINE_CREATE",
  Agent: "builder",
  Network: "(no input)",
  Mcp: "gmail:send_email",
  Memory: "todo",
  MemoryShare: "build-steps",
};
/// Wait this long after typing before validating the rules.
const PERM_CHECK_DEBOUNCE_MS = 300;

/// One rule per line in the form; empty lines dropped.
function rule_lines(text: string): string[] {
  return text
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l !== "");
}

const THINKING_LEVELS = ["off", "low", "medium", "high"] as const;

const CTX_POLICIES = ["compact", "warn", "new_thread", "keep_going"] as const;
const CTX_POLICY_LABELS: Record<(typeof CTX_POLICIES)[number], string> = {
  compact: "full: compact",
  warn: "full: block",
  new_thread: "full: new thread",
  keep_going: "full: keep going",
};

type Fields = typeof EMPTY;

export default function AgentSettings() {
  const nav = useNavigate();
  const [agents, setAgents] = useState<Agent[]>([]);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [codexModels, setCodexModels] = useState<{ id: string; label: string }[]>([]);
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [selected, setSelected] = useState<number | "new" | null>(null);
  const [fields, setFields] = useState<Fields>(EMPTY);
  const [permErrors, setPermErrors] = useState<RuleError[]>([]);
  const [probeTool, setProbeTool] = useState<(typeof PROBE_TOOLS)[number]>("Shell");
  const [probeSubject, setProbeSubject] = useState("");
  const [probeVerdict, setProbeVerdict] = useState<PermissionVerdict | null>(null);

  function perm_doc(): AgentPermissions {
    return {
      mode: fields.perm_mode as AgentPermissions["mode"],
      allow: rule_lines(fields.perm_allow),
      ask: rule_lines(fields.perm_ask),
      deny: rule_lines(fields.perm_deny),
    };
  }

  // Live validation: the backend parses the rules (one source of truth) and
  // reports every bad line, shown right under its box.
  useEffect(() => {
    setProbeVerdict(null);
    const t = window.setTimeout(() => {
      check_permissions(perm_doc())
        .then((r) => setPermErrors(r.errors))
        .catch(() => setPermErrors([]));
    }, PERM_CHECK_DEBOUNCE_MS);
    return () => window.clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fields.perm_mode, fields.perm_allow, fields.perm_ask, fields.perm_deny]);

  async function test_probe() {
    const r = await check_permissions(perm_doc(), { tool: probeTool, subject: probeSubject }).catch(() => null);
    setProbeVerdict(r?.verdict ?? null);
    if (r) setPermErrors(r.errors);
  }

  function apply_preset(p: (typeof PERMISSION_PRESETS)[number]) {
    setFields({
      ...fields,
      perm_mode: p.mode,
      perm_allow: p.allow.join("\n"),
      perm_ask: p.ask.join("\n"),
      perm_deny: p.deny.join("\n"),
    });
  }
  const [, setError] = useState("");
  const [status, setStatus] = useState("");
  const [message, setMessage] = useState("");
  const [reply, setReply] = useState<ChatReply | null>(null);
  const [preview, setPreview] = useState<RenderedPrompt | null>(null);
  const [testError, setTestError] = useState("");
  const [busy, setBusy] = useState(false);
  const [sysPrompt, setSysPrompt] = useState("");
  const [sysStatus, setSysStatus] = useState("");
  const [sysOpen, setSysOpen] = useState(false);
  const [newOpen, setNewOpen] = useState(false);
  const [skills, setSkills] = useState<Skill[]>([]);
  const [agentSkills, setAgentSkills] = useState<Skill[]>([]);
  const [skillEdit, setSkillEdit] = useState<Skill | null>(null);
  const [skillsOpen, setSkillsOpen] = useState(false);
  const [skillNewOpen, setSkillNewOpen] = useState(false);

  function load_skills() {
    fetch_skills()
      .then(setSkills)
      .catch(() => setSkills([]));
  }

  function load_agent_skills(id: number) {
    fetch_agent_skills(id)
      .then(setAgentSkills)
      .catch(() => setAgentSkills([]));
  }

  useEffect(() => {
    load_skills();
  }, []);

  useEffect(() => {
    Promise.all([fetch_agents(), fetch_models().catch(() => [])])
      .then(([a, m]) => {
        setAgents(a);
        setModels(m);
      })
      .catch((err: unknown) => handle(err));
    fetch_codex_models()
      .then((list) =>
        setCodexModels([...new Map(list.map((m) => [m.id, m])).values()])
      )
      .catch(() => setCodexModels([]));
    fetch_providers()
      .then(setProviders)
      .catch(() => setProviders([]));
    fetch_system_prompt()
      .then(setSysPrompt)
      .catch(() => setSysPrompt(""));
  }, []);

  async function handle(err: unknown) {
    if (err instanceof Object && "status" in err && (err as { status?: number }).status === 401) {
      clear_token();
      nav("/");
      return;
    }
    setError(err instanceof Error ? err.message : String(err));
  }

  function set(k: keyof Fields, v: string | boolean | string[] | number) {
    setFields({ ...fields, [k]: v });
  }

  function pick_model(v: string) {
    if (v === CUSTOM) {
      set("model", "");
    } else {
      set("model", v);
    }
  }

  function pick_output_type(v: string) {
    set("output", OUTPUT_TEMPLATES[v] ?? "");
  }

  function output_type(): string {
    for (const t of OUTPUT_TYPES) {
      if (OUTPUT_TEMPLATES[t] === fields.output) return t;
    }
    return "custom";
  }

  function prompt_sections() {
    const skill_body = agentSkills
      .map((s) => s.body.trim())
      .filter(Boolean)
      .join("\n\n");
    const instructions = [fields.persona, fields.prompt, skill_body]
      .filter((s) => s.trim())
      .join("\n\n");
    return [
      { role: "system", body: sysPrompt },
      { role: "instructions", body: instructions },
      { role: "context", body: fields.output },
    ].filter((s) => s.body.trim());
  }

  async function save_sys(e: React.FormEvent) {
    e.preventDefault();
    setSysStatus("");
    try {
      setSysPrompt(await save_system_prompt(sysPrompt));
      setSysStatus("saved");
    } catch (err: unknown) {
      handle(err);
    }
  }

  async function preview_prompt() {
    setTestError("");
    setPreview(null);
    try {
      setPreview(await render_prompt(prompt_sections()));
    } catch (err: unknown) {
      setTestError(err instanceof Error ? err.message : String(err));
    }
  }

  async function test() {
    setTestError("");
    setReply(null);
    setBusy(true);
    try {
      const ref = parse_model_ref(fields.model);
      const local = ref ? undefined : models.find((m) => m.name === fields.model);
      if (ref?.provider === "zai") {
        setReply(await chat_zai(message, ref.model, prompt_sections()));
      } else if (ref) {
        // local / Claude / Codex: one harness turn on exactly this model
        const res = await authed_fetch(`${API_BASE}/api/chat`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ message, model: fields.model }),
        });
        setReply(await res.json());
      } else if (codexModels.some((m) => m.id === fields.model)) {
        setReply(await chat_codex(message, fields.model));
      } else if (local) {
        if (!local.selected) await select_model(fields.model);
        const res = await authed_fetch(`${API_BASE}/api/chat`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ message }),
        });
        setReply(await res.json());
      } else {
        setReply(await chat_zai(message, fields.model, prompt_sections()));
      }
    } catch (err: unknown) {
      setTestError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  const model_selected = providers.some((p) => p.models.some((m) => m.value === fields.model));

  function pick(a: Agent) {
    setError("");
    setStatus("");
    setSysOpen(false);
    setSkillEdit(null);
    setSelected(a.id);
    setFields({
      name: a.name || "",
      model: a.model || "",
      persona: a.persona || "",
      prompt: a.prompt || "",
      output: a.output || "",
      allowed_tools: a.allowed_tools ?? [],
      receive_images: a.receive_images !== false,
      thinking: a.thinking || "off",
      ctx_limit: a.ctx_limit ?? 128000,
      ctx_policy: a.ctx_policy || "compact",
      perm_mode: a.permissions?.mode || "default",
      perm_allow: (a.permissions?.allow ?? []).join("\n"),
      perm_ask: (a.permissions?.ask ?? []).join("\n"),
      perm_deny: (a.permissions?.deny ?? []).join("\n"),
    });
    if (typeof a.id === "number") load_agent_skills(a.id);
    else setAgentSkills([]);
  }

  function start_new(name: string) {
    setError("");
    setStatus("");
    setSysOpen(false);
    setSkillEdit(null);
    setSelected("new");
    setAgentSkills([]);
    setFields({ ...EMPTY, name });
  }

  async function attach_skill(skill_id: number) {
    if (typeof selected !== "number") return;
    try {
      await attach_agent_skill(selected, skill_id);
      load_agent_skills(selected);
    } catch (err) {
      handle(err);
    }
  }

  async function detach_skill(skill_id: number) {
    if (typeof selected !== "number") return;
    try {
      await detach_agent_skill(selected, skill_id);
      load_agent_skills(selected);
    } catch (err) {
      handle(err);
    }
  }

  async function new_skill(name: string) {
    try {
      await create_skill(name.trim(), "");
      load_skills();
    } catch (err) {
      handle(err);
    }
  }

  async function del_skill(id: number) {
    try {
      await remove_skill(id);
      setAgentSkills((cur) => cur.filter((s) => s.id !== id));
      setSkillEdit(null);
      load_skills();
    } catch (err) {
      handle(err);
    }
  }

  async function save_skill(e: React.FormEvent) {
    e.preventDefault();
    if (!skillEdit) return;
    try {
      await update_skill(skillEdit.id, skillEdit.name, skillEdit.body);
      load_skills();
      if (typeof selected === "number") load_agent_skills(selected);
    } catch (err) {
      handle(err);
    }
  }

  async function save(e: React.FormEvent) {
    e.preventDefault();
    setStatus("");
    const payload = {
      name: fields.name.trim(),
      model: fields.model.trim(),
      persona: fields.persona,
      prompt: fields.prompt,
      output: fields.output,
      allowed_tools: fields.allowed_tools,
      receive_images: fields.receive_images,
      thinking: fields.thinking,
      ctx_limit: fields.ctx_limit,
      ctx_policy: fields.ctx_policy,
      permissions: perm_doc(),
    };
    setError("");
    try {
      let row: Agent;
      if (selected === "new") {
        row = await create_agent(payload);
      } else {
        await update_agent(selected as number, payload);
        row = { ...payload, id: selected as number };
      }
      setSelected(row.id);
      setStatus("saved");
      await load_agents();
    } catch (err) {
      handle(err);
    }
  }

  async function load_agents() {
    try {
      setAgents(await fetch_agents());
    } catch (err) {
      handle(err);
    }
  }

  async function del() {
    if (selected == null || selected === "new") return;
    setError("");
    try {
      await remove_agent(selected);
      setFields(EMPTY);
      setSelected(null);
      await load_agents();
    } catch (err) {
      handle(err);
    }
  }

  const editing = selected != null;

  return (
    <main className="chat task-page agents-page">
      <header>
        <h1>agents</h1>
        <span className="sub">{agents.length} saved</span>
      </header>
      <div className="agents-layout">
        <aside className="agents-side">
          <Button variant="ghost" className="agents-new" onClick={() => setNewOpen(true)}>
            <Plus size={14} /> new agent
          </Button>
          <div className="agents-list">
            <button
              className={sysOpen ? "agent-item active" : "agent-item"}
              onClick={() => {
                setSysOpen(!sysOpen);
                setSelected(null);
              }}
            >
              <Sparkles size={14} />
              <span className="agent-item-name">system prompt</span>
              {!sysPrompt.trim() && <span className="agent-item-model">empty</span>}
            </button>
            <button
              className={skillsOpen ? "agent-item active" : "agent-item"}
              onClick={() => {
                setSkillsOpen(true);
                setSelected(null);
                setSysOpen(false);
              }}
            >
              <Sparkles size={14} />
              <span className="agent-item-name">skills</span>
              <span className="agent-item-model">{skills.length}</span>
            </button>
            {agents.length === 0 && <span className="agents-empty">no agents yet</span>}
            {agents.map((a) => (
              <button
                key={a.id}
                className={selected === a.id ? "agent-item active" : "agent-item"}
                onClick={() => pick(a)}
              >
                <Bot size={14} />
                <span className="agent-item-name">{a.name}</span>
                {a.model && <span className="agent-item-model">{pretty_name(a.model)}</span>}
              </button>
            ))}
          </div>
        </aside>
        {sysOpen ? (
          <form className="agent-editor" onSubmit={save_sys}>
            <Field label="global system prompt" icon={<Sparkles size={12} />}>
              <TextArea
                className="agent-prompt"
                value={sysPrompt}
                onChange={(e) => {
                  setSysPrompt(e.target.value);
                  setSysStatus("");
                }}
                rows={16}
                spellCheck={false}
                placeholder="global system prompt for the whole system…"
              />
            </Field>
            <footer className="agent-editor-foot">
              <Button variant="primary" type="submit">
                <Save size={14} /> save
              </Button>
              {sysStatus && <span className="saved-mark">{sysStatus}</span>}
            </footer>
          </form>
        ) : editing ? (
          <form className="agent-editor" onSubmit={save}>
            <div className="agent-editor-row">
              <Field label="name" icon={<Bot size={12} />}>
                <TextInput
                  value={fields.name}
                  onChange={(e) => set("name", e.target.value)}
                  placeholder="agent name (e.g. qwen-agent)"
                />
              </Field>
              <Field label="model" icon={<Cpu size={12} />}>
                <div className="select-wrap">
                  <Select
                    value={model_selected ? fields.model : CUSTOM}
                    onChange={(e) => pick_model(e.target.value)}
                  >
                    {!model_selected && fields.model !== "" && (
                      <option value={fields.model}>
                        {parse_model_ref(fields.model) ? fields.model : `${fields.model} (legacy — pick a provider)`}
                      </option>
                    )}
                    {providers.map((p) => (
                      <optgroup key={p.id} label={p.ready ? p.label : `${p.label} — ${p.status}`}>
                        {p.models.length === 0 && (
                          <option value="" disabled>
                            {p.status}
                          </option>
                        )}
                        {p.models.map((m) => (
                          <option key={m.value} value={m.value}>
                            {m.name}
                          </option>
                        ))}
                      </optgroup>
                    ))}
                    <option value={CUSTOM}>custom…</option>
                  </Select>
                  <ChevronDown size={13} className="select-arrow" />
                </div>
                {!model_selected && (
                  <TextInput
                    value={fields.model}
                    onChange={(e) => set("model", e.target.value)}
                    placeholder="provider:model, e.g. local:qwen3-8b · claude:sonnet"
                  />
                )}
              </Field>
            </div>
            <Field label="persona" icon={<Sparkles size={12} />}>
              <TextArea
                value={fields.persona}
                onChange={(e) => set("persona", e.target.value)}
                rows={3}
                spellCheck={false}
                placeholder="who the agent is / tone…"
              />
            </Field>
            <Field label="instruction" icon={<Terminal size={12} />}>
              <TextArea
                className="agent-prompt"
                value={fields.prompt}
                onChange={(e) => set("prompt", e.target.value)}
                rows={8}
                spellCheck={false}
                placeholder="instruction: what the agent must do…"
              />
            </Field>
            <Field label="output" icon={<Sparkles size={12} />}>
              <div className="select-wrap">
                <Select
                  value={output_type()}
                  onChange={(e) => pick_output_type(e.target.value)}
                  aria-label="output type"
                >
                  {OUTPUT_TYPES.map((t) => (
                    <option key={t} value={t}>{t}</option>
                  ))}
                  <option value="custom">custom</option>
                </Select>
                <ChevronDown size={13} className="select-arrow" />
              </div>
              <TextArea
                value={fields.output}
                onChange={(e) => set("output", e.target.value)}
                rows={3}
                spellCheck={false}
                placeholder="what the output should look like…"
              />
            </Field>
            <Field label="tools" icon={<Terminal size={12} />}>
              <div role="group" aria-label="allowed tools" className="agent-tool-list">
                {TOOL_NAMES.map((t) => (
                  <label key={t} className="agent-tool-toggle">
                    <input
                      type="checkbox"
                      checked={fields.allowed_tools.includes(t)}
                      onChange={(e) =>
                        set(
                          "allowed_tools",
                          e.target.checked
                            ? [...fields.allowed_tools, t]
                            : fields.allowed_tools.filter((x) => x !== t),
                        )
                      }
                    />
                    {" "}{t}
                  </label>
                ))}
              </div>
              <p className="agent-tool-hint">none checked = all tools allowed</p>
            </Field>
            {typeof selected === "number" && (
              <Field label="environment" icon={<Variable size={12} />}>
                <AgentEnvEditor agentId={selected} />
              </Field>
            )}
            <Field label="permissions" icon={<ShieldCheck size={12} />}>
              <div className="perm-presets" role="group" aria-label="permission presets">
                <span>start from</span>
                {PERMISSION_PRESETS.map((p) => (
                  <button key={p.name} type="button" title={p.hint} onClick={() => apply_preset(p)}>
                    {p.name}
                  </button>
                ))}
              </div>
              <div className="select-wrap">
                <Select
                  aria-label="permission mode"
                  value={fields.perm_mode}
                  onChange={(e) => set("perm_mode", e.target.value)}
                >
                  {PERMISSION_MODES.map((m) => (
                    <option key={m} value={m}>
                      {PERMISSION_MODE_LABELS[m]}
                    </option>
                  ))}
                </Select>
              </div>
              {(["allow", "ask", "deny"] as const).map((kind) => (
                <label key={kind} className="agent-perm-label">
                  {PERM_LIST_LABELS[kind]}
                  <TextArea
                    aria-label={`${kind} rules`}
                    className="agent-perm-rules"
                    value={fields[`perm_${kind}`]}
                    onChange={(e) => set(`perm_${kind}`, e.target.value)}
                    rows={Math.max(PERM_RULE_ROWS, fields[`perm_${kind}`].split("\n").length)}
                    spellCheck={false}
                    placeholder="one rule per line, e.g. Shell(cargo test*) · Fetch(domain:github.com)"
                    aria-invalid={permErrors.some((e) => e.list === kind)}
                  />
                  {permErrors
                    .filter((e) => e.list === kind)
                    .map((e) => (
                      <span key={e.index} className="perm-error" role="alert">
                        {e.message}
                      </span>
                    ))}
                </label>
              ))}
              <div className="perm-probe" role="group" aria-label="check a call">
                <span>check a call</span>
                <Select
                  aria-label="tool to test"
                  value={probeTool}
                  onChange={(e) => {
                    setProbeTool(e.target.value as (typeof PROBE_TOOLS)[number]);
                    setProbeVerdict(null);
                  }}
                >
                  {PROBE_TOOLS.map((t) => (
                    <option key={t} value={t}>
                      {t}
                    </option>
                  ))}
                </Select>
                <TextInput
                  aria-label="call to test"
                  value={probeSubject}
                  onChange={(e) => {
                    setProbeSubject(e.target.value);
                    setProbeVerdict(null);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      void test_probe();
                    }
                  }}
                  placeholder={PROBE_PLACEHOLDER[probeTool]}
                />
                <button type="button" onClick={() => void test_probe()} disabled={permErrors.length > 0}>
                  check
                </button>
              </div>
              {probeVerdict && (
                <p className={`perm-verdict perm-${probeVerdict.decision}`} role="status">
                  <strong>{probeVerdict.decision}</strong> — {probeVerdict.why}
                </p>
              )}
              <p className="agent-tool-hint">
                deny wins, then ask, then allow; unmatched calls follow the mode. Scheduled runs never bypass.
                Add <code>Network</code> to allow to give sandbox card runs internet access (off otherwise).
              </p>
            </Field>
            <Field label="images" icon={<Sparkles size={12} />}>
              <div className="agent-tool-list">
                <label className="agent-tool-toggle">
                  <input
                    type="checkbox"
                    checked={fields.receive_images}
                    onChange={(e) => set("receive_images", e.target.checked)}
                  />
                  receive images (screenshots)
                </label>
              </div>
            </Field>
            <Field label="thinking" icon={<Sparkles size={12} />}>
              <div className="select-wrap">
                <Select
                  value={fields.thinking}
                  onChange={(e) => set("thinking", e.target.value)}
                  aria-label="thinking level"
                >
                  {THINKING_LEVELS.map((l) => (
                    <option key={l} value={l}>{l}</option>
                  ))}
                </Select>
                <ChevronDown size={13} className="select-arrow" />
              </div>
              <p className="agent-tool-hint">reasoning depth for every reply by this agent</p>
            </Field>
            <Field label="context window" icon={<Sparkles size={12} />}>
              <div className="ctx-fields">
                <input
                  type="number"
                  min={1}
                  value={fields.ctx_limit}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    if (Number.isFinite(v) && v > 0) set("ctx_limit", v);
                  }}
                  aria-label="context window limit (tokens)"
                />
                <Select
                  value={fields.ctx_policy}
                  onChange={(e) => set("ctx_policy", e.target.value)}
                  aria-label="context-full policy"
                >
                  {CTX_POLICIES.map((p) => (
                    <option key={p} value={p}>{CTX_POLICY_LABELS[p]}</option>
                  ))}
                </Select>
              </div>
              <p className="agent-tool-hint">token budget for chat threads and what happens when it fills</p>
            </Field>
            <Field label="skills" icon={<Sparkles size={12} />}>
              {typeof selected === "number" && (
                <>
                  <div className="agent-skill-list">
                    {agentSkills.length === 0 && <span className="agents-empty">no skills attached</span>}
                    {agentSkills.map((s) => (
                      <span key={s.id} className="agent-skill-chip">
                        {s.name}
                        <button
                          type="button"
                          onClick={() => detach_skill(s.id)}
                          title="detach skill"
                        >
                          <Trash2 size={11} />
                        </button>
                      </span>
                    ))}
                  </div>
                  <div className="select-wrap">
                    <Select
                      value=""
                      onChange={(e) => {
                        const id = Number(e.target.value);
                        if (id) attach_skill(id);
                      }}
                      aria-label="attach skill"
                    >
                      <option value="">attach skill…</option>
                      {skills
                        .filter((s) => !agentSkills.some((a) => a.id === s.id))
                        .map((s) => (
                          <option key={s.id} value={s.id}>{s.name}</option>
                        ))}
                    </Select>
                    <ChevronDown size={13} className="select-arrow" />
                  </div>
                </>
              )}
              {typeof selected !== "number" && (
                <span className="agents-empty">save the agent first, then attach skills</span>
              )}
            </Field>
            <div className="prompt-section">
              <TextArea
                value={message}
                onChange={(e) => setMessage(e.target.value)}
                placeholder="test message…"
                rows={3}
              />
              {testError && <p className="error">{testError}</p>}
              {preview && <pre className="prompt-preview">{preview.rendered}</pre>}
              {reply && <pre className="prompt-preview">{reply.reply}</pre>}
              <div className="prompt-section-head">
                <Button variant="ghost" type="button" onClick={preview_prompt}>
                  <FileText size={14} /> render
                </Button>
                <Button
                  variant="primary"
                  type="button"
                  onClick={test}
                  disabled={busy || !message.trim()}
                >
                  <Play size={14} /> {busy ? "…" : "test"}
                </Button>
              </div>
            </div>
            <footer className="agent-editor-foot">
              <Button variant="primary" type="submit" disabled={!fields.name.trim()}>
                <Save size={14} /> save agent
              </Button>
              {selected !== "new" && (
                <Button variant="danger" type="button" onClick={del} title="delete agent">
                  <Trash2 size={14} /> delete
                </Button>
              )}
              {status && <span className="saved-mark">{status}</span>}
            </footer>
          </form>
        ) : (
          <div className="agent-editor agent-editor-empty">
            <Bot size={28} />
            <p>select an agent on the left,<br />or create a new one.</p>
            <Button variant="ghost" onClick={() => setNewOpen(true)}><Plus size={14} /> new agent</Button>
          </div>
        )}
      </div>
      <SlideOver open={skillsOpen} title="skills" on_close={() => setSkillsOpen(false)}>
        <div className="skills-manager">
          <Button
            variant="ghost"
            type="button"
            onClick={() => setSkillNewOpen(true)}
          >
            <Plus size={14} /> new skill
          </Button>
          <ul className="skills-manager-list">
            {skills.length === 0 && <li className="agents-empty">no skills yet</li>}
            {skills.map((s) => (
              <li key={s.id}>
                <button
                  type="button"
                  className="skills-manager-item"
                  onClick={() => setSkillEdit(s)}
                >
                  <Terminal size={13} />
                  <span>{s.name}</span>
                  {!s.body.trim() && <span className="agent-item-model">empty</span>}
                </button>
              </li>
            ))}
          </ul>
        </div>
      </SlideOver>
      <Modal
        open={skillEdit != null}
        title={`skill: ${skillEdit?.name ?? ""}`}
        on_close={() => setSkillEdit(null)}
      >
        {skillEdit && (
          <form
            className="modal-form"
            onSubmit={(e) => {
              e.preventDefault();
              save_skill(e);
            }}
          >
            <TextArea
              className="agent-prompt"
              value={skillEdit.body}
              onChange={(e) => setSkillEdit({ ...skillEdit, body: e.target.value })}
              rows={12}
              spellCheck={false}
              placeholder="skill instructions injected into the agent prompt…"
            />
            <footer className="agent-editor-foot">
              <Button variant="primary" type="submit">
                <Save size={14} /> save
              </Button>
              <Button
                variant="danger"
                type="button"
                onClick={() => {
                  del_skill(skillEdit.id);
                  setSkillEdit(null);
                }}
              >
                <Trash2 size={14} /> delete
              </Button>
            </footer>
          </form>
        )}
      </Modal>
      <PromptModal
        open={newOpen}
        title="new agent"
        placeholder="name…"
        on_close={() => setNewOpen(false)}
        on_submit={(v) => {
          setNewOpen(false);
          start_new(v);
        }}
      />
      <PromptModal
        open={skillNewOpen}
        title="new skill"
        placeholder="skill name…"
        on_close={() => setSkillNewOpen(false)}
        on_submit={(v) => {
          setSkillNewOpen(false);
          new_skill(v);
        }}
      />
    </main>
  );
}
