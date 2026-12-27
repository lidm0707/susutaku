import { VOICE_LANGS, VOICE_LINES, voice_url, type VoiceLang, type VoiceLine } from "./lines.js";

const SETTINGS_KEY = "susutaku_voice";
const CLAIM_KEY = "susutaku_voice_claim";
const DEFAULT_VOLUME = 0.7;
/// The same line is not repeated within this time (many runs at once).
const REPEAT_MS = 15_000;
/// Longest a tab may hold the voice: a closed tab must not mute the others.
const CLAIM_MS = 6_000;

export interface VoiceSettings {
  on: boolean;
  /// 0 to 1.
  volume: number;
  lang: VoiceLang;
}

export interface VoiceState extends VoiceSettings {
  /// The line being said right now.
  speaking: VoiceLine | null;
}

function browser_lang(): VoiceLang {
  return VOICE_LANGS.find((l) => navigator.language.toLowerCase().startsWith(l)) ?? "en";
}

function load_settings(): VoiceSettings {
  let saved: Partial<VoiceSettings> = {};
  try {
    saved = JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}") ?? {};
  } catch {
    // unreadable: use the defaults
  }
  const volume = Number(saved.volume ?? DEFAULT_VOLUME);
  return {
    on: saved.on !== false,
    volume: volume >= 0 && volume <= 1 ? volume : DEFAULT_VOLUME,
    lang: VOICE_LANGS.find((l) => l === saved.lang) ?? browser_lang(),
  };
}

let state: VoiceState = { ...load_settings(), speaking: null };
const listeners = new Set<() => void>();

function update(next: Partial<VoiceState>): void {
  state = { ...state, ...next };
  listeners.forEach((l) => l());
}

export function voice_state(): VoiceState {
  return state;
}

export function subscribe_voice(on_change: () => void): () => void {
  listeners.add(on_change);
  return () => listeners.delete(on_change);
}

/// Change and remember the settings; turning the voice off stops it at once.
export function set_voice(next: Partial<VoiceSettings>): void {
  update(next);
  const { on, volume, lang } = state;
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ on, volume, lang }));
  apply();
}

/// Another tab changed the settings.
window.addEventListener("storage", (e) => {
  if (e.key !== SETTINGS_KEY) return;
  update(load_settings());
  apply();
});

function apply(): void {
  if (audio) audio.volume = state.volume;
  if (!state.on) stop();
}

/// ONE audio element: two lines can never sound at the same time.
let audio: HTMLAudioElement | null = null;
/// The line that waits for the current one to end; at most one.
let waiting: VoiceLine | null = null;
const said_at = new Map<VoiceLine, number>();
/// Counts the lines started, so a late event of an older one is ignored.
let turn = 0;

function stop(): void {
  waiting = null;
  audio?.pause();
  if (state.speaking != null) finish();
}

function finish(): void {
  localStorage.removeItem(CLAIM_KEY);
  const next = waiting;
  waiting = null;
  update({ speaking: null });
  if (next) void start(next);
}

/// One open tab speaks for all of them.
function claim(force: boolean): boolean {
  const until = Number(localStorage.getItem(CLAIM_KEY) ?? 0);
  const now = Date.now();
  if (!force && until > now && until <= now + CLAIM_MS) return false;
  localStorage.setItem(CLAIM_KEY, String(now + CLAIM_MS));
  return true;
}

async function start(line: VoiceLine, force = false): Promise<void> {
  if (!claim(force)) return;
  const mine = ++turn;
  if (!audio) {
    audio = new Audio();
    audio.addEventListener("ended", finish);
  }
  audio.src = voice_url(state.lang, line);
  audio.volume = state.volume;
  update({ speaking: line });
  try {
    await audio.play();
    // listening to a line in the settings must not silence a real event
    if (!force) said_at.set(line, Date.now());
  } catch {
    // The browser wants a click on the page first, the file is missing, or
    // `stop` came in between. A late line is worse than none: drop it.
    if (mine === turn && state.speaking != null) finish();
  }
}

/// Say a line because something happened. Never overlaps: while one plays,
/// the most important of the new ones waits for its turn.
export function say(line: VoiceLine): void {
  if (!state.on || state.volume === 0) return;
  if (Date.now() - (said_at.get(line) ?? -REPEAT_MS) < REPEAT_MS) return;
  if (state.speaking == null) {
    void start(line);
  } else if (line !== state.speaking && rank(line) > rank(waiting)) {
    waiting = line;
  }
}

function rank(line: VoiceLine | null): number {
  return line == null ? -1 : VOICE_LINES.indexOf(line);
}

/// Play a line on request (settings page), in place of the current one.
export function preview(line: VoiceLine): void {
  stop();
  void start(line, true);
}
