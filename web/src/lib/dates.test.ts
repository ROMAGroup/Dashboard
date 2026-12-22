import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { addDays, dayKey, dayParams, daysUntil, fromDateTimeInput, inDays, monthGrid, occursOn, parseDate, toDateTimeInput } from "./dates";

const entry = (over: Partial<Entry>): Entry => ({ all_day: true, date_start: null, date_end: null, ...over }) as Entry;

describe("dates", () => {
  it("parses all-day dates as local midnight", () => {
    const d = parseDate("2026-03-14", true);
    expect([d.getFullYear(), d.getMonth(), d.getDate(), d.getHours()]).toEqual([2026, 2, 14, 0]);
    expect(dayKey(d)).toBe("2026-03-14");
  });

  it("builds month grids of whole weeks that cover the month", () => {
    for (let m = 0; m < 24; m++) {
      const month = new Date(2026, m, 1);
      const weeks = monthGrid(month);
      expect(weeks.every((w) => w.length === 7 && w[0].getDay() === 0)).toBe(true);
      const days = weeks.flat().filter((d) => d.getMonth() === month.getMonth());
      expect(days.length).toBe(new Date(month.getFullYear(), month.getMonth() + 1, 0).getDate());
    }
  });

  it("knows which days a multi-day event covers", () => {
    const e = entry({ date_start: "2026-12-12", date_end: "2026-12-14" });
    const start = new Date(2026, 11, 12);
    expect(occursOn(e, addDays(start, -1))).toBe(false);
    expect([0, 1, 2].every((i) => occursOn(e, addDays(start, i)))).toBe(true);
    expect(occursOn(e, addDays(start, 3))).toBe(false);
  });

  it("finds a day's entries wherever the viewer is", () => {
    const today = new Date(2026, 11, 22);
    // The server compares UTC dates; whatever they are, both ends are asked for.
    expect(dayParams(today, today)).toBe("&from=2026-12-21&to=2026-12-23");
    expect(dayParams(today, null)).toBe("&from=2026-12-21");
    const at = (from: Date, to: Date) => entry({ all_day: false, date_start: from.toISOString(), date_end: to.toISOString() });
    const lateYesterday = at(new Date(2026, 11, 21, 22), new Date(2026, 11, 21, 23));
    const earlyToday = at(new Date(2026, 11, 22, 0), new Date(2026, 11, 22, 1));
    const lateToday = at(new Date(2026, 11, 22, 23), new Date(2026, 11, 22, 23, 30));
    const overnight = at(new Date(2026, 11, 21, 23), new Date(2026, 11, 22, 1));
    const got = (from: Date | null, to: Date | null) => [lateYesterday, earlyToday, lateToday, overnight].map((e) => inDays(e, from, to));
    expect(got(today, null)).toEqual([false, true, true, true]);
    expect(got(null, addDays(today, -1))).toEqual([true, false, false, true]);
    expect(got(today, today)).toEqual([false, true, true, true]);
    expect(inDays(entry({}), null, null)).toBe(false);
    expect(inDays(entry({ date_end: "2026-12-22" }), today, today)).toBe(true);
  });

  it("counts days ignoring the time of day", () => {
    expect(daysUntil(new Date(2026, 0, 2, 1), new Date(2026, 0, 1, 23))).toBe(1);
    expect(daysUntil(new Date(2026, 0, 1, 1), new Date(2026, 0, 1, 23))).toBe(0);
  });

  it("round-trips datetime-local values through UTC", () => {
    const iso = fromDateTimeInput("2026-05-01T18:30");
    expect(iso).not.toBeNull();
    expect(toDateTimeInput(iso)).toBe("2026-05-01T18:30");
    expect(fromDateTimeInput("nonsense")).toBeNull();
  });
});
