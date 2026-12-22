import { expect, test } from "./fixtures";
import { API, loginToken, ownerCredentials } from "./helpers";

// Approval rounds: a routine run that asks for a permission parks instead of
// being skipped. The Approvals page lists the waiting round; deny closes it
// and the run is recorded as failed. The mock model asks for a FETCH (the
// default policy only asks about it) when the instruction says "park-me:".
const AGENT_NAME_PREFIX = "e2e-approvals-agent";
const ROUTINE_NAME_PREFIX = "e2e-approvals-routine";
const PARK_URL = "https://example.com/park";
const TIMEOUT_MS = 30_000;

test.describe("approval rounds", () => {
  test("a parked routine is listed on the Approvals page; deny moves it to history", async ({
    page,
  }) => {
    const owner = await ownerCredentials();
    const token = await loginToken(owner.username, owner.password);
    const headers = { Authorization: `Bearer ${token}` };
    const suffix = `${Date.now()}`;
    const agentName = `${AGENT_NAME_PREFIX}-${suffix}`;
    const routineName = `${ROUTINE_NAME_PREFIX}-${suffix}`;

    // A default (ask-about-everything) agent, so the run cannot skip the ask.
    const agentRes = await page.request.post(`${API}/api/agents`, {
      headers,
      data: { name: agentName, model: "", persona: "", prompt: "", output: "" },
    });
    expect(agentRes.ok()).toBeTruthy();
    const agent = (await agentRes.json()) as { id: number };
    const routineRes = await page.request.post(`${API}/api/routines`, {
      headers,
      data: {
        name: routineName,
        cron: "0 0 1 1 *",
        agent: agentName,
        instruction: `park-me: read ${PARK_URL}`,
        enabled: false,
        discord_notify: false,
      },
    });
    expect(routineRes.ok()).toBeTruthy();
    const routine = (await routineRes.json()) as { id: number };

    try {
      // ── the run parks ──
      const runRes = await page.request.post(`${API}/api/routines/${routine.id}/run`, {
        headers,
      });
      expect(runRes.status()).toBe(202);
      const run = (await runRes.json()) as { parked: boolean; summary: string };
      expect(run.parked).toBe(true);
      expect(run.summary).toContain("waiting for approval");

      // ── the page lists the round, waiting ──
      await page.goto("/");
      await page.fill('input[placeholder="username"]', owner.username);
      await page.fill('input[placeholder="password"]', owner.password);
      await page.click('button[type="submit"]');
      await page.waitForURL("**/task");
      await page.getByRole("link", { name: "approvals" }).click();
      await page.waitForURL("**/approvals");

      const row = page.locator(".approval-row.pending").filter({ hasText: routineName });
      await expect(row).toBeVisible({ timeout: TIMEOUT_MS });
      await expect(row).toContainText("Fetch");
      await expect(row).toContainText(PARK_URL);
      await expect(page.locator(".approval-status.denied")).toHaveCount(0);

      // ── deny: the round closes and the run is recorded as failed ──
      await row.getByRole("button", { name: "Deny" }).click();
      await expect(page.locator(".approval-row.pending").filter({ hasText: routineName })).toHaveCount(
        0,
        { timeout: TIMEOUT_MS },
      );

      await page.getByRole("radio", { name: "history" }).click();
      const history = page.locator(".approval-row.denied").filter({ hasText: routineName });
      await expect(history).toBeVisible({ timeout: TIMEOUT_MS });
      await expect(history).toContainText(PARK_URL);

      const runsRes = await page.request.get(`${API}/api/routines/${routine.id}/runs`, { headers });
      const runs = (await runsRes.json()) as { runs: { ok: boolean; output: string }[] };
      expect(runs.runs.length).toBe(1);
      expect(runs.runs[0].ok).toBe(false);
      expect(runs.runs[0].output).toContain("approval denied");
    } finally {
      await page.request.delete(`${API}/api/routines/${routine.id}`, { headers });
      await page.request.delete(`${API}/api/agents/${agent.id}`, { headers });
    }
  });
});
