import { describe, expect, it } from "vitest";
import { fmtHours, prResult } from "../pages/Agents";
import type { AgentPr } from "../types";

const pr = (o: Partial<AgentPr>): AgentPr => ({
  repo: "ROMAGroup/Engine", number: 1, title: "t", url: "", agent: "claude-code", model: "m", task: "",
  state: "merged", created_at: "2026-12-01T00:00:00Z", merged_at: "2026-12-01T01:00:00Z", hours_to_merge: 1,
  commits: 1, additions: 1, deletions: 1, changed_files: 1, ci: "success", ci_red_runs: 0, ci_minutes: 1,
  reverted_by: "", fixups: [], held_up: true, settled: true, ...o,
});

describe("agent scoreboard", () => {
  it("names each result in words", () => {
    expect(prResult(pr({})).label).toBe("Held up");
    expect(prResult(pr({ reverted_by: "abc", fixups: [2] })).label).toBe("Reverted");
    expect(prResult(pr({ ci: "failure" })).label).toBe("Merged with red CI");
    expect(prResult(pr({ fixups: [2] })).label).toBe("Fixed later");
    expect(prResult(pr({ state: "open" })).label).toBe("Open");
    expect(prResult(pr({ state: "closed" })).label).toBe("Closed unmerged");
    expect(prResult(pr({ ci: "none" })).label).toBe("Held up");
  });
  it("formats time to merge", () => {
    expect(fmtHours(0.05)).toBe("3 min");
    expect(fmtHours(2.25)).toBe("2.3 h");
    expect(fmtHours(72)).toBe("3 days");
    expect(fmtHours(null)).toBe("–");
  });
});
