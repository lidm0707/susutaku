import { useEffect, useRef, useState, type ReactNode } from "react";
import { Check, Code2, Copy, Eye } from "lucide-react";
import GraphView from "./GraphView.tsx";
import { parse_plot_spec } from "../features/graph.js";

const HTML_LANG = "html";
/// Default live ```html frame height (chat bubbles).
const HTML_FRAME_HEIGHT = "220px";

/// A reply-enabled page runs scripts and forms, still in an opaque origin
/// (no `allow-same-origin`): it can't read the app's token or call the API.
const REPLY_SANDBOX = "allow-scripts allow-forms allow-modals";
/// postMessage tag of a page reply.
const REPLY_TAG = "susutaku:reply";
/// Injected into reply-enabled pages: `susutaku.reply(value)`, and every form
/// submit is sent as its fields instead of navigating.
const REPLY_BRIDGE = `<script>(function(){
function send(v){parent.postMessage({tag:${JSON.stringify(REPLY_TAG)},value:v},"*")}
window.susutaku={reply:send};
document.addEventListener("submit",function(e){e.preventDefault();var o={};
new FormData(e.target).forEach(function(v,k){o[k]=String(v)});send(o)},true);
})();</script>`;
/// A whole HTML document (no fence) counts as one ```html block.
const WHOLE_DOC_RE = /^\s*<(!doctype html|html)[\s>]/i;

/// Text form of a page reply: strings as-is, anything else as pretty JSON.
function reply_text(value: unknown): string {
  return typeof value === "string" ? value : JSON.stringify(value, null, 2);
}

const FENCE_RE = /```([a-zA-Z0-9_-]*)\n?([\s\S]*?)(?:```|$)/g;
const INLINE_RE = /`([^`\n]+)`|\*\*(?=\S)([^\n]*?\S)\*\*/g;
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
          <tr>{head.map((c, j) => <th key={j}><InlineRuns body={c} /></th>)}</tr>
        </thead>
        <tbody>
          {body.map((r, j) => (
            <tr key={j}>{r.map((c, k) => <td key={k}><InlineRuns body={c} /></td>)}</tr>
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

/// `code` and **bold** inside a line; bold may hold code. Unclosed marks stay text.
export function InlineRuns({ body }: { body: string }) {
  const parts: ReactNode[] = [];
  let last = 0;
  for (const m of body.matchAll(INLINE_RE)) {
    const [mark, code, bold] = m;
    if (m.index > last) parts.push(body.slice(last, m.index));
    parts.push(
      code !== undefined ? (
        <code key={m.index}>{code}</code>
      ) : (
        <strong key={m.index}>
          <InlineRuns body={bold} />
        </strong>
      ),
    );
    last = m.index + mark.length;
  }
  if (last < body.length) parts.push(body.slice(last));
  return <>{parts}</>;
}

function InlineText({ body }: { body: string }) {
  return (
    <p>
      <InlineRuns body={body} />
    </p>
  );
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

function HtmlFence({
  body,
  height,
  on_reply,
}: {
  body: string;
  height: string;
  on_reply?: (text: string) => void;
}) {
  const [raw, set_raw] = useState(false);
  const frame = useRef<HTMLIFrameElement>(null);
  useEffect(() => {
    if (!on_reply) return;
    const on_msg = (e: MessageEvent) => {
      if (e.source !== frame.current?.contentWindow) return;
      const data = e.data as { tag?: string; value?: unknown } | null;
      if (data?.tag === REPLY_TAG) on_reply(reply_text(data.value));
    };
    window.addEventListener("message", on_msg);
    return () => window.removeEventListener("message", on_msg);
  }, [on_reply]);
  return (
    <div className="msg-code msg-html">
      <div className="msg-code-head">
        <span>{HTML_LANG}{on_reply ? " · interactive — submitting replies to the agent" : ""}</span>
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
          ref={frame}
          className="msg-html-frame"
          sandbox={on_reply ? REPLY_SANDBOX : ""}
          srcDoc={on_reply ? REPLY_BRIDGE + body : body}
          title="html preview"
          style={{ height }}
        />
      )}
    </div>
  );
}

/// Renders model output: fenced code, ```plot charts, ```html pages (live, in
/// a fully sandboxed frame — no scripts, no app origin), tables, inline code and bold.
/// With `on_reply`, pages run scripts/forms and a submit is handed back.
/// Shared by chat bubbles, the inbox run detail and the routine view.
export default function MessageText({
  text,
  html_height = HTML_FRAME_HEIGHT,
  on_reply,
}: {
  text: string;
  /// Height of a live ```html frame (CSS length).
  html_height?: string;
  /// Called with what a page submitted (form fields as JSON, or text).
  on_reply?: (text: string) => void;
}) {
  const segments = WHOLE_DOC_RE.test(text)
    ? [{ kind: "code" as const, lang: HTML_LANG, body: text }]
    : split_segments(text);
  return (
    <div className="msg-body">
      {segments.map((s, i) =>
        s.kind === "code" ? (
          s.lang === PLOT_LANG ? (
            <PlotFence key={i} body={s.body} />
          ) : s.lang === HTML_LANG ? (
            <HtmlFence key={i} body={s.body} height={html_height} on_reply={on_reply} />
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
