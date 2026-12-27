# susutaku's voice lines

The web UI speaks ten short lines (five moments, English and Thai). They are
audio files rendered once and shipped with the UI; nothing calls a speech
service at run time.

- Words: `VOICE_TEXT` in `web_ui/src/features/voice/lines.ts` (also shown as
  the caption, so they must equal the audio).
- Files: `web_ui/public/voice/<en|th>/<line>.mp3` (mono, 96 kbit/s).
- Playing: `player.ts`; when a line is said: `use_voice.ts`.

## How they were made

| | |
|---|---|
| Engine | VoxCPM2 (`openbmb/VoxCPM2`, revision `7936080b`), package `voxcpm` 2.0.3 with `torch` 2.8.0, run locally and offline |
| Licence | Apache-2.0, commercial use allowed |
| Voice | designed from a text description; no recording of a real person was used |
| Description | "A young adult woman, soft airy sleepy voice, gentle and a little drowsy, warm, slow pace, cute researcher" |
| Settings | seed 7, `cfg_value` 2.0, `inference_timesteps` 10 |

1. The description and an English text made one reference clip (synthetic).
2. That clip is the `reference_wav_path` of all ten lines, so both languages
   sound like the same character. It is kept as `docs/voice-reference.mp3`:
   use it again for a new or changed line, or the voice will drift.
3. ffmpeg trims the silence, evens the loudness and writes the mp3.

The voice is AI-generated. The model's terms forbid impersonation, fraud and
disinformation. New lines never contain project or customer data.

## Adding or changing a line

Edit `lines.ts`, render the file for both languages, then run
`make e2e-pipe SPEC=voice` (it fails when a file is missing).
