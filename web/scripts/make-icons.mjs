// Renders the app's home-screen icons from public/icons/app-icon.svg.
// Run after changing the icon: node scripts/make-icons.mjs (from web/).
// The icon is full-bleed; iOS and Android round the corners themselves, and
// the glyph sits inside the maskable safe zone.
import { chromium } from "playwright";
import { readFile } from "node:fs/promises";

const svg = await readFile(new URL("../public/icons/app-icon.svg", import.meta.url), "utf8");
const sizes = { "icon-192.png": 192, "icon-512.png": 512, "apple-touch-icon.png": 180 };
// Falls back to an installed Edge or Chrome when Playwright's own browser is absent.
const browser = await chromium.launch().catch(() => chromium.launch({ channel: "msedge" })).catch(() => chromium.launch({ channel: "chrome" }));
const page = await browser.newPage();
for (const [name, size] of Object.entries(sizes)) {
  await page.setViewportSize({ width: size, height: size });
  await page.setContent(`<style>html,body{margin:0}svg{display:block;width:${size}px;height:${size}px}</style>${svg}`);
  await page.screenshot({ path: new URL(`../public/icons/${name}`, import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1") });
  console.log(`wrote public/icons/${name}`);
}
await browser.close();
