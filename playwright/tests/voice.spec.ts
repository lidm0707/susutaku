import type { Page } from "@playwright/test";
import { expect, test } from "./fixtures";
import { e2eCredentials, seedUser } from "./helpers";

// susutaku's voice: files shipped with the UI, one line at a time, choices
// kept in the browser. `play` is replaced: a line "sounds" until the test
// ends it, so nothing depends on how long a file is.

interface FakeNote {
  id: number;
  status: "ok" | "failed";
}

async function setup(page: Page): Promise<{ notes: FakeNote[] }> {
  const server = { notes: [{ id: 1, status: "ok" }] as FakeNote[] };
  await page.addInitScript(() => {
    const w = window as unknown as { played: string[]; end_line: () => void };
    w.played = [];
    let playing: HTMLMediaElement | null = null;
    HTMLMediaElement.prototype.play = function (this: HTMLMediaElement) {
      if (playing) w.played.push("OVERLAP");
      playing = this;
      w.played.push(new URL(this.src).pathname);
      return Promise.resolve();
    };
    HTMLMediaElement.prototype.pause = () => {
      playing = null;
    };
    w.end_line = () => {
      const el = playing;
      playing = null;
      el?.dispatchEvent(new Event("ended"));
    };
  });
  await page.route(/\/api\/notifications(\?.*)?$/, (route) =>
    route.fulfill({
      json: server.notes.map((n) => ({
        kind: "card_run",
        card_id: 1,
        routine_id: null,
        title: "voice",
        summary: "",
        read: false,
        created_at: new Date().toISOString(),
        ...n,
      })),
    }),
  );
  await page.route(/\/api\/approvals\/inbox$/, (route) => route.fulfill({ json: [] }));
  await page.route(/\/api\/runs\/active$/, (route) => route.fulfill({ json: [] }));
  return server;
}

async function log_in(page: Page): Promise<void> {
  const { username, password } = e2eCredentials();
  await page.goto("/");
  await page.fill('input[placeholder="username"]', username);
  await page.fill('input[placeholder="password"]', password);
  await page.click('button[type="submit"]');
  await page.waitForURL("**/task");
}

const played = (page: Page) => page.evaluate(() => (window as unknown as { played: string[] }).played);
const end_line = (page: Page) => page.evaluate(() => (window as unknown as { end_line: () => void }).end_line());

test.describe("voice", () => {
  test.beforeAll(seedUser);

  test("greets, then speaks about new results only, never two at once", async ({ page }) => {
    const server = await setup(page);
    const inbox = page.waitForResponse(/\/api\/notifications/);
    await log_in(page);
    await expect(page.locator(".voice-caption")).toContainText("Susutaku");
    await inbox;
    expect(await played(page)).toEqual(["/voice/en/greeting.mp3"]);

    // both arrive while the greeting still sounds: the failure waits its turn
    server.notes = [{ id: 3, status: "failed" }, { id: 2, status: "ok" }, ...server.notes];
    await page.waitForResponse(/\/api\/notifications/);
    await page.waitForResponse(/\/api\/notifications/);
    expect(await played(page)).toEqual(["/voice/en/greeting.mp3"]);
    await end_line(page);
    await expect.poll(() => played(page)).toEqual(["/voice/en/greeting.mp3", "/voice/en/run_failed.mp3"]);
    await end_line(page);
    await expect(page.locator(".voice-caption")).toHaveCount(0);
  });

  test("language, volume and mute are remembered", async ({ page }) => {
    const server = await setup(page);
    await log_in(page);
    const inbox = page.waitForResponse(/\/api\/notifications/);
    await page.goto("/settings?tab=voice");
    await inbox;
    await page.getByRole("radio", { name: "ไทย" }).check();
    await page.getByRole("slider", { name: "volume" }).fill("40");
    await page.getByRole("button", { name: "play: a run finishes" }).click();
    expect(await played(page)).toEqual(["/voice/th/run_finished.mp3"]);
    await expect(page.locator(".voice-caption")).toContainText("เสร็จแล้ว");

    // listening to a line does not silence the real event right after it
    await end_line(page);
    server.notes = [{ id: 2, status: "ok" }, ...server.notes];
    await expect.poll(async () => (await played(page)).length, { timeout: 15_000 }).toBe(2);

    // muting stops the line that is playing
    await page.getByRole("switch", { name: /voice/ }).click();
    await expect(page.locator(".voice-caption")).toHaveCount(0);

    await page.reload();
    await expect(page.getByRole("switch", { name: /voice/ })).toHaveAttribute("aria-checked", "false");
    await expect(page.getByRole("radio", { name: "ไทย" })).toBeChecked();
    await expect(page.getByRole("slider", { name: "volume" })).toHaveValue("40");
    await expect(page.getByRole("button", { name: "play: a run finishes" })).toBeDisabled();
  });

  test("every line is a real audio file", async ({ page }) => {
    for (const lang of ["en", "th"]) {
      for (const line of ["greeting", "run_started", "run_finished", "run_failed", "needs_approval"]) {
        const res = await page.request.get(`/voice/${lang}/${line}.mp3`);
        expect(res.ok()).toBeTruthy();
        // a missing file would come back as the app's index.html
        expect(res.headers()["content-type"], `${lang}/${line}`).toContain("audio/");
      }
    }
  });
});
