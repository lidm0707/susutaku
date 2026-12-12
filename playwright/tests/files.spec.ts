// Workspace file manager (/files): the page shows the directory the backend
// runs in — the same tree the OS file manager and the IDE show. Every step is
// checked on disk, both ways: UI → disk and disk → UI.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test, expect } from "./fixtures";
import type { Page } from "@playwright/test";
import { API, loginToken, seedUser } from "./helpers";

test.describe("files", () => {
  test.describe.configure({ mode: "serial" });

  let token: string;
  let dir: string;
  // The managed root as the backend reports it — not this test's cwd.
  let root = "";
  let onDisk = "";
  const api = (path: string) => `${API}${path}`;

  const row = (page: Page, name: string) => page.locator("tr", { has: page.locator(".files-name", { hasText: new RegExp(`^${name}$`) }) });
  const openFolder = async (page: Page, name: string) => {
    await page.locator(".files-name", { hasText: new RegExp(`^${name}$`) }).click();
    await expect(page.locator(".files-crumbs button[aria-current='page']")).toHaveText(name);
  };

  test.beforeAll(async () => {
    // The login fixture seeds the user per test; the cleanup token needs it now.
    await seedUser();
    token = await loginToken();
    dir = `e2e-files-${Date.now()}`;
    const res = await fetch(api("/api/files"), { headers: { Authorization: `Bearer ${token}` } });
    root = ((await res.json()) as { root: string }).root;
    onDisk = join(root, dir);
  });

  test.afterAll(async () => {
    // The folder is renamed midway, so a failed assertion can leave either name.
    for (const name of [dir, `${dir}-renamed`]) {
      await fetch(api(`/api/files?path=${encodeURIComponent(name)}`), { method: "DELETE", headers: { Authorization: `Bearer ${token}` } });
    }
  });

  test("lists the workspace and hides secret files", async ({ page, login }) => {
    await login;
    await page.click('nav[aria-label="main navigation"] a[aria-label="files"]');
    await expect(page).toHaveURL(/\/files$/);
    await expect(page.getByRole("heading", { name: "files" })).toBeVisible();
    // The real workspace, as the OS and the IDE show it.
    await expect(page.locator("main > header .sub")).toContainText("susutaku");
    await expect(row(page, "backend")).toBeVisible();
    await expect(row(page, "crates")).toBeVisible();
    await expect(page.locator(".files-name", { hasText: /^\.env$/ })).toHaveCount(0);
    await expect(page.locator(".files-name", { hasText: /^setting\.json$/ })).toHaveCount(0);
  });

  test("new folder, upload and a file written on disk all show up", async ({ page, login }) => {
    await login;
    await page.click('nav[aria-label="main navigation"] a[aria-label="files"]');

    await page.click('button:has-text("new folder")');
    await page.fill('[role="dialog"] input', dir);
    await page.click('[role="dialog"] button[type="submit"]');
    await expect(row(page, dir)).toBeVisible();
    expect(existsSync(onDisk)).toBe(true);

    await openFolder(page, dir);
    await page.setInputFiles('input[type="file"]', {
      name: "note.md",
      mimeType: "text/markdown",
      buffer: Buffer.from("# from the web ui\n"),
    });
    await expect(row(page, "note.md")).toBeVisible();
    expect(readFileSync(join(onDisk, "note.md"), "utf8")).toBe("# from the web ui\n");

    // The other direction: the IDE / OS writes a file, refresh shows it.
    const written = join(onDisk, "from-ide.txt");
    writeFileSync(written, "written by the os");
    expect(existsSync(written)).toBe(true);
    await page.click('button[aria-label="refresh"]');
    await expect(row(page, "from-ide.txt")).toBeVisible();
  });

  test("a text file opens in a preview and a folder is renamed and deleted", async ({ page, login }) => {
    await login;
    await page.click('nav[aria-label="main navigation"] a[aria-label="files"]');
    await openFolder(page, dir);

    await page.locator(".files-name", { hasText: /^note\.md$/ }).click();
    const preview = page.locator('[role="dialog"]', { has: page.locator("h2", { hasText: "note.md" }) });
    await expect(preview.locator(".files-preview")).toHaveText("# from the web ui");
    await preview.locator('button[aria-label="close"]').click();

    // Back to the root, rename the folder through its row action.
    await page.click('.files-crumbs button:has-text("workspace")');
    await row(page, dir).locator('button[title="rename"]').click();
    await page.fill('[role="dialog"] input', `${dir}-renamed`);
    await page.click('[role="dialog"] button[type="submit"]');
    await expect(row(page, `${dir}-renamed`)).toBeVisible();
    const renamedDisk = `${onDisk}-renamed`;
    expect(existsSync(renamedDisk)).toBe(true);
    expect(existsSync(onDisk)).toBe(false);

    page.once("dialog", (d) => void d.accept());
    await row(page, `${dir}-renamed`).locator('button[title="delete"]').click();
    await expect(row(page, `${dir}-renamed`)).toHaveCount(0);
    expect(existsSync(renamedDisk)).toBe(false);
  });
});
