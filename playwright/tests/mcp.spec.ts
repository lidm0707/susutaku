import { expect, test } from "./fixtures";
import { API, loginToken, ownerCredentials } from "./helpers";

// A real MCP server ships in the backend image: susutaku's own stdio bridge
// (tools fetch, web_search, create_card). The mock model calls
// `TOOL: MCP susu.web_search {...}` when the user says "use mcp".
const SERVER = "susu";
const SERVER_COMMAND = "/usr/local/bin/susutaku-mcp";
const MOCK_MODEL = "e2e-mock";
const AGENT_NAME_PREFIX = "e2e-mcp-agent";
const MCP_OK_MARKER = "MCP-OK:";
const TIMEOUT_MS = 20_000;

test.describe("MCP connections", () => {
  test("owner adds a stdio server in Settings; chat calls its tool after approval", async ({
    page,
    request,
  }) => {
    const owner = await ownerCredentials();
    const token = await loginToken(owner.username, owner.password);
    const headers = { Authorization: `Bearer ${token}` };
    // start clean: the DB and setting.json persist across runs
    await request.delete(`${API}/api/mcp/servers/${SERVER}`, { headers });

    await page.goto("/");
    await page.fill('input[placeholder="username"]', owner.username);
    await page.fill('input[placeholder="password"]', owner.password);
    await page.click('button[type="submit"]');
    await page.waitForURL("**/task");

    // ── Settings → connections: add the server, see its tools ──
    await page.goto("/settings");
    await page.getByRole("tab", { name: "connections" }).click();
    const section = page.locator('[aria-label="mcp connections"]');
    await section.getByRole("button", { name: "add server" }).click();
    await section.getByRole("textbox", { name: /^name/ }).fill(SERVER);
    await section.getByRole("textbox", { name: "command" }).fill(SERVER_COMMAND);
    await section.getByRole("button", { name: "save & connect" }).click();
    const card = section.locator(`[aria-label="mcp server ${SERVER}"]`);
    await expect(card.getByRole("status")).toContainText("connected · 3 tools", { timeout: TIMEOUT_MS });
    await expect(card.getByLabel(`${SERVER} tools`)).toContainText("web_search");

    // ── an agent with no Mcp rule: the call asks first ──
    const agents = (await (await request.get(`${API}/api/agents`, { headers })).json()) as {
      id: number;
      name: string;
    }[];
    for (const a of agents.filter((a) => a.name.startsWith(AGENT_NAME_PREFIX))) {
      await request.delete(`${API}/api/agents/${a.id}`, { headers });
    }
    const agentName = `${AGENT_NAME_PREFIX}-${Date.now()}`;
    const created = await request.post(`${API}/api/agents`, {
      headers,
      data: {
        name: agentName,
        model: `local:${MOCK_MODEL}`,
        persona: "",
        prompt: "",
        output: "",
        allowed_tools: ["mcp", "board"],
        permissions: { mode: "default", allow: ["Board"], ask: [], deny: [] },
      },
    });
    expect(created.ok()).toBeTruthy();

    await page.goto("/task");
    await page.click("button[aria-label='toggle chat']");
    const dialog = page.locator('[role="dialog"]');
    await expect(dialog).toBeVisible();
    await dialog.locator('button[title="choose agent(s)"]').click();
    const items = dialog.locator('[role="menuitemcheckbox"]');
    for (let i = 0; i < (await items.count()); i++) {
      const item = items.nth(i);
      const checked = (await item.getAttribute("aria-checked")) === "true";
      const isTarget = (await item.textContent())?.includes(agentName) ?? false;
      if (checked !== isTarget) await item.click();
    }
    await dialog.locator('button[title="choose agent(s)"]').click();
    await dialog.locator('select[title="web search mode"]').selectOption("auto");
    await dialog.getByPlaceholder(/message the agent/i).fill("please use mcp to look this up");
    await dialog.locator('form button[type="submit"]').click();

    const prompt = dialog.locator('[aria-label="approval needed"]');
    await expect(prompt).toBeVisible({ timeout: TIMEOUT_MS });
    await expect(prompt).toContainText(`${SERVER}:web_search`);
    await expect(prompt.getByRole("button", { name: /Always allow/ })).toContainText(
      `Mcp(${SERVER}:web_search)`,
    );
    await prompt.getByRole("button", { name: "Allow once" }).click();

    // the tool ran on the MCP server and its result went back to the model
    const reply = page.locator(".bubble.assistant p", { hasText: MCP_OK_MARKER });
    await expect(reply).toBeVisible({ timeout: TIMEOUT_MS });
    await page.screenshot({ path: "screenshots/mcp-chat.png" });

    await page.goto("/settings");
    await page.getByRole("tab", { name: "connections" }).click();
    await expect(page.locator(`[aria-label="mcp server ${SERVER}"]`)).toBeVisible();
    await page.screenshot({ path: "screenshots/mcp-connections.png", fullPage: true });
  });
});
