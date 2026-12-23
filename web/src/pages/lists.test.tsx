// The pages that list by day or by parent, with a stand-in server.
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Entry } from "../types";
import { Goals } from "./Goals";
import { historyPath } from "./History";
import { KindList } from "./KindList";
import { Timeline } from "./Timeline";

let served: Partial<Entry>[] = [];
let asked: string[] = [];
let leftOut = false;
vi.mock("../api", () => ({
  useQuery: (path: string | null) => {
    if (path?.startsWith("/entries")) asked.push(path);
    return { data: path?.startsWith("/entries") ? served : [], loading: false, leftOut };
  },
}));
vi.mock("../context", () => ({ useApp: () => ({ withLens: (p: string) => p, can: () => false, lens: null, openNew: () => {} }) }));
vi.mock("../components/EntryRow", () => ({ EntryRow: ({ e }: { e: Entry }) => <b>{e.title}</b> }));

const titles = (page: React.ReactElement) => [...renderToStaticMarkup(page).matchAll(/<b>([^<]*)<\/b>/g)].map((m) => m[1]);
const meeting = (title: string, day: number, hour: number): Partial<Entry> => ({
  id: day * 100 + hour,
  kind: "meeting",
  title,
  all_day: false,
  date_start: new Date(2026, 11, day, hour).toISOString(),
  date_end: null,
  data: {},
});

describe("lists by the viewer's day", () => {
  beforeEach(() => {
    vi.useFakeTimers({ now: new Date(2026, 11, 22, 9) });
    asked = [];
  });
  afterEach(() => void vi.useRealTimers());

  it("shows all of today and nothing of last night", () => {
    served = [meeting("last night", 21, 23), meeting("just after midnight", 22, 0), meeting("tonight", 22, 23)];
    for (const page of [<Timeline key="t" />, <KindList key="k" kind="meeting" />]) {
      expect(titles(page)).toEqual(["just after midnight", "tonight"]);
      expect(asked.pop()).toContain("&from=2026-12-21");
    }
  });

  it("gives each day of the timeline one heading, in order", () => {
    // As a server that sorts UTC dates sends them to a viewer in Texas.
    const holiday = { ...meeting("holiday", 23, 0), all_day: true, date_start: "2026-12-23" };
    served = [holiday, meeting("evening", 22, 20), meeting("morning", 23, 9)];
    expect(titles(<Timeline />)).toEqual(["evening", "holiday", "morning"]);
    expect(renderToStaticMarkup(<Timeline />).match(/class="timeline-day/g)).toHaveLength(2);
  });
});

it("says when the server left some of a list out", () => {
  served = [{ id: 1, kind: "goal", title: "one", status: "on_track", parent_id: null }];
  const says = () => [<Goals key="g" />, <Timeline key="t" />, <KindList key="k" kind="note" />].map((p) => renderToStaticMarkup(p).includes("This isn&#x27;t everything"));
  expect(says()).toEqual([false, false, false]);
  leftOut = true;
  expect(says()).toEqual([true, true, true]);
  leftOut = false;
});

it("keeps an open part of a finished goal on the Active list", () => {
  served = [
    { id: 1, kind: "goal", title: "finished", status: "done", parent_id: null },
    { id: 2, kind: "goal", title: "late", status: "off_track", parent_id: 1 },
  ];
  expect(titles(<Goals />)).toEqual(["late"]);
});

describe("history", () => {
  it("shows sign-ins whatever team is picked, and changes of that team", () => {
    const team = (path: string) => `${path}&team=2`;
    expect(historyPath("", false, team)).toBe("/activity?limit=100&team=2");
    expect(historyPath("7", true, team)).toBe("/activity?limit=100&actor=7&access=true");
  });
});
