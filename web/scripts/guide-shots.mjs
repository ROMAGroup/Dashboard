// Takes every screenshot the usage guide uses, from the fake demo data, in
// light theme (one set keeps the repository small). Run through scripts/guide-shots.sh, which starts a demo
// server. The list of pictures lives here; the guide's Markdown refers to
// them by name (web/public/guide/<name>.png).
//
// Needs: GUIDE_URL (the demo server), GUIDE_EMAIL, GUIDE_PASSWORD.
// Optional: GUIDE_NOW (the date the browser shows; the script gives the demo
// server the same one), GUIDE_BROWSER (chromium, firefox or webkit),
// GUIDE_OUT (where the pictures go) and GUIDE_LANES (how many desktop pictures
// to take at the same time, each in a window of its own; default 1). CI's
// guide-pictures job uses the last three to open every page in all three
// browsers before a merge.
//
// Fails when a page crashes or logs an error, or a desktop table is cut off.

import { mkdir, readFile, writeFile } from "node:fs/promises";
import { chromium, devices, firefox, webkit } from "playwright";
import { looksSame } from "./same-picture.mjs";

const BASE = process.env.GUIDE_URL ?? "http://localhost:8080";
const OUT = process.env.GUIDE_OUT
  ? `${process.env.GUIDE_OUT.replace(/\/$/, "")}/`
  : new URL("../public/guide/", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");
const ENGINE = process.env.GUIDE_BROWSER || "chromium";
const LANES = Number(process.env.GUIDE_LANES || 1);
if (!Number.isInteger(LANES) || LANES < 1) throw new Error(`GUIDE_LANES must be a whole number from 1, not "${process.env.GUIDE_LANES}"`);
const only = process.argv.slice(2);

/** A moment for the page to settle, which ends only once it has drawn twice: on a busy machine the moment alone isn't enough. */
const settle = async (p, ms) => {
  await p.waitForTimeout(ms);
  await p.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))));
};
const wait = (p) => p.waitForLoadState("networkidle").then(() => settle(p, 250));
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
      await settle(p, 250);
    },
    clip: { x: 0, y: 0, width: 640, height: 480 },
  },
  {
    name: "new-note",
    run: async (p) => {
      await go(p, "/notes?new=note");
      await p.locator(".panel input, .panel textarea").first().fill("Playtest feedback, week 3");
      await settle(p, 200);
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
      await settle(p, 500);
    },
  },
  {
    name: "view-as",
    run: async (p) => {
      await go(p, "/");
      await p.locator(".lens-btn").click();
      await settle(p, 250);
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
      await settle(p, 200);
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
  { name: "sourcecontrol-node", run: (p) => go(p, "/projects/sourcecontrol/sourcecontrol/instance/5e2b9a0c7d14f6a3") },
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
  { name: "phone-overview", phone: true, run: (p) => go(p, "/") },
  {
    name: "phone-install",
    phone: true,
    run: async (p) => {
      await go(p, "/settings");
      await p.getByRole("heading", { name: "Install the app" }).evaluate((h) => h.closest("section").scrollIntoView({ block: "center" }));
      await settle(p, 250);
    },
  },
];

async function signIn(p) {
  await p.goto(BASE + "/");
  await p.fill("input[type=email]", process.env.GUIDE_EMAIL);
  await p.fill("input[type=password]", process.env.GUIDE_PASSWORD);
  await p.click("button[type=submit]");
  // Signed in only once the form is gone: moving on sooner cancels the
  // request, and every picture would show the sign-in page.
  await p.locator("input[type=password]").waitFor({ state: "detached", timeout: 15000 });
  await wait(p);
}

await mkdir(OUT, { recursive: true });
/** Playwright's own browser (CI), else, for Chromium, an installed Edge or Chrome (Windows laptops). */
async function launch() {
  const engine = { chromium, firefox, webkit }[ENGINE];
  if (!engine) throw new Error(`GUIDE_BROWSER must be chromium, firefox or webkit, not "${ENGINE}"`);
  if (engine !== chromium) return engine.launch();
  return chromium
    .launch()
    .catch(() => chromium.launch({ channel: "msedge" }))
    .catch(() => chromium.launch({ channel: "chrome" }));
}

/** Tables wider than their box: the last columns are cut off, or only there after scrolling sideways. */
const cutOff = (p) =>
  p.evaluate(() =>
    [...document.querySelectorAll("table")]
      .map((t) => {
        const box = t.closest(".table-wrap") ?? t.parentElement;
        const { paddingLeft, paddingRight } = getComputedStyle(box);
        return [t, Math.round(t.offsetWidth - (box.clientWidth - parseFloat(paddingLeft) - parseFloat(paddingRight)))];
      })
      .filter(([, over]) => over > 1)
      .map(([t, over]) => `${t.className} is ${over} px too wide`),
  );

const phoneDevice = { ...devices["iPhone 13"] };
if (ENGINE === "firefox") delete phoneDevice.isMobile; // Playwright's Firefox can't emulate it.

const browser = await launch();
const problems = [];
// To take a picture in WebKit, Playwright adds an empty <style> to the page,
// and our CSP refuses it out loud: one note per picture that isn't the app's.
const refusedStyles = [];
let pictures = 0;
const onConsole = (url, text) => {
  if (/401/.test(text)) return;
  const own = ENGINE === "webkit" && text.startsWith("Refused to apply a stylesheet");
  (own ? refusedStyles : problems).push(`${url}: ${text}`);
};
async function take(p, s, phone) {
  await s.run(p);
  const path = `${OUT}${s.name}.png`;
  const opts = { animations: "disabled", caret: "hide" };
  const taken = await (s.element ? p.locator(s.element).first().screenshot(opts) : p.screenshot({ ...opts, clip: s.clip }));
  if (process.env.GUIDE_DEBUG) console.log(`STATE ${ENGINE} ${s.name}`, await p.evaluate(() => JSON.stringify({ focus: document.hasFocus(), hover: [...document.querySelectorAll(":hover")].slice(-1).map((e) => e.outerHTML.slice(0, 90))[0], active: document.activeElement?.outerHTML.slice(0, 60) }))); // temporary
  const before = await readFile(path).catch(() => Buffer.alloc(0));
  const same = looksSame(before, taken);
  if (!same) await writeFile(path, taken);
  pictures++;
  if (!phone) {
    // The picture's width, then the narrowest that still shows every column.
    for (const width of [1280, 1101]) {
      await p.setViewportSize({ width, height: 800 });
      for (const t of await cutOff(p)) problems.push(`${s.name} at ${width} px: ${t}`);
    }
    await p.setViewportSize({ width: 1280, height: 800 });
  }
  if (s.after) await s.after(p);
  console.log(`${ENGINE}: ${same ? "same as before:" : "wrote"}`, process.env.GUIDE_OUT ? path : path.replace(OUT, "web/public/guide/"));
}

/** One window that takes the next picture of `shots` until none is left. Signs in unless it gets `storageState`. */
async function lane(shots, phone, storageState, signedIn = () => {}) {
  const ctx = await browser.newContext({
    ...(phone ? phoneDevice : { viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 }),
    colorScheme: "light",
    reducedMotion: "reduce",
    timezoneId: "UTC",
    storageState,
  });
  // Only the date stands still; timers keep running.
  if (process.env.GUIDE_NOW) await ctx.clock.setFixedTime(new Date(process.env.GUIDE_NOW));
  const p = await ctx.newPage();
  p.on("console", (m) => m.type() === "error" && onConsole(p.url(), m.text()));
  p.on("pageerror", (e) => problems.push(`${p.url()}: the page crashed: ${e.message}`));
  if (!storageState) {
    await signIn(p);
    signedIn(await ctx.storageState());
  }
  for (let s = shots.shift(); s; s = shots.shift()) await take(p, s, phone);
  await ctx.close();
}

/** Signs in once, with `lanes` windows taking the pictures. */
async function takeAll(phone, lanes) {
  const shots = SHOTS.filter((s) => !!s.phone === phone && (!only.length || only.includes(s.name)));
  if (!shots.length) return;
  const more = [];
  await lane(shots, phone, undefined, (state) => {
    for (let i = 1; i < lanes; i++) more.push(lane(shots, phone, state));
  });
  await Promise.all(more);
}

if (LANES === 1) {
  await takeAll(false, 1);
  await takeAll(true, 1);
} else await Promise.all([takeAll(false, LANES), takeAll(true, 1)]);
await browser.close();
if (refusedStyles.length > pictures) problems.push(`${refusedStyles.length} refused stylesheets for ${pictures} pictures; some are the app's:`, ...refusedStyles);
if (problems.length) {
  console.error(`Problems while taking screenshots in ${ENGINE}:\n` + problems.join("\n"));
  process.exit(1);
}
