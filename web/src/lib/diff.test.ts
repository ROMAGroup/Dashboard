import { describe, expect, it } from "vitest";
import { diffWords } from "./diff";

describe("diffWords", () => {
  it("marks changed words and keeps the rest", () => {
    expect(diffWords("work at most 45 hours", "work at most 40 hours")).toEqual([
      { kind: "same", text: "work at most " },
      { kind: "removed", text: "45" },
      { kind: "added", text: "40" },
      { kind: "same", text: " hours" },
    ]);
  });
  it("handles additions at the end and identical texts", () => {
    expect(diffWords("a b", "a b c")).toEqual([
      { kind: "same", text: "a b" },
      { kind: "added", text: " c" },
    ]);
    expect(diffWords("same", "same")).toEqual([{ kind: "same", text: "same" }]);
  });
  it("rebuilds both texts exactly", () => {
    const before = "One two three.\n\nFour five six seven.";
    const after = "One three, two.\n\nFour six seven eight.";
    const parts = diffWords(before, after);
    expect(parts.filter((p) => p.kind !== "added").map((p) => p.text).join("")).toBe(before);
    expect(parts.filter((p) => p.kind !== "removed").map((p) => p.text).join("")).toBe(after);
  });
});

describe("diffWords punctuation", () => {
  it("keeps punctuation and Markdown out of the changed word", () => {
    expect(diffWords("than **45** hours", "than **40** hours")).toEqual([
      { kind: "same", text: "than **" },
      { kind: "removed", text: "45" },
      { kind: "added", text: "40" },
      { kind: "same", text: "** hours" },
    ]);
  });
});
