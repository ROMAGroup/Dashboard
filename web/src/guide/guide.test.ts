import { describe, expect, it } from "vitest";

// Keeps the usage guide honest: every picture it shows exists, every picture
// the screenshot script takes is used, and chapter links point somewhere.
const chapters = import.meta.glob("./*.md", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const pictures = Object.keys(import.meta.glob("../../public/guide/*.png")).map((p) => p.split("/").pop()!);
const script = Object.values(
  import.meta.glob("../../scripts/guide-shots.mjs", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
)[0];

const all = Object.entries(chapters).filter(([p]) => /\/\d+-[a-z0-9-]+\.md$/.test(p));
const used = new Set(all.flatMap(([, t]) => [...t.matchAll(/!\[[^\]]*\]\(([^)]+)\)/g)].map((m) => m[1].split("/").pop()!)));
const taken = new Set([...script.matchAll(/name: "([a-z0-9-]+)"/g)].map((m) => `${m[1]}.png`));

describe("usage guide", () => {
  it("has chapters", () => {
    expect(all.length).toBeGreaterThan(3);
  });

  it("only shows pictures the screenshot script takes, and they exist", () => {
    for (const img of used) {
      expect(taken, `${img} is in the guide but not in scripts/guide-shots.mjs`).toContain(img);
      expect(pictures, `${img} is missing: run scripts/guide-shots.sh`).toContain(img);
    }
  });

  it("uses every picture the script takes", () => {
    for (const img of taken) expect(used, `${img} is taken but no chapter shows it`).toContain(img);
  });

  it("links only to chapters that exist", () => {
    const files = new Set(all.map(([p]) => p.split("/").pop()));
    for (const [p, t] of all)
      for (const m of t.matchAll(/\]\((\d+-[a-z0-9-]+\.md)\)/g)) expect(files, `${p} links to ${m[1]}`).toContain(m[1]);
  });

  it("opens only SourceControl installs the demo data has", () => {
    const seed = Object.values(
      import.meta.glob("../../../server/src/sourcecontrol/seed.rs", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
    )[0];
    expect(seed, "server/src/sourcecontrol/seed.rs").toBeTruthy();
    const ids = new Set([...seed.matchAll(/\bid: "([^"]+)"|server\(\s*"([^"]+)"/g)].map((m) => m[1] ?? m[2]));
    const opened = [...script.matchAll(/\/sourcecontrol\/(?:instance|server)\/([^"/?]+)/g)];
    expect(opened.length, "the script opens an install page").toBeGreaterThan(0);
    for (const m of opened)
      expect(ids, `scripts/guide-shots.mjs opens ${m[1]}, which seed-demo doesn't make`).toContain(decodeURIComponent(m[1]));
  });

  it("gives every picture a description", () => {
    for (const [p, t] of all) for (const m of t.matchAll(/!\[([^\]]*)\]/g)) expect(m[1].trim(), `picture without alt text in ${p}`).not.toBe("");
  });
});
