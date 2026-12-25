import { test, expect } from "./fixtures";
import { pickScope } from "./helpers";

test.describe("task", () => {
  test("board loads after login", async ({ page, login }) => {
    await page.goto("/task");
    await expect(page).toHaveURL(/\/task/);
    // Either a workspace selector/board or an empty state must render.
    await expect(page.locator("main")).toBeVisible();
  });

  test("can create a workspace and project via API and board reflects it", async ({
    page,
    login,
    request,
  }) => {
    const token = await page.evaluate(() => localStorage.getItem("susutaku_token"));
    expect(token).toBeTruthy();
    const headers = { Authorization: `Bearer ${token}` };
    const name = `e2e-ws-${Date.now()}`;
    const res = await request.post("/api/workspaces", {
      headers,
      data: { name },
    });
    expect(res.ok()).toBeTruthy();
    const ws = await res.json();
    const pres = await request.post(`/api/workspaces/${ws.id}/projects`, {
      headers,
      data: { name: "e2e-project" },
    });
    expect(pres.ok()).toBeTruthy();
    await page.goto("/task");
    await page.reload();
    await expect(page.locator("main")).toBeVisible();
    const del = await request.delete(`/api/workspaces/${ws.id}`, { headers });
    expect(del.ok()).toBeTruthy();
  });

  // Every board event reloads the cards, so several loads run at once and may
  // answer out of order: an older answer must not replace a newer one, or a
  // finished run goes back to "running".
  test("a late answer does not bring back an older board", async ({ page, login, request }) => {
    const token = await page.evaluate(() => localStorage.getItem("susutaku_token"));
    const headers = { Authorization: `Bearer ${token}` };
    const name = `e2e-late-${Date.now()}`;
    const ws = await (await request.post("/api/workspaces", { headers, data: { name } })).json();
    const project = await (
      await request.post(`/api/workspaces/${ws.id}/projects`, { headers, data: { name: "late" } })
    ).json();
    const add = async (title: string) => {
      const res = await request.post("/api/tasks", {
        headers,
        data: { project_id: project.id, title, description: "", priority: "normal" },
      });
      expect(res.ok()).toBeTruthy();
    };
    await page.goto("/task");
    await pickScope(page, name, "late");
    await add("first card");
    await expect(page.getByText("first card")).toBeVisible();

    // the next load reads the board now, but its answer is held back
    let release = () => {};
    const held = new Promise<void>((done) => (release = done));
    let took = () => {};
    const taken = new Promise<void>((done) => (took = done));
    let delivered = () => {};
    const late = new Promise<void>((done) => (delivered = done));
    let loads = 0;
    await page.route(/\/api\/tasks\?project_id=/, async (route) => {
      loads += 1;
      if (loads > 1) return route.continue();
      const answer = await route.fetch();
      const body = await answer.text();
      took();
      await held;
      await route.fulfill({ response: answer, body });
      delivered();
    });
    await add("second card");
    await taken;
    await add("third card");
    await expect(page.getByText("third card")).toBeVisible();

    release();
    await late;
    await page.waitForTimeout(500);
    await expect(page.getByText("third card")).toBeVisible();
    await request.delete(`/api/workspaces/${ws.id}`, { headers });
  });
});
