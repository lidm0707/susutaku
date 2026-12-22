// Mock of a local OpenAI-compatible model server (llama.cpp / LM Studio)
// for e2e runs: the backend's Local provider calls /v1/models and
// /v1/chat/completions.
// Replies are deterministic so tests never need a real model:
// - prompt offers tools and has no results yet -> one TOOL: line (the backend
//   runs it and comes back with "Tool results:")
// - prompt carries tool results -> final answer with the tool output marker
// - prompt asks to summarize -> fixed MOCK-SUMMARY line (the /compact case)
// - otherwise -> echo of the user message (it is the last line of the prompt)
const http = require("node:http");

const PORT = Number(process.env.MOCK_MODEL_PORT || 8992);
const MODEL_NAME = "e2e-mock";

const TOOL_OFFER_MARKER = "You HAVE web tools";
const TOOL_RESULT_MARKER = "Tool results:";
const SUMMARY_TRIGGER = "summarize";

const TOOL_REPLY = "TOOL: SHELL echo toolcall-ok";
const TOOL_DONE_REPLY = "TOOLCALL-OK: shell tool ran and returned toolcall-ok.";
const SUMMARY_REPLY = "MOCK-SUMMARY: e2e context compacted by the mock model.";
const ECHO_PREFIX = "echo:";

// Scripted "do task:" flow (card+agent flow, pipelines removed): the mock
// walks the same tool sequence a real model would — BOARD_LIST, CARD_FIND,
// CARD_CREATE (or reuse), CARD_AGENT (ALWAYS assign an agent), CARD_RUN —
// driven by the tool results accumulated in the prompt. Steps are keyed on
// the number of "Tool results:" headers (one per round), so no assumption
// about individual tool result wording is needed beyond find-or-create.
const TASK_TRIGGER = "do task:";
const TASK_AGENT_PARAM = "default";
const TASK_OK_PREFIX = "TASK-OK:";

// Approval flow: a routine whose instruction says "park-me:" asks for a
// FETCH (the default policy only asks about it), so the run parks on an
// approval. Once the owner allows it the prompt carries the tool result.
const PARK_TRIGGER = "park-me:";
const PARK_REPLY = "TOOL: FETCH https://example.com/park";
const PARK_OK_PREFIX = "PARKED-OK:";
const PARK_ALLOWED_MARKER = "the owner ALLOWED";

function lastMatch(re, s) {
  const m = [...s.matchAll(new RegExp(re, "g"))].pop();
  return m || null;
}

function taskFlow(prompt) {
  const topic = new RegExp(`${TASK_TRIGGER}\\s*(.+)`, "i").exec(prompt)[1].trim();
  const title = topic.split(/\s+/).slice(0, 6).join(" ");
  const esc = title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  // Every tool round appends its own "Tool results:" header.
  const rounds = (prompt.match(/Tool results:/g) || []).length;
  if (rounds === 0) return "TOOL: BOARD_LIST";
  const markerIdx = prompt.indexOf("Tool results:");
  const results = prompt.slice(markerIdx);
  if (rounds === 1) return `TOOL: CARD_FIND ${title}`;

  const created = lastMatch("card (\\d+) created in project", results);
  const found = lastMatch("card (\\d+) `" + esc + "`", results);
  const cardId = created ? created[1] : found ? found[1] : null;
  if (!cardId) {
    const pid = lastMatch("project (\\d+) `", results);
    return `TOOL: CARD_CREATE ${pid[1]} ${title} | plan: ${topic}`;
  }

  // find-or-create done -> ALWAYS assign an agent, then run it once.
  // (Recurring work is a ROUTINE_CREATE of its own — never built from a card.)
  if (rounds === 2) return `TOOL: CARD_AGENT ${cardId} ${TASK_AGENT_PARAM}`;
  if (rounds === 3) return `TOOL: CARD_RUN ${cardId}`;
  return `${TASK_OK_PREFIX} task stored on card ${cardId}: ${title}`;
}

const STATS = {
  prompt_tokens: 8,
  prompt_secs: 0.01,
  decode_tokens: 4,
  decode_secs: 0.02,
};

// MCP flow: when the prompt offers MCP tools and the user says "use mcp",
// call the e2e server's tool once, then report what came back.
const MCP_OFFER_MARKER = "tools from connected MCP servers";
const MCP_TRIGGER = "use mcp";
const MCP_REPLY = 'TOOL: MCP susu.web_search {"query": "e2e mcp"}';
const MCP_OK_PREFIX = "MCP-OK:";

const HTTP_OK = 200;

function replyFor(prompt) {
  // Approval flow first: its replies must win over the generic tool reply.
  if (prompt.toLowerCase().includes(PARK_TRIGGER)) {
    if (prompt.includes(PARK_ALLOWED_MARKER) && prompt.includes(TOOL_RESULT_MARKER)) {
      return `${PARK_OK_PREFIX} the allowed fetch ran after approval.`;
    }
    return PARK_REPLY;
  }
  if (prompt.includes(MCP_OFFER_MARKER) && prompt.toLowerCase().includes(MCP_TRIGGER)) {
    if (!prompt.includes(TOOL_RESULT_MARKER)) return MCP_REPLY;
    const after = prompt.split(TOOL_RESULT_MARKER).pop() || "";
    return `${MCP_OK_PREFIX} ${after.trim().split("\n")[0].slice(0, 120)}`;
  }
  if (prompt.includes(TOOL_OFFER_MARKER) && !prompt.includes(TOOL_RESULT_MARKER)) {
    return prompt.toLowerCase().includes(TASK_TRIGGER)
      ? "TOOL: BOARD_LIST"
      : TOOL_REPLY;
  }
  if (prompt.includes(TOOL_RESULT_MARKER)) {
    if (prompt.toLowerCase().includes(TASK_TRIGGER)) return taskFlow(prompt);
    return TOOL_DONE_REPLY;
  }
  if (prompt.toLowerCase().includes(SUMMARY_TRIGGER)) {
    return SUMMARY_REPLY;
  }
  // Contexted (tools-off) prompts echo the [context: …] line, so e2e can
  // assert the send path. The context line is located anywhere in the prompt:
  // instructions (plot fence etc.) precede it.
  if (prompt.includes("[context:")) {
    const line =
      prompt.split("\n").find((l) => l.trim().startsWith("[context:")) || "";
    return `${ECHO_PREFIX} ${line.trim()}`;
  }
  const lastLine = prompt.trim().split("\n").pop() || "";
  return `${ECHO_PREFIX} ${lastLine}`;
}

function readBody(req) {
  return new Promise((resolve, reject) => {
    let raw = "";
    req.on("data", (chunk) => {
      raw += chunk;
    });
    req.on("end", () => resolve(raw));
    req.on("error", reject);
  });
}

function sendJson(res, body) {
  const payload = JSON.stringify(body);
  res.writeHead(HTTP_OK, { "content-type": "application/json" });
  res.end(payload);
}

// OpenAI-compatible surface, like llama.cpp's llama-server or LM Studio:
// GET /v1/models, POST /v1/chat/completions (non-streamed).
const server = http.createServer(async (req, res) => {
  if (req.method === "GET" && req.url === "/v1/models") {
    sendJson(res, {
      object: "list",
      data: [{ id: MODEL_NAME, object: "model", owned_by: "mock" }],
    });
    return;
  }
  // SearXNG-compatible search for e2e: GET /search?q=…&format=json
  if (req.method === "GET" && req.url.startsWith("/search?")) {
    const q = new URL(req.url, "http://mock").searchParams.get("q") || "";
    sendJson(res, {
      results: [1, 2, 3].map((i) => ({
        title: `mock result ${i} for ${q}`,
        url: `https://example.com/${i}`,
        content: `snippet ${i}`,
      })),
    });
    return;
  }
  if (req.method === "POST" && req.url === "/v1/chat/completions") {
    const body = JSON.parse((await readBody(req)) || "{}");
    const messages = Array.isArray(body.messages) ? body.messages : [];
    const prompt = String(messages.length ? messages[messages.length - 1].content || "" : "");
    const text = replyFor(prompt);
    sendJson(res, {
      id: "chatcmpl-mock",
      object: "chat.completion",
      model: body.model || MODEL_NAME,
      choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }],
      usage: {
        prompt_tokens: STATS.prompt_tokens,
        completion_tokens: STATS.decode_tokens,
        total_tokens: STATS.prompt_tokens + STATS.decode_tokens,
      },
    });
    return;
  }
  res.writeHead(404, { "content-type": "text/plain" });
  res.end("not found");
});

server.listen(PORT, () => {
  process.stdout.write(`mock model server on :${PORT}\n`);
});
