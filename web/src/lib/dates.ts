// Date helpers. The server stores all-day dates as YYYY-MM-DD and timed
// values as UTC RFC 3339; everything here shows them in the viewer's time zone.

import type { Entry } from "../types";

export const DAY_MS = 86_400_000;

export function dayKey(d: Date): string {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

/** Parses an entry date. All-day values become local midnight. */
export function parseDate(s: string, allDay: boolean): Date {
  if (allDay || /^\d{4}-\d{2}-\d{2}$/.test(s)) {
    const [y, m, d] = s.slice(0, 10).split("-").map(Number);
    return new Date(y, m - 1, d);
  }
  return new Date(s);
}

export function startOfDay(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
}

export function addDays(d: Date, n: number): Date {
  const x = new Date(d);
  x.setDate(x.getDate() + n);
  return x;
}

export function addMonths(d: Date, n: number): Date {
  return new Date(d.getFullYear(), d.getMonth() + n, 1);
}

/** Where an entry sits in time: its start, or its due date for goals. */
export function entryWhen(e: Entry): Date | null {
  const s = e.date_start ?? e.date_end;
  return s ? parseDate(s, e.all_day) : null;
}

export function entryEndDay(e: Entry): Date | null {
  const s = e.date_end ?? e.date_start;
  return s ? startOfDay(parseDate(s, e.all_day)) : null;
}

/** True if the entry covers the given local day. */
export function occursOn(e: Entry, day: Date): boolean {
  const start = entryWhen(e);
  const end = entryEndDay(e);
  if (!start || !end) return false;
  const d = startOfDay(day).getTime();
  return startOfDay(start).getTime() <= d && d <= end.getTime();
}

/** Local days as the server's from/to. It compares UTC dates, which can be a
 *  day off here, so this asks for a day more; `inDays` then picks. */
export function dayParams(from: Date | null, to: Date | null): string {
  return (from ? `&from=${dayKey(addDays(from, -1))}` : "") + (to ? `&to=${dayKey(addDays(to, 1))}` : "");
}

/** True if any of the entry falls on the local days from..to. */
export function inDays(e: Entry, from: Date | null, to: Date | null): boolean {
  const start = entryWhen(e);
  const end = entryEndDay(e);
  return !!start && !!end && (!from || end >= startOfDay(from)) && (!to || startOfDay(start) <= startOfDay(to));
}

const dayFmt = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric" });
const longDayFmt = new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" });
const timeFmt = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const monthFmt = new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric" });
const shortFmt = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const yearShortFmt = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric" });

const weekdayFmt = new Intl.DateTimeFormat(undefined, { weekday: "short" });

export const fmt = {
  day: (d: Date) => dayFmt.format(d),
  longDay: (d: Date) => longDayFmt.format(d),
  time: (d: Date) => timeFmt.format(d),
  month: (d: Date) => monthFmt.format(d),
  weekday: (d: Date) => weekdayFmt.format(d),
  short: (d: Date) => (d.getFullYear() === new Date().getFullYear() ? shortFmt.format(d) : yearShortFmt.format(d)),
};

export function relativeDay(d: Date, now = new Date()): string {
  const diff = Math.round((startOfDay(d).getTime() - startOfDay(now).getTime()) / DAY_MS);
  if (diff === 0) return "Today";
  if (diff === 1) return "Tomorrow";
  if (diff === -1) return "Yesterday";
  if (diff > 1 && diff < 7) return new Intl.DateTimeFormat(undefined, { weekday: "long" }).format(d);
  return fmt.day(d);
}

export function timeAgo(iso: string, now = Date.now()): string {
  const s = Math.round((now - new Date(iso).getTime()) / 1000);
  if (s < 45) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h} h ago`;
  const d = Math.round(h / 24);
  if (d < 7) return d === 1 ? "yesterday" : `${d} days ago`;
  return fmt.short(new Date(iso));
}

export function daysUntil(d: Date, now = new Date()): number {
  return Math.round((startOfDay(d).getTime() - startOfDay(now).getTime()) / DAY_MS);
}

/** "Fri, Mar 14 · 6:00 PM – 7:00 PM" style label for an entry's dates. */
export function whenLabel(e: Entry): string {
  const start = e.date_start ? parseDate(e.date_start, e.all_day) : null;
  const end = e.date_end ? parseDate(e.date_end, e.all_day) : null;
  if (!start && end) return `Due ${fmt.day(end)}`;
  if (!start) return "";
  if (e.all_day) {
    if (end && dayKey(end) !== dayKey(start)) return `${fmt.day(start)} – ${fmt.day(end)}`;
    return fmt.day(start);
  }
  if (end) {
    if (dayKey(end) === dayKey(start)) return `${fmt.day(start)} · ${fmt.time(start)} – ${fmt.time(end)}`;
    return `${fmt.day(start)} ${fmt.time(start)} – ${fmt.day(end)} ${fmt.time(end)}`;
  }
  return `${fmt.day(start)} · ${fmt.time(start)}`;
}

/** Weeks of the month grid, starting on Sunday, padded with neighbouring days. */
export function monthGrid(month: Date): Date[][] {
  const first = new Date(month.getFullYear(), month.getMonth(), 1);
  const start = addDays(first, -first.getDay());
  const weeks: Date[][] = [];
  let cur = start;
  do {
    const week: Date[] = [];
    for (let i = 0; i < 7; i++) {
      week.push(cur);
      cur = addDays(cur, 1);
    }
    weeks.push(week);
  } while (cur.getMonth() === month.getMonth());
  return weeks;
}

// ---------- form conversions ----------

/** Server value -> <input type="date"> value. */
export function toDateInput(s: string | null, allDay: boolean): string {
  if (!s) return "";
  return dayKey(parseDate(s, allDay));
}

/** Server value -> <input type="datetime-local"> value, in local time. */
export function toDateTimeInput(s: string | null): string {
  if (!s) return "";
  const d = new Date(s);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${dayKey(d)}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** <input type="datetime-local"> value -> UTC ISO string for the server. */
export function fromDateTimeInput(v: string): string | null {
  if (!v) return null;
  const d = new Date(v);
  return Number.isNaN(d.getTime()) ? null : d.toISOString();
}
