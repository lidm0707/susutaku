import { Play, Volume2, VolumeX } from "lucide-react";
import { VOICE_LANGS, VOICE_LANG_NAME, VOICE_LINES, VOICE_LINE_WHEN, VOICE_TEXT } from "./lines.js";
import { preview, set_voice } from "./player.js";
import { use_voice } from "./use_voice.js";

const PERCENT = 100;
const VOLUME_STEP = 5;

/// On/off, the one control people need in a hurry (also in the profile).
export function VoiceSwitch() {
  const { on } = use_voice();
  return (
    <button type="button" role="switch" aria-checked={on} onClick={() => set_voice({ on: !on })}>
      {on ? <Volume2 size={14} /> : <VolumeX size={14} />} susutaku's voice: {on ? "on" : "off"}
    </button>
  );
}

/// Settings → voice. Kept in this browser, not on the server.
export default function VoiceSettings() {
  const { on, volume, lang, speaking } = use_voice();
  return (
    <section className="voice-settings" aria-label="voice settings">
      <p className="hint">
        susutaku says a short line when a run starts, ends or needs you. The choice is kept in this browser.
      </p>
      <VoiceSwitch />
      <label>
        <span>volume</span>
        <input
          type="range"
          min={0}
          max={PERCENT}
          step={VOLUME_STEP}
          value={Math.round(volume * PERCENT)}
          disabled={!on}
          onChange={(e) => set_voice({ volume: Number(e.target.value) / PERCENT })}
        />
        <output>{Math.round(volume * PERCENT)}%</output>
      </label>
      <fieldset disabled={!on}>
        <legend>language</legend>
        {VOICE_LANGS.map((l) => (
          <label key={l}>
            <input type="radio" name="voice-lang" checked={lang === l} onChange={() => set_voice({ lang: l })} />
            {VOICE_LANG_NAME[l]}
          </label>
        ))}
      </fieldset>
      <ul className="voice-lines" aria-label="voice lines">
        {VOICE_LINES.map((line) => (
          <li key={line} className={speaking === line ? "speaking" : ""}>
            <button
              type="button"
              disabled={!on}
              onClick={() => preview(line)}
              aria-label={`play: ${VOICE_LINE_WHEN[line]}`}
              title="play"
            >
              <Play size={13} />
            </button>
            <span className="voice-when">{VOICE_LINE_WHEN[line]}</span>
            <q lang={lang}>{VOICE_TEXT[lang][line]}</q>
          </li>
        ))}
      </ul>
    </section>
  );
}
