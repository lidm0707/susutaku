import { useCallback, useEffect, useState, type FormEvent } from "react";
import { Link } from "react-router-dom";
import { Check, Download, Play, X } from "lucide-react";
import {
  PARAM_CARD,
  PARAM_PROJECT,
  answer_lesson,
  apply_suggested_rule,
  connect_events,
  fetch_autopilot,
  fetch_experience,
  fetch_lessons,
  fetch_next_cards,
  fetch_suggestions,
  fetch_task_tape,
  replay_task_tape,
  save_autopilot,
  type AgentExperience,
  type BoardEvent,
  type AutopilotSetting,
  type ExperienceSuggestions,
  type Lesson,
  type LessonStatus,
  type NextCard,
  type TapeReplay,
} from "../lib.js";
import { toast } from "../ui/Toast.js";

const DAY_CHOICES = [7, 30, 90] as const;
const LESSON_VIEWS: LessonStatus[] = ["proposed", "accepted", "rejected"];
const NO_SUGGESTIONS: ExperienceSuggestions = { models: [], rules: [] };
/// A pull this small is left out of a card's "why" line.
const PULL_SHOWN_FROM = 0.05;
/// A live run sends card events in bursts: one load per burst.
const REFRESH_WAIT_MS = 1500;

/// Load now, then after board events of `kind` (and after a reconnect): at
/// most one load per `REFRESH_WAIT_MS`, however many events arrive.
function use_refresh_on(kind: BoardEvent["kind"], refresh: () => void) {
  useEffect(() => {
    refresh();
    let timer: number | null = null;
    const later = () => {
      if (timer != null) return;
      timer = window.setTimeout(() => {
        timer = null;
        refresh();
      }, REFRESH_WAIT_MS);
    };
    const close = connect_events((e) => {
      if (e.kind === kind) later();
    }, later);
    return () => {
      if (timer != null) window.clearTimeout(timer);
      close();
    };
  }, [kind, refresh]);
}

function percent(part: number): string {
  return `${Math.round(part * 100)}%`;
}

/// Share of the runs that count for or against the agent that succeeded.
function success(row: AgentExperience): string {
  const counted = row.ok + row.failed;
  return counted === 0 ? "—" : percent(row.ok / counted);
}

function duration(secs: number | null): string {
  if (secs == null) return "—";
  return secs < 90 ? `${Math.round(secs)} s` : `${Math.round(secs / 60)} min`;
}

function card_link(card_id: number, project_id?: number | null): string {
  const project = project_id == null ? "" : `${PARAM_PROJECT}=${project_id}&`;
  return `/task?${project}${PARAM_CARD}=${card_id}`;
}

/// The drives that moved the card, strongest first: "deadline +1.2".
function why(card: NextCard): string {
  return card.pulls
    .filter((p) => Math.abs(p.pull) >= PULL_SHOWN_FROM)
    .sort((a, b) => Math.abs(b.pull) - Math.abs(a.pull))
    .map((p) => `${p.drive} ${p.pull > 0 ? "+" : "−"}${Math.abs(p.pull).toFixed(1)}`)
    .join(" · ");
}

function Agents({ rows }: { rows: AgentExperience[] }) {
  if (rows.length === 0) return <p className="empty">no card runs in these days</p>;
  return (
    <div className="table-scroll">
      <table className="attachments-table experience-table">
        <thead>
          <tr>
            <th scope="col">agent</th>
            <th scope="col">model</th>
            <th scope="col" title="finished ok / failed by itself / waiting for approval / other (model down, setup, cancelled)">
              ok · failed · parked · other
            </th>
            <th scope="col" title="ok out of ok + failed">success</th>
            <th scope="col" title="chance that the next run succeeds; newer runs count more">expected</th>
            <th scope="col" title="model turns per run">rounds</th>
            <th scope="col">time</th>
            <th scope="col" title="approvals the agent asked for, on any model">asked</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((r, i) => (
            <tr key={`${r.agent} ${r.model}`}>
              <td>{r.agent}</td>
              <td>{r.model || <span className="empty">—</span>}</td>
              <td>
                {r.ok} · {r.failed} · {r.parked} · {r.other + r.cancelled}
              </td>
              <td>{success(r)}</td>
              <td title={`from about ${r.evidence.toFixed(1)} runs`}>
                {r.evidence < 1 ? <span className="empty">—</span> : percent(r.expected)}
              </td>
              <td>{r.avg_rounds == null ? "—" : r.avg_rounds.toFixed(1)}</td>
              <td>{duration(r.avg_secs)}</td>
              <td>
                {/* approvals are counted per agent: shown on its first row only */}
                {rows[i - 1]?.agent === r.agent ? "" : r.asked}
                {rows[i - 1]?.agent !== r.agent && r.denied > 0 && ` (${r.denied} denied)`}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Autopilot() {
  const [setting, set_setting] = useState<AutopilotSetting | null>(null);

  const load = useCallback(() => {
    fetch_autopilot().then(set_setting).catch(() => {});
  }, []);
  // a finished run may start or end a pause
  use_refresh_on("card", load);

  async function save(next: AutopilotSetting) {
    try {
      set_setting(await save_autopilot(next));
    } catch {
      // the toast says why (owner only, bad number)
    }
  }

  if (!setting) return null;
  return (
    <form className="experience-autopilot" aria-label="autopilot" onSubmit={(e) => e.preventDefault()}>
      <label title="the scheduler starts the top runnable card when no card run is live (owner)">
        <input
          type="checkbox"
          checked={setting.enabled}
          onChange={(e) => void save({ ...setting, enabled: e.target.checked })}
        />{" "}
        autopilot
      </label>
      <label>
        at most{" "}
        <input
          type="number"
          min={1}
          value={setting.max_per_day}
          onChange={(e) => set_setting({ ...setting, max_per_day: Number(e.target.value) })}
          onBlur={() => void save(setting)}
          aria-label="runs a day"
        />{" "}
        runs a day
      </label>
      {setting.enabled && setting.paused_until && (
        <span role="status">
          paused until {new Date(setting.paused_until).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}:
          a run failed{" "}
          <button type="button" className="codex-login" onClick={() => void save(setting)}>
            go on
          </button>
        </span>
      )}
    </form>
  );
}

function Next({ cards }: { cards: NextCard[] }) {
  if (cards.length === 0) return <p className="empty">no card is waiting in todo</p>;
  return (
    <ol className="experience-next">
      {cards.map((card) => (
        <li key={card.card_id}>
          <span className="experience-score" title="0 to 100: higher is taken sooner">
            {Math.round(card.score * 100)}
          </span>
          <Link to={card_link(card.card_id, card.project_id)}>{card.title}</Link>
          <span className="sub">
            {card.agent ?? "no agent: a person's card"}
            {why(card) && ` · ${why(card)}`}
          </span>
        </li>
      ))}
    </ol>
  );
}

function Suggested({ all, on_change }: { all: ExperienceSuggestions; on_change: () => void }) {
  async function allow(agent: string, rule: string) {
    try {
      await apply_suggested_rule(agent, rule);
      toast(`${rule} is now allowed for ${agent}`, "success");
      on_change();
    } catch {
      // toast shown by the client
    }
  }

  if (all.models.length === 0 && all.rules.length === 0) {
    return <p className="empty">nothing to suggest</p>;
  }
  return (
    <ul className="experience-list">
      {all.models.map((m) => (
        <li key={`model ${m.agent}`}>
          <p>
            <strong>{m.agent}</strong> did better on <code>{m.suggested}</code> ({percent(m.suggested_expected)}) than
            on <code>{m.current}</code> ({percent(m.current_expected)}), its model now.
          </p>
          <Link className="codex-login" to="/agents">
            agents
          </Link>
        </li>
      ))}
      {all.rules.map((r) => (
        <li key={`rule ${r.agent} ${r.rule}`}>
          <p>
            <strong>{r.agent}</strong> was allowed <code>{r.rule}</code> once {r.times} times, last for{" "}
            <code>{r.subject}</code>.
          </p>
          <button className="codex-login" onClick={() => void allow(r.agent, r.rule)}>
            <Check size={14} /> always allow
          </button>
        </li>
      ))}
    </ul>
  );
}

function Lessons() {
  const [view, set_view] = useState<LessonStatus>("proposed");
  const [lessons, set_lessons] = useState<Lesson[]>([]);

  const refresh = useCallback(() => {
    fetch_lessons(view).then(set_lessons).catch(() => {});
  }, [view]);

  use_refresh_on("experience", refresh);

  async function answer(id: number, decision: "accept" | "reject") {
    try {
      await answer_lesson(id, decision);
      refresh();
    } catch {
      // toast shown by the client
    }
  }

  return (
    <>
      <nav className="artifacts-filters" aria-label="lesson filters">
        <div role="radiogroup" aria-label="lessons" className="seg">
          {LESSON_VIEWS.map((v) => (
            <button key={v} role="radio" aria-checked={view === v} onClick={() => set_view(v)}>
              {v}
            </button>
          ))}
        </div>
      </nav>
      {lessons.length === 0 ? (
        <p className="empty">no {view} lessons</p>
      ) : (
        <ul className="experience-list">
          {lessons.map((lesson) => (
            <li key={lesson.id}>
              <p>
                <strong>{lesson.agent}</strong>
                {lesson.card_id != null && (
                  <>
                    {" "}
                    · <Link to={card_link(lesson.card_id)}>task {lesson.card_id}</Link>
                  </>
                )}
                <br />
                {lesson.text}
              </p>
              {lesson.status !== "accepted" && (
                <button className="codex-login" onClick={() => void answer(lesson.id, "accept")}>
                  <Check size={14} /> accept
                </button>
              )}
              {lesson.status !== "rejected" && (
                <button className="codex-login" onClick={() => void answer(lesson.id, "reject")}>
                  <X size={14} /> {lesson.status === "accepted" ? "retire" : "reject"}
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

function ReplayRun() {
  const [task, set_task] = useState("");
  const [result, set_result] = useState<TapeReplay | null>(null);
  const id = Number(task);
  const valid = task.trim() !== "" && Number.isInteger(id) && id > 0;

  async function run(e: FormEvent) {
    e.preventDefault();
    if (!valid) return;
    set_result(null);
    try {
      set_result(await replay_task_tape(id));
    } catch {
      // toast shown by the client (no run recorded yet)
    }
  }

  async function download() {
    try {
      const blob = new Blob([await fetch_task_tape(id)], { type: "application/json" });
      const link = document.createElement("a");
      link.href = URL.createObjectURL(blob);
      link.download = `task-${id}-tape.json`;
      link.click();
      URL.revokeObjectURL(link.href);
    } catch {
      // toast shown by the client
    }
  }

  return (
    <>
      <form className="jail-reset" aria-label="replay a run" onSubmit={(e) => void run(e)}>
        <input
          type="text"
          inputMode="numeric"
          placeholder="task id"
          value={task}
          onChange={(e) => set_task(e.target.value)}
          aria-label="task id"
        />
        <button type="submit" className="codex-login" disabled={!valid}>
          <Play size={14} /> replay last run
        </button>
        <button type="button" className="codex-login" disabled={!valid} onClick={() => void download()}>
          <Download size={14} /> tape
        </button>
      </form>
      {result && (
        <p className={result.passed ? "saved-mark" : "error"} role="status">
          replay ended as <strong>{result.end}</strong>, the run as <strong>{result.recorded}</strong> ·{" "}
          {result.steps_used} of {result.steps_total} steps
          {result.diverged && ` · ${result.diverged}`}
        </p>
      )}
    </>
  );
}

/// What the card runs so far say about the agents, and what follows from it.
export default function Experience() {
  const [days, set_days] = useState<number>(30);
  const [agents, set_agents] = useState<AgentExperience[]>([]);
  const [next, set_next] = useState<NextCard[]>([]);
  const [suggested, set_suggested] = useState<ExperienceSuggestions>(NO_SUGGESTIONS);

  const refresh = useCallback(() => {
    fetch_experience(days).then(set_agents).catch(() => {});
    fetch_next_cards().then(set_next).catch(() => {});
    fetch_suggestions().then(set_suggested).catch(() => {});
  }, [days]);

  use_refresh_on("card", refresh);

  return (
    <main className="chat task-page attachments-page experience-page">
      <header>
        <h1>experience</h1>
        <span className="sub">card runs of the last {days} days</span>
        <nav className="artifacts-filters" aria-label="days">
          <div role="radiogroup" aria-label="days" className="seg">
            {DAY_CHOICES.map((d) => (
              <button key={d} role="radio" aria-checked={days === d} onClick={() => set_days(d)}>
                {d} d
              </button>
            ))}
          </div>
        </nav>
      </header>

      <section aria-labelledby="xp-agents">
        <h2 id="xp-agents">agents</h2>
        <Agents rows={agents} />
      </section>

      <section aria-labelledby="xp-next">
        <h2 id="xp-next">next cards</h2>
        <Autopilot />
        <Next cards={next} />
      </section>

      <section aria-labelledby="xp-suggested">
        <h2 id="xp-suggested">suggestions</h2>
        <Suggested all={suggested} on_change={refresh} />
      </section>

      <section aria-labelledby="xp-lessons">
        <h2 id="xp-lessons">lessons</h2>
        <Lessons />
      </section>

      <section aria-labelledby="xp-replay">
        <h2 id="xp-replay">replay a run</h2>
        <ReplayRun />
      </section>
    </main>
  );
}
