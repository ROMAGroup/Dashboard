import { describe, expect, it } from "vitest";
import { ISSUE, LEVEL, aheadBehind, countLine, fmtBytes, freePct, issueName } from "../pages/SourceControl";
import type { ScRepo } from "../types";

const repo = (o: Partial<ScRepo>): ScRepo => ({
  name: "", branches: 1, commits: 1, objects: 1, store_bytes: 1, fsck: "ok", journal: "ok", ...o,
});

describe("SourceControl analysis", () => {
  it("formats sizes in plain units", () => {
    expect(fmtBytes(null)).toBe("–");
    expect(fmtBytes(0)).toBe("0 B");
    expect(fmtBytes(1023)).toBe("1023 B");
    expect(fmtBytes(1536)).toBe("1.5 KB");
    expect(fmtBytes(250 * 1024 * 1024)).toBe("250 MB");
    expect(fmtBytes(3 * 1024 ** 4)).toBe("3.0 TB");
  });

  it("works out free disk space", () => {
    expect(freePct(null)).toBeNull();
    expect(freePct({ total_bytes: 0, free_bytes: 0 })).toBeNull();
    expect(freePct({ total_bytes: 200, free_bytes: 50 })).toBe(25);
  });

  it("says how far a copy is from its remote", () => {
    expect(aheadBehind(repo({ has_remote: false }))).toBe("No remote");
    expect(aheadBehind(repo({ has_remote: true }))).toBe("–");
    expect(aheadBehind(repo({ has_remote: true, ahead: 0, behind: 0 }))).toBe("In step");
    expect(aheadBehind(repo({ has_remote: true, ahead: 2, behind: 0 }))).toBe("2 to push");
    expect(aheadBehind(repo({ has_remote: true, ahead: 1, behind: 3 }))).toBe("1 to push, 3 to pull");
  });

  it("counts installs by level in words", () => {
    const c = { total: 0, active: 0, ok: 0, stale: 0, warning: 0, problem: 0 };
    expect(countLine(c)).toBe("none yet");
    expect(countLine({ ...c, ok: 3, warning: 1 })).toBe("3 healthy, 1 needs attention");
    expect(countLine({ ...c, warning: 2, problem: 1, stale: 4 })).toBe("2 need attention, 1 with a problem, 4 not heard from");
  });

  it("names every level and finding the server sends", () => {
    // Codes from server/src/sourcecontrol/engine.rs.
    for (const code of ["damaged", "journal", "leaks", "merging", "disk", "tls", "backup", "errors", "outdated", "stale"]) {
      expect(ISSUE[code], code).toBeTruthy();
    }
    expect(issueName("something-new")).toBe("something-new");
    expect(Object.keys(LEVEL).sort()).toEqual(["ok", "problem", "stale", "warning"]);
  });
});
