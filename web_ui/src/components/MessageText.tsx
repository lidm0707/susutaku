import { useState } from "react";
import { Check, Code2, Copy, Eye } from "lucide-react";
import GraphView from "./GraphView.tsx";
import { parse_plot_spec } from "../features/graph.js";

const HTML_LANG = "html";
/// Default live ```html frame height (chat bubbles).
const HTML_FRAME_HEIGHT = "220px";

const FENCE_RE = /```([a-zA-Z0-9_-]*)\n?([\s\S]*?)(?:```|$)/g;
const INLINE_CODE_RE = /`([^`\n]+)`/g;
const TABLE_LINE_RE = /^\s*\|.*\|\s*$/;
const TABLE_SEP_RE = /^\s*\|(\s*:?-+:?\s*\|)+\s*$/;

interface TableBlock {
  kind: "table";
  rows: string[][];
}

interface PlainBlock {
  kind: "plain";
  body: string;
}

function split_cells(line: string): string[] {
  const t = line.trim();
  const inner = t.startsWith("|") ? t.slice(1) : t;
  const core = inner.endsWith("|") ? inner.slice(0, -1) : inner;
  return core.split("|").map((c) => c.trim());
}

function split_table_blocks(body: string): (TableBlock | PlainBlock)[] {
  const lines = body.split("\n");
  const blocks: (TableBlock | PlainBlock)[] = [];
  let plain: string[] = [];
  const flush = () => {
    if (plain.length) {
      blocks.push({ kind: "plain", body: plain.join("\n") });
      plain = [];
    }
  };
  let i = 0;
  while (i < lines.length) {
    const sep = lines[i + 1];
    if (TABLE_LINE_RE.test(lines[i]) && sep !== undefined && TABLE_SEP_RE.test(sep)) {
      flush();
      const rows: string[][] = [split_cells(lines[i])];
      i += 2;
      while (i < lines.length && TABLE_LINE_RE.test(lines[i])) {
        rows.push(split_cells(lines[i]));
        i += 1;
      }
      blocks.push({ kind: "table", rows });
    } else {
      plain.push(lines[i]);
      i += 1;
    }
  }
  flush();
  return blocks;
}

function MsgTable({ rows }: { rows: string[][] }) {
  const [head, ...body] = rows;
  return (
    <div className="msg-table-wrap">
      <table className="msg-table">
        <thead>
          <tr>{head.map((c, j) => <th key={j}>{c}</th>)}</tr>
        </thead>
        <tbody>
          {body.map((r, j) => (
            <tr key={j}>{r.map((c, k) => <td key={k}>{c}</td>)}</tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function TextBody({ body }: { body: string }) {
  return (
    <>
      {split_table_blocks(body).map((b, i) =>
        b.kind === "table" ? (
          <MsgTable key={i} rows={b.rows} />
        ) : (
          <InlineText key={i} body={b.body} />
        )
      )}
    </>
  );
}
const COPY_RESET_MS = 1500;

interface CodeSegment {
  kind: "code";
  lang: string;
  body: string;
}

interface TextSegment {
  kind: "text";
  body: string;
}

function split_segments(text: string): (CodeSegment | TextSegment)[] {
  const segments: (CodeSegment | TextSegment)[] = [];
  let last = 0;
  for (const m of text.matchAll(FENCE_RE)) {
    const at = m.index;
    if (at === undefined) break;
    if (at > last) segments.push({ kind: "text", body: text.slice(last, at) });
    segments.push({ kind: "code", lang: m[1], body: m[2] });
    last = at + m[0].length;
  }
  if (last < text.length) segments.push({ kind: "text", body: text.slice(last) });
  return segments;
}

function InlineText({ body }: { body: string }) {
  const parts: (string | JSX.Element)[] = [];
  let last = 0;
  for (const m of body.matchAll(INLINE_CODE_RE)) {
    const at = m.index ?? 0;
    if (at > last) parts.push(body.slice(last, at));
    parts.push(<code key={at}>{m[1]}</code>);
    last = at + m[0].length;
  }
  if (last < body.length) parts.push(body.slice(last));
  return <p>{parts}</p>;
}

function CodeBlock({ lang, body }: { lang: string; body: string }) {
  const [copied, set_copied] = useState(false);
  const copy = () => {
    navigator.clipboard.writeText(body).then(() => {
      set_copied(true);
      setTimeout(() => set_copied(false), COPY_RESET_MS);
    });
  };
  return (
    <div className="msg-code">
      <div className="msg-code-head">
        <span>{lang || "code"}</span>
        <button type="button" onClick={copy} aria-label="copy code">
          {copied ? <Check size={12} /> : <Copy size={12} />}
        </button>
      </div>
      <pre><code>{body}</code></pre>
    </div>
  );
}

const PLOT_LANG = "plot";

function PlotFence({ body }: { body: string }) {
  const spec = parse_plot_spec(body);
  if (!spec) return <CodeBlock lang={PLOT_LANG} body={body} />;
  return (
    <div className="msg-plot">
      <GraphView spec={spec} />
    </div>
  );
}

function HtmlFence({ body, height }: { body: string; height: string }) {
  const [raw, set_raw] = useState(false);
  return (
    <div className="msg-code msg-html">
      <div className="msg-code-head">
        <span>{HTML_LANG}</span>
        <button
          type="button"
          onClick={() => set_raw((v) => !v)}
          aria-pressed={raw}
          title={raw ? "show live preview" : "show raw html"}
        >
          {raw ? <Eye size={12} /> : <Code2 size={12} />}
          {raw ? "preview" : "raw html"}
        </button>
      </div>
      {raw ? (
        <pre><code>{body}</code></pre>
      ) : (
        <iframe
          className="msg-html-frame"
          sandbox=""
          srcDoc={body}
          title="html preview"
          style={{ height }}
        />
      )}
    </div>
  );
}

/// Renders model output: fenced code, ```plot charts, ```html pages (live, in
/// a fully sandboxed frame — no scripts, no app origin), tables and inline code.
/// Shared by chat bubbles and the inbox run detail.
export default function MessageText({
  text,
  html_height = HTML_FRAME_HEIGHT,
}: {
  text: string;
  /// Height of a live ```html frame (CSS length).
  html_height?: string;
}) {
  const segments = split_segments(text);
  return (
    <div className="msg-body">
      {segments.map((s, i) =>
        s.kind === "code" ? (
          s.lang === PLOT_LANG ? (
            <PlotFence key={i} body={s.body} />
          ) : s.lang === HTML_LANG ? (
            <HtmlFence key={i} body={s.body} height={html_height} />
          ) : (
            <CodeBlock key={i} lang={s.lang} body={s.body} />
          )
        ) : (
          <TextBody key={i} body={s.body} />
        ),
      )}
    </div>
  );
}
