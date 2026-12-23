import { describe, expect, it } from "vitest";
import { diffMarkdown, type StyledPart } from "./diffMarkdown";

const show = (parts: StyledPart[]) =>
  parts.map((p) => {
    const text = p.strong ? `<b>${p.text}</b>` : p.text;
    return p.kind === "added" ? `[+${text}]` : p.kind === "removed" ? `[-${text}]` : text;
  });
const diff = (a: string, b: string) => show(diffMarkdown(a, b)).join("");

describe("diffMarkdown", () => {
  it("shows bold words as bold, without the marks", () => {
    expect(diff("than **45 hours** in", "than **40 hours** in")).toBe("than [-<b>45</b>][+<b>40</b>]<b> hours</b> in");
  });
  it("shows a word that only became bold, or stopped being bold, as changed", () => {
    expect(diff("at most 45 hours", "at most **45** hours")).toBe("at most [-45][+<b>45</b>] hours");
    expect(diff("**never** paid", "never paid")).toBe("[-<b>never</b>][+never] paid");
    expect(diff("**a** b", "**a b**")).toBe("<b>a</b>[- b][+<b> b</b>]");
  });
  it("shows bold that comes or goes with its words", () => {
    expect(diff("One.", "One. **Two.**")).toBe("One.[+ ][+<b>Two.</b>]");
    expect(diff("**One.** Two.", "Two.")).toBe("[-<b>One.</b>][- ]Two.");
  });
  it("keeps every mark that isn't bold", () => {
    for (const text of [
      "2 ** 3 ** 4",
      "** a**",
      "**a **",
      "***a***",
      "a \\**b**",
      "`**a**` and ``x ` **a**``",
      "**a\n\nb**",
      "**a\r\n\r\nb**",
      "``a `**b**`",
      "`a **b** c`",
      "**a:**b",
      "x**(a)** b",
      "**open",
      "* a\n* b",
    ])
      expect(diffMarkdown(text, text), text).toEqual([{ kind: "same", text, strong: false }]);
  });
  it("reads bold next to punctuation and across a line break", () => {
    expect(diff("(**a:**) **b\nc**.", "(**a:**) **b\nc**.")).toBe("(<b>a:</b>) <b>b\nc</b>.");
  });
  it("never hides a change to a link's address", () => {
    expect(diff("[rules](https://a.example)", "[rules](https://b.example)")).toBe("[rules](https://[-a][+b].example)");
  });
  it("ends a code span at a blank line, whatever the line ending", () => {
    expect(diff("`a\n\nb **c** d`", "`a\n\nb **c** d`")).toBe("`a\n\nb <b>c</b> d`");
    expect(diff("`a\r\n\r\nb **c** d`", "`a\r\n\r\nb **c** d`")).toBe("`a\r\n\r\nb <b>c</b> d`");
  });
  it("shows a mark that moved, whatever it touches", () => {
    for (const [a, b] of [
      ["**a****b**", "**ab**"],
      ["***a***", "**a**"],
      ["**a***", "**a**"],
      ["`` a ` **b** ``", "`` a ` b ``"],
    ])
      expect(diffMarkdown(a, b).some((p) => p.kind !== "same"), `${a} / ${b}`).toBe(true);
  });
  it("reads a long run of backticks once, not once per backtick", () => {
    // The fastest of five: other programs can only make a call slower.
    const time = (n: number) => {
      const text = "`".repeat(n);
      const calls = Array.from({ length: 5 }, () => {
        const start = performance.now();
        diffMarkdown(text, text);
        return performance.now() - start;
      });
      return Math.min(...calls);
    };
    time(4_000);
    // Eight times the text: about 8 times the work, not 64. The short text
    // counts as at least 1 ms, as less than that is mostly the clock's noise.
    expect(time(32_000)).toBeLessThan(25 * Math.max(time(4_000), 1));
  });
  it("loses no text on either side", () => {
    const before = "**One** two\n\n- three **four five** six `**x**`\n- **seven**";
    const after = "One **two**\n\n- three **four** six `**y**`\n- **seven** eight";
    const parts = diffMarkdown(before, after);
    const side = (skip: string) => show(parts.filter((p) => p.kind !== skip).map((p) => ({ ...p, kind: "same" as const }))).join("").replaceAll("</b><b>", "");
    expect(side("added")).toBe("<b>One</b> two\n\n- three <b>four five</b> six `**x**`\n- <b>seven</b>");
    expect(side("removed")).toBe("One <b>two</b>\n\n- three <b>four</b> six `**y**`\n- <b>seven</b> eight");
  });
});
