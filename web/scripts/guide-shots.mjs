// Takes every screenshot the usage guide uses, from the fake demo data, in
// light theme (one set keeps the repository small). Run through scripts/guide-shots.sh, which starts a demo
// server. The list of pictures lives here; the guide's Markdown refers to
// them by name (web/public/guide/<name>.png).
//
// Needs: GUIDE_URL (the demo server), GUIDE_EMAIL, GUIDE_PASSWORD.

import { mkdir } from "node:fs/promises";
import { chromium, devices } from "playwright";

const BASE = process.env.GUIDE_URL ?? "http://localhost:8080";
const OUT = new URL("../public/guide/", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");
const only = process.argv.slice(2);

const wait = (p) => p.waitForLoadState("networkidle").then(() => p.waitForTimeout(250));
const go = async (p, path) => {
  await p.goto(BASE + path);
  await wait(p);
};

/** Each shot: where to go, what to do there, and what to capture (`clip` or one `element`). */
const SHOTS = [
  { name: "overview", run: (p) => go(p, "/") },
  {
    name: "new-menu",
    run: async (p) => {
      await go(p, "/");
      await p.getByRole("button", { name: /^New/ }).first().click();
      await p.waitForTimeout(250);
    },
    clip: { x: 0, y: 0, width: 640, height: 480 },
  },
  {
    name: "new-note",
    run: async (p) => {
      await go(p, "/notes?new=note");
      await p.locator(".panel input, .panel textarea").first().fill("Playtest feedback, week 3");
      await p.waitForTimeout(200);
    },
  },
  {
    name: "entry-open",
    run: async (p) => {
      await go(p, "/meetings");
      await p.locator(".entry-row").first().click();
      await wait(p);
    },
  },
  { name: "timeline", run: (p) => go(p, "/timeline") },
  { name: "calendar", run: (p) => go(p, "/calendar") },
  { name: "goals", run: (p) => go(p, "/goals") },
  { name: "monitors", run: (p) => go(p, "/monitors") },
  {
    name: "search",
    run: async (p) => {
      await go(p, "/");
      await p.keyboard.press("Control+k");
      await p.keyboard.type("play");
      await p.waitForTimeout(500);
    },
  },
  {
    name: "view-as",
    run: async (p) => {
      await go(p, "/");
      await p.locator(".lens-btn").click();
      await p.waitForTimeout(250);
    },
    clip: { x: 640, y: 0, width: 640, height: 520 },
  },
  { name: "history", run: (p) => go(p, "/history") },
  { name: "teams", run: (p) => go(p, "/teams") },
  { name: "governance", run: (p) => go(p, "/governance") },
  // Only the first open motion, cut out of the page.
  { name: "governance-motion", run: (p) => go(p, "/governance"), element: "li.motion" },
  {
    name: "governance-regulation",
    run: async (p) => {
      await go(p, "/governance");
      const reg = p.locator("li.regulation").first();
      await reg.getByRole("button", { name: "Read" }).click();
      await reg.locator("summary").click();
      await p.waitForTimeout(200);
    },
    element: "li.regulation",
  },
  { name: "settings-people", run: (p) => go(p, "/settings/people") },
  { name: "settings-roles", run: (p) => go(p, "/settings/roles") },
  { name: "settings-calendar", run: (p) => go(p, "/settings/integrations") },
  { name: "health-list", run: (p) => go(p, "/projects") },
  { name: "agents", run: (p) => go(p, "/agents") },
  { name: "health-project", run: (p) => go(p, "/projects/engine") },
  {
    name: "health-run",
    run: async (p) => {
      await go(p, "/projects/engine");
      await p.locator('a[href*="/runs/"]').first().click();
      await wait(p);
    },
  },
  { name: "health-settings", run: (p) => go(p, "/projects/engine/settings") },
  { name: "sourcecontrol", run: (p) => go(p, "/projects/sourcecontrol/sourcecontrol") },
  { name: "sourcecontrol-node", run: (p) => go(p, "/projects/sourcecontrol/sourcecontrol/instance/repo-agent-ci") },
  {
    name: "since-visit",
    run: async (p) => {
      // Pretend the last visit was before the demo data's newest changes.
      await go(p, "/");
      await p.evaluate(async () => {
        const me = await (await fetch("/api/auth/me")).json();
        const acts = await (await fetch("/api/activity?limit=50")).json();
        localStorage.setItem(`roma.seen.${me.id}`, String(acts[Math.min(5, acts.length - 1)]?.id ?? 0));
      });
      await go(p, "/");
    },
    after: (p) => p.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("roma.seen.")).forEach((k) => localStorage.removeItem(k))),
    clip: { x: 248, y: 56, width: 620, height: 400 },
  },
  { name: "tmp-sc-phone", phone: true, run: (p) => go(p, "/projects/sourcecontrol/sourcecontrol") },
  { name: "tmp-sc-node-phone", phone: true, run: (p) => go(p, "/projects/sourcecontrol/sourcecontrol/server/backup") },
  { name: "phone-overview", phone: true, run: (p) => go(p, "/") },
  {
    name: "phone-install",
    phone: true,
    run: async (p) => {
      await go(p, "/settings");
      await p.getByRole("heading", { name: "Install the app" }).evaluate((h) => h.closest("section").scrollIntoView({ block: "center" }));
      await p.waitForTimeout(250);
    },
  },
];

async function signIn(p) {
  await p.goto(BASE + "/");
  await p.fill("input[type=email]", process.env.GUIDE_EMAIL);
  await p.fill("input[type=password]", process.env.GUIDE_PASSWORD);
  await p.click("button[type=submit]");
  await p.waitForURL((u) => !u.pathname.startsWith("/sign"), { timeout: 10000 }).catch(() => {});
  await wait(p);
}

await mkdir(OUT, { recursive: true });
// Playwright's own Chromium (CI), else an installed Edge or Chrome (Windows laptops).
const browser = await chromium
  .launch()
  .catch(() => chromium.launch({ channel: "msedge" }))
  .catch(() => chromium.launch({ channel: "chrome" }));
const problems = [];
for (const scheme of ["light", "dark"]) {
  for (const phone of [false, true]) {
    const shots = SHOTS.filter((s) => !!s.phone === phone && (!only.length || only.includes(s.name)));
    if (!shots.length) continue;
    const ctx = await browser.newContext({
      ...(phone ? devices["iPhone 13"] : { viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 }),
      colorScheme: scheme,
      reducedMotion: "reduce",
    });
    const p = await ctx.newPage();
    p.on("console", (m) => m.type() === "error" && !/401/.test(m.text()) && problems.push(`${p.url()}: ${m.text()}`));
    await signIn(p);
    for (const s of shots) {
      await s.run(p);
      const path = `${OUT}${s.name}${scheme === "dark" ? ".dark" : ""}.png`;
      const opts = { path, animations: "disabled", caret: "hide" };
      await (s.element ? p.locator(s.element).first().screenshot(opts) : p.screenshot({ ...opts, clip: s.clip }));
      if (s.after) await s.after(p);
      console.log("wrote", path.replace(OUT, "web/public/guide/"));
    }
    await ctx.close();
  }
}
await browser.close();
if (problems.length) {
  console.error("Console errors while taking screenshots:\n" + problems.join("\n"));
  process.exit(1);
}
