// Text handling for the Files editor (a plain <textarea>): line endings and
// Tab indenting. Pure functions, so the rules stay testable and the page
// only wires them to events.

/// What one indent level inserts. Spaces, not a tab: most source files in the
/// workspace (Rust, TS, Markdown) indent with spaces.
export const INDENT = "    ";
const LF = "\n";
const CRLF = "\r\n";

/// A file's line ending, kept so a save writes it back the way it was read.
export enum Eol {
  Lf = "lf",
  Crlf = "crlf",
}

/// CRLF when the file uses it (a browser textarea turns every `\r\n` into
/// `\n`, so the ending is remembered at open, not read from the editor).
export function detect_eol(disk: string): Eol {
  return disk.includes(CRLF) ? Eol.Crlf : Eol.Lf;
}

/// The text as the editor holds it: `\n` line endings only.
export function to_editor(disk: string): string {
  return disk.replace(/\r\n/g, LF);
}

/// The text as it is written back to disk, in the file's own line ending.
export function to_disk(text: string, eol: Eol): string {
  switch (eol) {
    case Eol.Crlf:
      return text.replace(/\r?\n/g, CRLF);
    case Eol.Lf:
      return text;
  }
}

/// A textarea's value and selection after an edit.
export interface Edited {
  value: string;
  start: number;
  end: number;
}

/// Start of the line holding `pos`.
function line_start(value: string, pos: number): number {
  return value.lastIndexOf(LF, pos - 1) + 1;
}

/// Leading whitespace one outdent removes from `line`: up to one indent of
/// spaces, or one tab.
function outdent_width(line: string): number {
  if (line.startsWith("\t")) return 1;
  let n = 0;
  while (n < INDENT.length && line[n] === " ") n += 1;
  return n;
}

/// Tab (or Shift+Tab with `outdent`) on a textarea selection, like a code
/// editor: a caret gets an indent inserted; a selection over lines indents
/// or outdents every line it touches. Shift+Tab on a caret outdents its line.
export function tab_edit(value: string, start: number, end: number, outdent: boolean): Edited {
  if (!outdent && start === end) {
    const next = value.slice(0, start) + INDENT + value.slice(end);
    return { value: next, start: start + INDENT.length, end: start + INDENT.length };
  }
  const from = line_start(value, start);
  // a selection ending right at a line start does not take that line
  const last = end > start && value[end - 1] === LF ? end - 1 : end;
  const to_nl = value.indexOf(LF, last);
  const to = to_nl < 0 ? value.length : to_nl;
  const lines = value.slice(from, to).split(LF);

  let first_shift = 0;
  let total = 0;
  const changed = lines.map((line, i) => {
    const shift = outdent ? -outdent_width(line) : INDENT.length;
    if (i === 0) first_shift = shift;
    total += shift;
    return outdent ? line.slice(-shift) : INDENT + line;
  });

  const next = value.slice(0, from) + changed.join(LF) + value.slice(to);
  // keep the caret/selection on the same text; never move it before its line
  const new_start = Math.max(from, start + first_shift);
  const new_end = start === end ? new_start : Math.max(new_start, end + total);
  return { value: next, start: new_start, end: new_end };
}
