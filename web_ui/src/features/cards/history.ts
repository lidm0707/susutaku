import type { CardRun, RunEvent } from "../../lib.js";

/// How one round (a run and what started it) stands.
export type RoundState = "running" | "waiting" | "asked" | "ok" | "low" | "failed" | "ended";

export const ROUND_LABEL: Record<RoundState, string> = {
  running: "running",
  waiting: "waiting for you",
  asked: "asked you",
  ok: "passed",
  low: "score too low",
  failed: "failed",
  ended: "ended",
};

/// Event kinds a run ends on (backend `end_event`). `final` is what older
/// rows say for every ending, so it tells nothing about the result.
const END_STATE: Record<string, RoundState> = {
  done: "ok",
  failed: "failed",
  waiting: "waiting",
  final: "ended",
};
const RUN_STATE: Record<CardRun["status"], RoundState> = {
  ok: "ok",
  failed: "failed",
  needs_approval: "waiting",
};

const KIND_SCORE = "score";
/// "45/100 (needs 80), round 1 of 3" (backend `app/score_loop.rs`).
const SCORE_HEAD = /^(\d+)\/\d+ \(needs (\d+)\)/;

/// The run went well but its work was not scored good enough.
function scored_low(events: RunEvent[]): boolean {
  const score = events.filter((e) => e.kind === KIND_SCORE).pop();
  if (!score) return false;
  const m = SCORE_HEAD.exec(score.text);
  return m == null || Number(m[1]) < Number(m[2]);
}

const KIND_RUN = "run";
/// What a person did to start the next run.
const PERSON_KINDS = ["ask", "allowed"];

export interface Round {
  id: number;
  events: RunEvent[];
  state: RoundState;
}

export function is_end(e: RunEvent): boolean {
  return e.kind in END_STATE;
}

export function is_person(e: RunEvent): boolean {
  return PERSON_KINDS.includes(e.kind);
}

/// Split a card's event stream into rounds. `live`: the newest one is still
/// going; `run` is the stored result of the newest one.
export function rounds_of(events: RunEvent[], live: boolean, run: CardRun | null): Round[] {
  const groups: RunEvent[][] = [];
  for (const e of events) {
    const now = groups[groups.length - 1];
    const only_person = now?.every(is_person) ?? false;
    const starts =
      now == null ||
      (is_person(e) && !only_person) ||
      (e.kind === KIND_RUN && !only_person) ||
      // a run without an agent logs its failure only
      (is_end(e) && e.kind !== "failed" && now.some(is_end)) ||
      (e.kind === "failed" && now.some((o) => is_end(o) && o.kind !== "waiting"));
    if (starts) groups.push([e]);
    else now.push(e);
  }
  return groups.map((group, i) => {
    const last = i === groups.length - 1;
    const end = group.filter(is_end).pop();
    let state = end ? END_STATE[end.kind] : "ended";
    if (state === "ok" && scored_low(group)) state = "low";
    if (last && live) state = "running";
    // an older question was answered, or dropped for a new message
    else if (!last && state === "waiting") state = "asked";
    else if (last && state === "ended" && run) state = RUN_STATE[run.status];
    return { id: group[0].id, events: group, state };
  });
}

/// One line that tells a closed round apart from the others.
export function round_title(round: Round): string {
  const asked = round.events.find((e) => e.kind === "ask");
  const end = round.events.filter(is_end).pop();
  const text = (asked ?? end ?? round.events[round.events.length - 1]).text;
  return text.trim().split("\n")[0];
}
