import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { CheckCircle2, CircleDashed, CircleStop, FileText, Gauge, Info, Loader2, Play, RotateCcw, Send, ShieldAlert, ShieldCheck, Sparkles, Terminal, User, XCircle } from "lucide-react";
import ApprovalPrompt from "../../components/ApprovalPrompt.js";
import { fetch_card_events, progress_of, type ApprovalDecision, type Card, type CardRun, type PendingCall, type RunEvent } from "../../lib.js";
import { is_end, ROUND_LABEL, round_title, rounds_of, type Round, type RoundState } from "./history.js";

const POLL_MS = 1500;
/// Closer than this to the bottom counts as "reading the newest output".
const FOLLOW_PX = 60;

const KIND_LABEL: Record<string, string> = {
  run: "run",
  gen: "agent",
  tool: "tool",
  out: "output",
  retry: "retry",
  note: "note",
  score: "score",
  ask: "you",
  allowed: "you allowed once",
};
const KIND_ICON: Record<string, JSX.Element> = {
  run: <Play size={12} />,
  gen: <Sparkles size={12} />,
  tool: <Terminal size={12} />,
  out: <FileText size={12} />,
  retry: <RotateCcw size={12} />,
  ask: <User size={12} />,
  allowed: <ShieldCheck size={12} />,
  score: <Gauge size={12} />,
};
const STATE_ICON: Record<RoundState, JSX.Element> = {
  running: <Loader2 size={13} className="spin" />,
  waiting: <ShieldAlert size={13} />,
  asked: <ShieldAlert size={13} />,
  ok: <CheckCircle2 size={13} />,
  low: <Gauge size={13} />,
  failed: <XCircle size={13} />,
  ended: <CircleDashed size={13} />,
};

/// The card's conversation with its agent: every run as a round (older ones
/// folded), the question it waits on, and a box to tell it what to do next.
export function CardHistory({
  card,
  run,
  pending,
  on_answer,
  on_send,
  on_stop,
}: {
  card: Card;
  run: CardRun | null;
  /// The call the last run stopped on.
  pending: PendingCall | null;
  on_answer: (decision: ApprovalDecision, rule?: string) => Promise<void>;
  /// False keeps the typed text.
  on_send: (text: string) => Promise<boolean>;
  on_stop: () => Promise<void>;
}) {
  const live = card.run_status === "running";
  const events = use_events(card.id, live, run?.finished_at);
  const rounds = rounds_of(events, live, run);
  const log = useRef<HTMLDivElement | null>(null);
  const following = useRef(true);

  useLayoutEffect(() => {
    const box = log.current;
    if (box && following.current) box.scrollTop = box.scrollHeight;
  }, [events, live, pending]);

  return (
    <div className="card-history">
      <div
        className="card-history-log"
        ref={log}
        onScroll={(e) => {
          const box = e.currentTarget;
          following.current = box.scrollHeight - box.scrollTop - box.clientHeight < FOLLOW_PX;
        }}
      >
        {rounds.length === 0 && !live && (
          <p className="empty">no runs yet — press “run now” or tell the agent what to do</p>
        )}
        {rounds.map((round, i) => {
          const last = i === rounds.length - 1;
          return last ? (
            <section key={round.id} className="run-timeline" aria-label="run log">
              <h3 className={`round-${round.state}`}>
                {STATE_ICON[round.state]} <RoundHead round={round} />
              </h3>
              <RoundEvents round={round} hide_question={pending != null} />
            </section>
          ) : (
            <details key={round.id} className="run-timeline card-round">
              <summary className={`round-${round.state}`}>
                {STATE_ICON[round.state]} <RoundHead round={round} />
                <span className="card-round-title">{round_title(round)}</span>
              </summary>
              <RoundEvents round={round} hide_question={false} />
            </details>
          );
        })}
        {live && <LiveStep card={card} />}
        {pending && !live && <ApprovalPrompt call={pending} on_answer={on_answer} />}
      </div>
      <MessageBox
        live={live}
        waiting={pending != null}
        on_send={async (text) => {
          following.current = true;
          return on_send(text);
        }}
        on_stop={on_stop}
      />
    </div>
  );
}

/// The card's events, kept up to date while a run is live. `done_key` changes
/// when a run ends, which fetches its last events once more.
function use_events(card_id: number, live: boolean, done_key: string | undefined): RunEvent[] {
  const [events, setEvents] = useState<RunEvent[]>([]);
  const after = useRef(0);
  useEffect(() => {
    after.current = 0;
    setEvents([]);
  }, [card_id]);
  useEffect(() => {
    let alive = true;
    let busy = false;
    const load = async () => {
      if (busy) return;
      busy = true;
      try {
        // the server sends a long history in pages
        for (;;) {
          const rows = await fetch_card_events(card_id, after.current);
          if (!alive || rows.length === 0) return;
          after.current = rows[rows.length - 1].id;
          setEvents((prev) => [...prev, ...rows]);
        }
      } catch {
        // backend unreachable: keep what is shown
      } finally {
        busy = false;
      }
    };
    void load();
    const timer = setInterval(load, POLL_MS);
    if (!live) {
      // the closing event is written just after the card says it is finished
      const stop = setTimeout(() => clearInterval(timer), POLL_MS * 3);
      return () => {
        alive = false;
        clearInterval(timer);
        clearTimeout(stop);
      };
    }
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [card_id, live, done_key]);
  return events;
}

function RoundHead({ round }: { round: Round }) {
  const agent = round.events.find((e) => e.kind === "run")?.text;
  return (
    <>
      <span className="card-round-state">{ROUND_LABEL[round.state]}</span>
      <span className="card-round-meta">
        {agent ? `${agent} · ` : ""}
        {new Date(round.events[0].created_at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
      </span>
    </>
  );
}

function RoundEvents({ round, hide_question }: { round: Round; hide_question: boolean }) {
  const end = round.events.filter(is_end).pop();
  const rows = round.events.filter((e, i) => {
    // the heading already names the agent
    if (e.kind === "run") return false;
    // a question is written as a note too; the approval box shows it as well
    if (end?.kind === "waiting" && e.text === end.text) return e === end && !hide_question;
    // a question that was answered with "deny": the denial is the result
    if (e.kind === "waiting" && e !== end) return false;
    // a reply that is only a tool call: the tool row says the same
    const next = round.events[i + 1];
    if (e.kind === "gen" && next?.kind === "tool" && e.text.trim() === `TOOL: ${next.text.trim()}`) return false;
    // the answer is the result: not shown twice
    if (e.kind === "gen" && end && e.text.trim() === end.text.trim()) return false;
    return true;
  });
  return (
    <ol>
      {rows.map((e) => (
        <li key={e.id} className={`run-stage run-ev run-ev-${e.kind}`}>
          <span className={`run-ev-icon${is_end(e) ? ` round-${round.state}` : ""}`}>
            {is_end(e) ? STATE_ICON[round.state] : (KIND_ICON[e.kind] ?? <Info size={12} />)}
          </span>
          <span className="run-stage-body">
            <strong>{is_end(e) ? "result" : (KIND_LABEL[e.kind] ?? e.kind)}</strong>
            <pre className="run-output">{e.text}</pre>
          </span>
        </li>
      ))}
    </ol>
  );
}

function LiveStep({ card }: { card: Card }) {
  const p = progress_of(card);
  return (
    <p className="card-live-step" aria-live="polite">
      <Loader2 size={12} className="spin" />
      {p?.rate_limited ? p.last_output : p ? `${p.retry ? "retrying" : "working"} · step ${p.round} · ${p.last_tool}` : "starting…"}
    </p>
  );
}

function MessageBox({
  live,
  waiting,
  on_send,
  on_stop,
}: {
  live: boolean;
  waiting: boolean;
  on_send: (text: string) => Promise<boolean>;
  on_stop: () => Promise<void>;
}) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const ready = !live && !busy && text.trim() !== "";

  async function send() {
    if (!ready) return;
    setBusy(true);
    try {
      if (await on_send(text.trim())) setText("");
    } finally {
      setBusy(false);
    }
  }

  async function stop() {
    setBusy(true);
    try {
      await on_stop();
    } finally {
      setBusy(false);
    }
  }

  let hint = "tell the agent what to do next… (Enter sends)";
  if (live) hint = "the agent is working — type now, send when it is done";
  else if (waiting) hint = "answer above, or tell the agent what to do instead…";

  return (
    <form
      className="ask-agent card-message"
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <textarea
        aria-label="message to the agent"
        rows={2}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          // isComposing: Enter that only confirms an IME word
          if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
          e.preventDefault();
          void send();
        }}
        placeholder={hint}
      />
      {live ? (
        <button type="button" onClick={stop} disabled={busy} title="stop at the next step">
          <CircleStop size={14} /> stop
        </button>
      ) : (
        <button type="submit" disabled={!ready} title="run the agent with this message">
          <Send size={14} /> send
        </button>
      )}
    </form>
  );
}
