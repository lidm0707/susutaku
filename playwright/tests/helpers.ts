import { request as pwRequest } from "@playwright/test";

export const API = process.env.PLAYWRIGHT_BASE_URL || "http://localhost:3334";
const ADMIN_USER = process.env.E2E_ADMIN_USER || "owner";
let ADMIN_PASSWORD = process.env.E2E_ADMIN_PASSWORD || "owner";
export const E2E_USER = process.env.E2E_USER || "e2e-tester";
export const E2E_PASSWORD = process.env.E2E_PASSWORD || "e2e-e2e-e2e";

export async function seedUser() {
  const ctx = await pwRequest.newContext({ baseURL: API });
  // Dev stacks already have the e2e user (or it was seeded by a past run):
  // log in directly before going through bootstrap/admin seeding.
  let direct = await ctx.post("/api/auth/login", {
    data: { username: E2E_USER, password: E2E_PASSWORD },
  });
  if (direct.ok()) {
    await ctx.dispose();
    return;
  }
  // Zero users -> unauthenticated bootstrap creates the owner.
  let res = await ctx.post("/api/auth/users", {
    data: { username: E2E_USER, password: E2E_PASSWORD, role: "owner" },
  });
  if (res.ok()) {
    await ctx.dispose();
    return;
  }
  // Otherwise an admin logs in and creates the e2e user. A previous run may
  // have rotated the admin password, so retry with the rotated one on 401.
  const ROTATED_PASSWORD = process.env.E2E_ADMIN_NEW_PASSWORD || "owner-owner-1";
  let login = await ctx.post("/api/auth/login", {
    data: { username: ADMIN_USER, password: ADMIN_PASSWORD },
  });
  if (!login.ok() && ADMIN_PASSWORD !== ROTATED_PASSWORD) {
    login = await ctx.post("/api/auth/login", {
      data: { username: ADMIN_USER, password: ROTATED_PASSWORD },
    });
    if (login.ok()) ADMIN_PASSWORD = ROTATED_PASSWORD;
  }
  if (!login.ok()) {
    throw new Error(
      `cannot seed e2e user: bootstrap=${res.status()} admin login=${login.status()}. `
        + `Set E2E_ADMIN_USER / E2E_ADMIN_PASSWORD in docker/compose/playwright.yml.`
    );
  }
  const body = await login.json();
  const token: string = body.token;
  if (body.must_change_password) {
    // Default-seeded owner must set a new password before it can be used.
    const newAdminPassword = process.env.E2E_ADMIN_NEW_PASSWORD || "owner-owner-1";
    await ctx.post("/api/auth/change-password", {
      headers: { Authorization: `Bearer ${token}` },
      data: { old_password: ADMIN_PASSWORD, new_password: newAdminPassword },
    });
    ADMIN_PASSWORD = newAdminPassword;
  }
  res = await ctx.post("/api/auth/users", {
    headers: { Authorization: `Bearer ${token}` },
    data: { username: E2E_USER, password: E2E_PASSWORD, role: "editor" },
  });
  const createStatus = res.status();
  const createBody = await res.text();
  await ctx.dispose();
  const userReady = res.ok() || createStatus === 409 || createBody.includes("already taken");
  if (!userReady) {
    throw new Error(`create e2e user failed: ${createStatus} ${createBody}`);
  }
}

export function e2eCredentials() {
  return { username: E2E_USER, password: E2E_PASSWORD };
}

export async function loginToken(
  username: string = E2E_USER,
  password: string = E2E_PASSWORD,
): Promise<string> {
  const ctx = await pwRequest.newContext({ baseURL: API });
  const res = await ctx.post("/api/auth/login", {
    data: { username, password },
  });
  const body = await res.text();
  await ctx.dispose();
  if (!res.ok()) {
    throw new Error(`login ${username} failed: ${res.status()} ${body}`);
  }
  return (JSON.parse(body) as { token: string }).token;
}

/// Credentials of a user with the owner role (owner-only screens such as
/// MCP connections): the seeded admin (rotating its first-login password if
/// needed), else the e2e user when it was bootstrapped as the owner.
export async function ownerCredentials(): Promise<{ username: string; password: string }> {
  await seedUser();
  const rotated = process.env.E2E_ADMIN_NEW_PASSWORD || "owner-owner-1";
  const ctx = await pwRequest.newContext({ baseURL: API });
  try {
    for (const password of [...new Set([ADMIN_PASSWORD, rotated])]) {
      const res = await ctx.post("/api/auth/login", { data: { username: ADMIN_USER, password } });
      if (!res.ok()) continue;
      const body = await res.json();
      if (!body.must_change_password) return { username: ADMIN_USER, password };
      await ctx.post("/api/auth/change-password", {
        headers: { Authorization: `Bearer ${body.token}` },
        data: { old_password: password, new_password: rotated },
      });
      ADMIN_PASSWORD = rotated;
      return { username: ADMIN_USER, password: rotated };
    }
    return e2eCredentials();
  } finally {
    await ctx.dispose();
  }
}

/// Pick the board's workspace + project through the dock's scope menu
/// ("workspace & project"). Each pick closes the menu, so it reopens it.
export async function pickScope(
  page: import("@playwright/test").Page,
  workspace: string,
  project: string,
): Promise<void> {
  const menuButton = page.locator('button[aria-label="workspace & project"]');
  await menuButton.click();
  await page.selectOption('select[aria-label="workspaces"]', { label: workspace });
  await menuButton.click();
  const projects = page.locator('select[aria-label="projects"]');
  await projects.locator("option", { hasText: project }).waitFor({ state: "attached" });
  await projects.selectOption({ label: project });
}

/// Answer every chat turn with a fixed reply, whichever route the UI takes:
/// plain `/api/chat`, `/api/chat/zai` (JSON) or `/api/chat/zai/stream` (SSE).
export async function mockChatReply(page: import("@playwright/test").Page, reply: string): Promise<void> {
  const body = { reply, model: "mock", searched: false };
  await page.route(/\/api\/chat(\/zai)?\/stream$/, (route) =>
    route.fulfill({
      status: 200,
      contentType: "text/event-stream",
      body: `event: turn\ndata: {}\n\nevent: done\ndata: ${JSON.stringify(body)}\n\n`,
    }),
  );
  await page.route(/\/api\/chat(\/zai)?$/, (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) }),
  );
}
