// Workspace file manager (/files): the page shows the directory the backend
// runs in — the same tree the OS file manager and the IDE show.
//
// Two kinds of checks, because of where the stack runs:
//  - UI behaviour (list, create, upload, preview, rename, delete, hidden
//    secrets) is verified through the API, which reads the backend's own disk.
//    This runs everywhere, containerized pipeline included.
//  - "the file really is where the OS / IDE see it" needs the test process and
//    the backend to share a filesystem. In the containerized stack they are
//    separate containers, so those checks are skipped there (reported as
//    skipped, never silently dropped).
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test, expect } from "./fixtures";
import type { Page } from "@playwright/test";
import { API, loginToken, seedUser } from "./helpers";

type Listing = { root: string; path: string; entries: { name: string; dir: boolean }[] };

test.describe("files", () => {
  test.describe.configure({ mode: "serial" });

  let token: string;
  let dir: string;
  // The managed root as the backend reports it — never this test's assumptions.
  let root = "";
  // True when this process sees the backend's root (host stack), false when
  // the backend runs in its own container.
  let sharedDisk = false;
  const api = (path: string) => `${API}${path}`;

  const list = async (path = ""): Promise<Listing> =>
    (await fetch(`${api("/api/files")}?${new URLSearchParams({ path })}`, {
      headers: { Authorization: `Bearer ${token}` },
    }).then((r) => r.json())) as Promise<Listing>;

  const names = async (path = "") => (await list(path)).entries.map((e) => e.name);
  const raw = async (path: string) =>
    fetch(`${api("/api/files/raw")}?${new URLSearchParams({ path })}`, {
      headers: { Authorization: `Bearer ${token}` },
    }).then((r) => r.text());

  const row = (page: Page, name: string) =>
    page.locator("tr", { has: page.locator(".files-name", { hasText: new RegExp(`^${name}$`) }) });
  const openFiles = async (page: Page) => {
    await page.click('nav[aria-label="main navigation"] a[aria-label="files"]');
    await expect(page.locator(".files-table, p.empty")).toBeVisible();
  };
  const openFolder = async (page: Page, name: string) => {
    await page.locator(".files-name", { hasText: new RegExp(`^${name}$`) }).click();
    await expect(page.locator(".files-crumbs button[aria-current='page']")).toHaveText(name);
  };

  test.beforeAll(async () => {
    // The login fixture seeds the user per test; the token is needed now.
    await seedUser();
    token = await loginToken();
    dir = `e2e-files-${Date.now()}`;
    root = (await list()).root;
    sharedDisk = existsSync(root);
  });

  test.afterAll(async () => {
    // The folder is renamed midway, so a failed assertion can leave either name.
    for (const name of [dir, `${dir}-renamed`]) {
      await fetch(`${api("/api/files")}?${new URLSearchParams({ path: name })}`, {
        method: "DELETE",
        headers: { Authorization: `Bearer ${token}` },
      });
    }
  });

  test("lists the backend's directory and hides secret files", async ({ page, login }) => {
    test.skip((await names()).length === 0, "the managed root has no visible entries");
    await login;
    await openFiles(page);
    await expect(page).toHaveURL(/\/files$/);
    await expect(page.getByRole("heading", { name: "files" })).toBeVisible();
    // The page shows the root the backend reports (long paths are cut in
    // the middle, so what is shown is the tail of the root).
    const shown = (await page.locator("main > header .sub").textContent())?.trim() ?? "";
    expect(shown).not.toBe("");
    expect(root.endsWith(shown)).toBe(true);
    // The page lists exactly what the API lists — no more, no fewer.
    const apiNames = await names();
    for (const name of apiNames) await expect(row(page, name)).toBeVisible();
    await expect(page.locator(".files-table tbody tr")).toHaveCount(apiNames.length);
    // Hidden and secret names never appear in a listing.
    expect(apiNames.filter((n) => n.startsWith(".") || n === "setting.json")).toEqual([]);
  });

  test("new folder, upload, preview, rename and delete reach the backend's disk", async ({ page, login }) => {
    await login;
    await openFiles(page);

    // Folder: created through the UI, present through the API.
    await page.click('button:has-text("new folder")');
    await page.fill('[role="dialog"] input', dir);
    await page.click('[role="dialog"] button[type="submit"]');
    await expect(row(page, dir)).toBeVisible();
    expect(await names()).toContain(dir);
    if (sharedDisk) expect(existsSync(join(root, dir))).toBe(true);

    // Upload: the UI sends bytes, the backend's disk holds them.
    await openFolder(page, dir);
    await page.setInputFiles('input[type="file"]', {
      name: "note.md",
      mimeType: "text/markdown",
      buffer: Buffer.from("# from the web ui\n"),
    });
    await expect(row(page, "note.md")).toBeVisible();
    expect(await names(dir)).toEqual(["note.md"]);
    expect(await raw(`${dir}/note.md`)).toBe("# from the web ui\n");
    if (sharedDisk) expect(readFileSync(join(root, dir, "note.md"), "utf8")).toBe("# from the web ui\n");

    // Preview shows the file's content.
    await page.locator(".files-name", { hasText: /^note\.md$/ }).click();
    const preview = page.locator('[role="dialog"]', { has: page.locator("h2", { hasText: "note.md" }) });
    await expect(preview.locator(".files-preview")).toHaveText("# from the web ui");
    await preview.locator('button[aria-label="close"]').click();
    await expect(preview).toHaveCount(0);

    // Rename through the row action; the old name is gone on both sides.
    await page.click('.files-crumbs button:has-text("workspace")');
    await row(page, dir).locator('button[title="rename"]').click();
    await page.fill('[role="dialog"] input', `${dir}-renamed`);
    await page.click('[role="dialog"] button[type="submit"]');
    await expect(row(page, `${dir}-renamed`)).toBeVisible();
    await expect(row(page, dir)).toHaveCount(0);
    expect(await names()).toContain(`${dir}-renamed`);
    if (sharedDisk) expect(existsSync(`${join(root, dir)}-renamed`)).toBe(true);

    // Delete removes the folder and everything in it.
    page.once("dialog", (d) => void d.accept());
    await row(page, `${dir}-renamed`).locator('button[title="delete"]').click();
    await expect(row(page, `${dir}-renamed`)).toHaveCount(0);
    expect(await names()).not.toContain(`${dir}-renamed`);
    if (sharedDisk) expect(existsSync(`${join(root, dir)}-renamed`)).toBe(false);
  });

  test("a file written outside the UI appears after refresh", async ({ page, login }) => {
    test.skip(!sharedDisk, "the backend runs in its own container: the OS-side file cannot be written from here");
    await login;
    const name = `from-os-${Date.now()}.txt`;
    writeFileSync(join(root, name), "written by the os");
    try {
      await openFiles(page);
      if ((await row(page, name).count()) === 0) await page.click('button[aria-label="refresh"]');
      await expect(row(page, name)).toBeVisible();
    } finally {
      await fetch(`${api("/api/files")}?${new URLSearchParams({ path: name })}`, {
        method: "DELETE",
        headers: { Authorization: `Bearer ${token}` },
      });
    }
  });
  test("the editor indents with Tab and keeps a file's CRLF line endings", async ({ page, login }) => {
    await login;
    const name = `crlf-${Date.now()}.md`;
    const del = () =>
      fetch(`${api("/api/files")}?${new URLSearchParams({ path: name })}`, {
        method: "DELETE",
        headers: { Authorization: `Bearer ${token}` },
      });
    try {
      await openFiles(page);
      await page.setInputFiles('input[type="file"]', {
        name,
        mimeType: "text/markdown",
        buffer: Buffer.from("# title\r\nline\r\n"),
      });
      await page.locator(".files-name", { hasText: new RegExp(`^${name}$`) }).click();
      const editor = page.locator('textarea[aria-label="file content"]');
      await expect(editor).toHaveValue("# title\nline\n");
      // Tab indents at the caret instead of leaving the box
      await editor.press("Control+End");
      await editor.press("Tab");
      await expect(editor).toBeFocused();
      await editor.pressSequentially("x");
      await editor.press("Control+s");
      await expect(page.locator(".files-editor-foot")).toContainText("saved");
      // every line ending stays CRLF, the new line included
      await expect.poll(() => raw(name)).toBe("# title\r\nline\r\n    x");
    } finally {
      await del();
    }
  });
});
