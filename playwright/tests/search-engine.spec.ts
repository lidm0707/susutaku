import { expect, test } from "./fixtures";
import { API, loginToken, ownerCredentials } from "./helpers";

// The mock model also answers SearXNG's `/search?format=json`, so the
// engine switch is tested without internet access.
const MOCK_SEARXNG = "http://mock-model:8992";

test.describe("web search engine", () => {
  test("owner switches to SearXNG, test search shows results; bad URL is refused", async ({
    page,
    request,
  }) => {
    const owner = await ownerCredentials();
    const headers = { Authorization: `Bearer ${await loginToken(owner.username, owner.password)}` };
    await page.goto("/");
    await page.fill('input[placeholder="username"]', owner.username);
    await page.fill('input[placeholder="password"]', owner.password);
    await page.click('button[type="submit"]');
    await page.waitForURL("**/task");

    await page.goto("/settings");
    await page.getByRole("tab", { name: "web search" }).click();
    const section = page.locator('[aria-label="web search"]');
    await section.getByRole("radio", { name: "SearXNG" }).check();

    // a URL without a scheme is rejected by the backend
    await section.getByLabel("SearXNG URL").fill("searx.local");
    await section.getByRole("button", { name: "save & test search" }).click();
    await expect(page.locator(".toast", { hasText: "http(s)://" })).toBeVisible();

    await section.getByLabel("SearXNG URL").fill(MOCK_SEARXNG);
    await section.getByLabel("test query").fill("tokio");
    await section.getByRole("button", { name: "save & test search" }).click();
    await expect(section.getByRole("status")).toHaveText("3 results");
    await expect(section.getByLabel("search results")).toContainText("mock result 1 for tokio");

    const saved = await (await request.get(`${API}/api/settings/search`, { headers })).json();
    expect(saved).toEqual({ engine: "searxng", url: MOCK_SEARXNG, api_key_set: false });

    // back to the default so other runs search as before
    const reset = await request.put(`${API}/api/settings/search`, { headers, data: { engine: "duckduckgo" } });
    expect(reset.ok()).toBeTruthy();
  });
});
