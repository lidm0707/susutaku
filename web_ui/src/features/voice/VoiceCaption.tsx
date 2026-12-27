import { VOICE_TEXT } from "./lines.js";
import { use_voice } from "./use_voice.js";

/// What susutaku is saying, for as long as it speaks. Hidden from screen
/// readers: the words are already spoken.
export default function VoiceCaption() {
  const { speaking, lang } = use_voice();
  if (!speaking) return null;
  return (
    <aside className="voice-caption" aria-hidden="true">
      <img src="/susutaku_icon.png" alt="" />
      <span lang={lang}>{VOICE_TEXT[lang][speaking]}</span>
    </aside>
  );
}
