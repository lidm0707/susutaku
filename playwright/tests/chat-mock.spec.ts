import { type APIRequestContext } from "@playwright/test";
import { expect, test } from "./fixtures";
import { API, loginToken } from "./helpers";

// Runs only against the backend-in-container stack with the mock model:
//   docker compose -f docker/compose/playwright-backend.yml up --build --exit-code-from playwright
const MOCK_MODEL = "e2e-mock";
const TOOL_DONE_MARKER = "TOOLCALL-OK";
const TOOL_OUTPUT = "toolcall-ok";
const SUMMARY_MARKER = "MOCK-SUMMARY:";
const CHAT_TIMEOUT_MS = 20_000;
const AGENT_NAME_PREFIX = "e2e-agent";
const SANDBOX_AGENT_NAME = "e2e-sandbox-agent";
const AGENT_OUTPUT_MARKER = "agent-run-ok";
const TASK_CONTEXT = "[context: user is currently on the task page]";
const TASK_OK_MARKER = "TASK-OK:";
/// Agents are deny-by-default (Claude Code-style): these run unasked.
const BOARD_ALLOW = ["Board", "Card", "Routine", "Search"];

test.skip(
  process.env.E2E_MOCK_MODEL !== "1",
  "needs the mock-model backend stack (docker/compose/playwright-backend.yml)",
);

// Nested podman inside the backend container needs either kernel overlay
// mounts or /dev/fuse; some Docker VMs (e.g. macOS) provide neither, so the
// sandbox image cannot be built there. Those stacks set E2E_SKIP_SANDBOX=1.
const SANDBOX_AVAILABLE = process.env.E2E_SKIP_SANDBOX !== "1";

async function mockChat(request: APIRequestContext, body: object) {
  const headers = { Authorization: `Bearer ${await loginToken()}` };
  return request.post(`${API}/api/chat`, { headers, data: body });
}

// The chat modal only sends when an agent is selected; an agent whose model
// matches the mock model makes the modal post to /api/chat directly.
async function seedChatAgent(
  request: APIRequestContext,
  allow: string[] = BOARD_ALLOW,
  model: string = MOCK_MODEL,
): Promise<string> {
  const token = await loginToken();
  const headers = { Authorization: `Bearer ${token}` };
  // The DB persists across runs (E2E_SKIP_DB_LIFECYCLE=1); stale seeded agents
  // would pile up and the modal would send one message per selected agent.
  const existing = (await (await request.get(`${API}/api/agents`, { headers })).json()) as {
    id: number;
    name: string;
  }[];
  for (const a of existing.filter((a) => a.name.startsWith(AGENT_NAME_PREFIX))) {
    await request.delete(`${API}/api/agents/${a.id}`, { headers });
  }
  const name = `${AGENT_NAME_PREFIX}-${Date.now()}`;
  const res = await request.post(`${API}/api/agents`, {
    headers,
    data: {
      name,
      model,
      persona: "",
      prompt: "",
      output: "",
      permissions: { mode: "default", allow, ask: [], deny: [] },
    },
  });
  expect(res.ok()).toBeTruthy();
  return name;
}

async function selectAgent(page: import("@playwright/test").Page, name: string) {
  const dialog = page.locator('[role="dialog"]');
  await dialog.locator('button[title="choose agent(s)"]').click();
  // Menu items read "<name> · <model>". Enforce exactly one selection: the
  // modal sends one message per selected agent, so any extra checked agent
  // (auto-selected on open) would produce duplicate reply bubbles.
  const items = dialog.locator('[role="menuitemcheckbox"]');
  const count = await items.count();
  for (let i = 0; i < count; i++) {
    const item = items.nth(i);
    const checked = (await item.getAttribute("aria-checked")) === "true";
    const isTarget = (await item.textContent())?.includes(name) ?? false;
    if (checked !== isTarget) await item.click();
  }
  await dialog.locator('button[title="choose agent(s)"]').click();
  // The focus toggle is OFF by default (bare message); these specs assert the
  // context-prefixed echo, so turn it on.
  const focus = dialog.locator('button[aria-label="toggle page focus context"]');
  if ((await focus.getAttribute("aria-pressed")) === "false") await focus.click();
}

async function openChatModal(page: import("@playwright/test").Page) {
  await page.goto("/task");
  await page.click("button[aria-label='toggle chat']");
  const dialog = page.locator('[role="dialog"]');
  await expect(dialog).toBeVisible();
  return dialog;
}

test.describe("chat against the mock model (backend in container)", () => {
  test("local provider lists the mock model and selects it", async ({ request }) => {
    // the Local provider reads /v1/models from the OpenAI-compatible server
    const headers = { Authorization: `Bearer ${await loginToken()}` };
    const res = await request.get(`${API}/api/models`, { headers });
    expect(res.ok()).toBeTruthy();
    const models = (await res.json()) as { name: string; selected: boolean }[];
    expect(models.some((m) => m.name === MOCK_MODEL)).toBe(true);
    const sel = await request.post(`${API}/api/models/select`, { headers, data: { name: MOCK_MODEL } });
    expect(sel.ok()).toBeTruthy();
    const after = (await (await request.get(`${API}/api/models`, { headers })).json()) as { name: string; selected: boolean }[];
    expect(after.find((m) => m.name === MOCK_MODEL)?.selected).toBe(true);
  });

  test("chat ui sends a message and shows the mock echo reply", async ({
    page,
    login,
    request,
  }) => {
    const agentName = await seedChatAgent(request);
    const dialog = await openChatModal(page);
    await selectAgent(page, agentName);
    // Plain chat (tools off): the mock echoes the contexted first line back.
    await dialog.locator('select[title="web search mode"]').selectOption("off");
    await dialog.getByPlaceholder(/message the agent/i).fill("hello mock");
    await dialog.locator('form button[type="submit"]').click();

    const reply = page.locator(".bubble.assistant p", {
      hasText: `echo: ${TASK_CONTEXT}`,
    });
    await expect(reply).toBeVisible({ timeout: CHAT_TIMEOUT_MS });
  });

  test("a provider:model agent (local:e2e-mock) chats through the provider registry", async ({
    page,
    login,
    request,
  }) => {
    const agentName = await seedChatAgent(request, BOARD_ALLOW, `local:${MOCK_MODEL}`);
    const dialog = await openChatModal(page);
    await selectAgent(page, agentName);
    await dialog.locator('select[title="web search mode"]').selectOption("off");
    await dialog.getByPlaceholder(/message the agent/i).fill("hello registry");
    await dialog.locator('form button[type="submit"]').click();
    const reply = page.locator(".bubble.assistant p", { hasText: `echo: ${TASK_CONTEXT}` });
    await expect(reply).toBeVisible({ timeout: CHAT_TIMEOUT_MS });
  });

  test("chat ui runs the toolcall round (TOOL: SHELL via backend sandbox)", async ({
    page,
    login,
    request,
  }) => {
    test.skip(!SANDBOX_AVAILABLE, "nested podman sandbox unusable on this docker VM");
    const agentName = await seedChatAgent(request, [...BOARD_ALLOW, "Shell"]);
    const dialog = await openChatModal(page);
    await selectAgent(page, agentName);
    // Auto mode: the mock answers with TOOL: SHELL echo toolcall-ok, the
    // backend runs it inside its sandbox and the mock then answers with the
    // marker.
    await dialog.locator('select[title="web search mode"]').selectOption("auto");
    await dialog.getByPlaceholder(/message the agent/i).fill("what can you do?");
    await dialog.locator('form button[type="submit"]').click();

    const reply = page.locator(".bubble.assistant p", {
      hasText: TOOL_DONE_MARKER,
    });
    await expect(reply).toBeVisible({ timeout: CHAT_TIMEOUT_MS });
    await expect(reply).toContainText(TOOL_OUTPUT);
  });

  test("a tool call the policy asks about waits for approval; deny refuses it", async ({
    page,
    login,
    request,
  }) => {
    // Shell is not allowed: the mock's TOOL: SHELL call must stop for a human.
    const agentName = await seedChatAgent(request, BOARD_ALLOW);
    const dialog = await openChatModal(page);
    await selectAgent(page, agentName);
    await dialog.locator('select[title="web search mode"]').selectOption("auto");
    await dialog.getByPlaceholder(/message the agent/i).fill("what can you do?");
    await dialog.locator('form button[type="submit"]').click();

    const prompt = dialog.locator('[aria-label="approval needed"]');
    await expect(prompt).toBeVisible({ timeout: CHAT_TIMEOUT_MS });
    await expect(prompt).toContainText(`echo ${TOOL_OUTPUT}`);
    await expect(prompt.getByRole("button", { name: /Always allow/ })).toContainText(
      `Shell(echo ${TOOL_OUTPUT})`,
    );
    // the dock's "waiting on you" badge counts the parked call
    await expect(page.locator(".inbox-count")).toHaveText("1", { timeout: CHAT_TIMEOUT_MS });
    await expect(prompt).toContainText("No rule allows Shell");
    await prompt.getByRole("button", { name: "Deny" }).click();
    await expect(prompt).toBeHidden();

    // the turn finishes without running the shell; the trace says why
    const trace = dialog.locator(".tool-trace").last();
    await expect(trace).toContainText("user denied", { timeout: CHAT_TIMEOUT_MS });
  });

  test("summarize (compact) requests get the mock summary reply", async ({
    request,
  }) => {
    const token = await loginToken();
    const headers = { Authorization: `Bearer ${token}` };
    const longContext = "context ".repeat(200);
    const res = await mockChat(request, {
      headers,
      message: `summarize this context: ${longContext}`,
      max_tokens: 64,
      search: "off",
    });
    expect(res.ok()).toBeTruthy();
    const body = (await res.json()) as { reply: string };
    expect(body.reply.startsWith(SUMMARY_MARKER)).toBe(true);
  });

  test("chat walks the do-task flow into a card (find-or-create, agent, run)", async ({
    page,
    login,
    request,
  }) => {
    const agentName = await seedChatAgent(request);
    const dialog = await openChatModal(page);
    await selectAgent(page, agentName);
    const topic = `moon harvest ${Date.now()}`;
    // Auto mode: the tool loop only runs when the mode allows tools.
    await dialog.locator('select[title="web search mode"]').selectOption("auto");
    await dialog.getByPlaceholder(/message the agent/i).fill(`please do task: ${topic}`);
    await dialog.locator('form button[type="submit"]').click();

    // The mock model walks BOARD_LIST -> CARD_FIND -> CARD_CREATE ->
    // CARD_AGENT -> CARD_RUN, one tool line per round.
    const reply = page.locator(".bubble.assistant p", { hasText: TASK_OK_MARKER });
    await expect(reply).toBeVisible({ timeout: CHAT_TIMEOUT_MS });

    // The card exists exactly once.
    const token = await loginToken();
    const headers = { Authorization: `Bearer ${token}` };
    const workspaces = (await (await request.get(`${API}/api/workspaces`, { headers })).json()) as {
      id: number;
    }[];
    const cards: { id: number; title: string; project_id: number | null }[] = [];
    for (const ws of workspaces) {
      const projects = (await (
        await request.get(`${API}/api/workspaces/${ws.id}/projects`, { headers })
      ).json()) as { id: number }[];
      for (const p of projects) {
        const list = (await (
          await request.get(`${API}/api/task/cards?project_id=${p.id}`, { headers })
        ).json()) as typeof cards;
        cards.push(...list);
      }
    }
    const mine = cards.filter((c) => c.title === topic);
    expect(mine).toHaveLength(1);

    // Saying the same task again must reuse the card, not duplicate it.
    await dialog.getByPlaceholder(/message the agent/i).fill(`please do task: ${topic}`);
    await dialog.locator('form button[type="submit"]').click();
    await expect(page.locator(".bubble.assistant p", { hasText: TASK_OK_MARKER }).last()).toBeVisible({
      timeout: CHAT_TIMEOUT_MS,
    });
    const again = cards.filter((c) => c.title === topic);
    expect(again).toHaveLength(1);
  });

  test("an agent can be spawned and run inside that backend", async ({
    request,
  }) => {
    test.skip(!SANDBOX_AVAILABLE, "nested podman sandbox unusable on this docker VM");
    const headers = { Authorization: `Bearer ${await loginToken()}` };
    const res = await request.post(`${API}/api/manager/agents`, {
      headers,
      data: { agent: SANDBOX_AGENT_NAME },
    });
    expect(res.ok()).toBeTruthy();
    const spawned = (await res.json()) as { agent: string; work_tree: string };
    expect(spawned.agent).toBe(SANDBOX_AGENT_NAME);
    expect(spawned.work_tree).toBeTruthy();

    const run = await request.post(
      `${API}/api/manager/agents/${SANDBOX_AGENT_NAME}/run`,
      { headers, data: { cmd: `echo ${AGENT_OUTPUT_MARKER}` } }
    );
    expect(run.ok()).toBeTruthy();
    const done = (await run.json()) as { output: string };
    expect(done.output).toContain(AGENT_OUTPUT_MARKER);
  });
});
