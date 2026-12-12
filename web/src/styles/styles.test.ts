import { describe, expect, it } from "vitest";

// A merge once dropped a closing brace, which nested every later rule inside
// the one before it and silently broke the styles after it.
const sheets = import.meta.glob("./*.css", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

describe("style sheets", () => {
  for (const [path, css] of Object.entries(sheets)) {
    it(`${path} has balanced braces`, () => {
      const code = css.replace(/\/\*[\s\S]*?\*\//g, "").replace(/"[^"]*"|'[^']*'/g, "");
      let depth = 0;
      for (const ch of code) {
        if (ch === "{") depth++;
        if (ch === "}") depth--;
        expect(depth).toBeGreaterThanOrEqual(0);
      }
      expect(depth).toBe(0);
    });
  }
});
