/// What susutaku can say. Every line is an audio file rendered ahead of time
/// and shipped with the UI (`public/voice/<lang>/<line>.mp3`): no speech
/// service is called at run time. How they were made: docs/voice-lines.md.
export const VOICE_LANGS = ["en", "th"] as const;
export type VoiceLang = (typeof VOICE_LANGS)[number];

export const VOICE_LANG_NAME: Record<VoiceLang, string> = { en: "English", th: "ไทย" };

/// Least to most important: a waiting line only gives way to a later one.
export const VOICE_LINES = ["greeting", "run_started", "run_finished", "run_failed", "needs_approval"] as const;
export type VoiceLine = (typeof VOICE_LINES)[number];

/// When a line is said, for the settings page.
export const VOICE_LINE_WHEN: Record<VoiceLine, string> = {
  greeting: "you log in",
  run_started: "a run starts",
  run_finished: "a run finishes",
  run_failed: "a run fails",
  needs_approval: "something needs your approval",
};

/// The spoken words, shown as a caption. Keep them equal to the audio.
export const VOICE_TEXT: Record<VoiceLang, Record<VoiceLine, string>> = {
  en: {
    greeting: "Hi, Susutaku here. Let's get to work!",
    run_started: "Okay, I'm on it.",
    run_finished: "All done! Come take a look.",
    run_failed: "Uh-oh, that run failed. Please check it.",
    needs_approval: "I need your approval before I go on.",
  },
  th: {
    greeting: "สวัสดีค่ะ ซูซูทาคุพร้อมทำงานแล้วค่ะ",
    run_started: "รับทราบค่ะ เริ่มทำงานเลยนะคะ",
    run_finished: "เสร็จแล้วค่ะ มาดูผลงานกันนะคะ",
    run_failed: "งานนี้ไม่สำเร็จค่ะ ช่วยดูให้หน่อยนะคะ",
    needs_approval: "ขออนุมัติก่อนนะคะ ถึงจะทำต่อได้ค่ะ",
  },
};

export function voice_url(lang: VoiceLang, line: VoiceLine): string {
  return `/voice/${lang}/${line}.mp3`;
}
