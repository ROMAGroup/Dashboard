import { useState } from "react";
import { GanttChart } from "lucide-react";
import { useQuery } from "../api";
import { useApp } from "../context";
import { addDays, dayKey, dayParams, entryWhen, fmt, inDays, startOfDay } from "../lib/dates";
import { KINDS } from "../lib/kinds";
import type { Entry, Kind } from "../types";
import { EntryRow } from "../components/EntryRow";
import { Segmented } from "../components/inputs";
import { PageHeader } from "../components/Page";
import { Empty, LeftOut, Skeleton } from "../components/ui";

const TIMELINE_KINDS: Kind[] = ["milestone", "meeting", "event", "goal"];

export function Timeline() {
  const { withLens } = useApp();
  const [range, setRange] = useState<"upcoming" | "past">("upcoming");
  const [kinds, setKinds] = useState<Kind[]>(TIMELINE_KINDS);
  const today = startOfDay(new Date());
  const from = range === "upcoming" ? today : addDays(today, -183);
  const to = range === "upcoming" ? addDays(today, 366) : addDays(today, -1);
  const { data, loading, leftOut } = useQuery<Entry[]>(
    kinds.length ? withLens(`/entries?kind=${kinds.join(",")}${dayParams(from, to)}&sort=${range === "upcoming" ? "date" : "-date"}&limit=1000`) : null,
  );

  // The server orders by UTC; days are the viewer's, so order again.
  const forward = range === "upcoming" ? 1 : -1;
  const items = (data ?? []).filter((e) => inDays(e, from, to)).sort((a, b) => forward * (entryWhen(a)!.getTime() - entryWhen(b)!.getTime()));
  // Group by month, then day.
  const months: { key: string; label: string; days: { key: string; date: Date; items: Entry[] }[] }[] = [];
  for (const e of items) {
    const when = entryWhen(e)!;
    const mk = `${when.getFullYear()}-${when.getMonth()}`;
    let m = months[months.length - 1];
    if (!m || m.key !== mk) {
      m = { key: mk, label: fmt.month(when), days: [] };
      months.push(m);
    }
    const dk = dayKey(when);
    let d = m.days[m.days.length - 1];
    if (!d || d.key !== dk) {
      d = { key: dk, date: when, items: [] };
      m.days.push(d);
    }
    d.items.push(e);
  }

  const toggle = (k: Kind) => setKinds((ks) => (ks.includes(k) ? ks.filter((x) => x !== k) : [...ks, k]));

  return (
    <div className="page narrow">
      <PageHeader
        title="Timeline"
        lead="Milestones, meetings, events and goal deadlines in order."
        actions={
          <Segmented
            label="Range"
            value={range}
            onChange={setRange}
            options={[
              { value: "upcoming", label: "Ahead" },
              { value: "past", label: "Behind" },
            ]}
          />
        }
      />
      <div className="filter-chips" role="group" aria-label="Show">
        {TIMELINE_KINDS.map((k) => (
          <button key={k} className={`chip ${kinds.includes(k) ? "is-on" : ""}`} aria-pressed={kinds.includes(k)} onClick={() => toggle(k)}>
            {KINDS[k].plural}
          </button>
        ))}
      </div>
      <LeftOut when={leftOut} />
      {loading && !data ? (
        <Skeleton rows={8} />
      ) : months.length === 0 ? (
        <Empty icon={GanttChart} title={range === "upcoming" ? "Nothing ahead yet" : "Nothing in the last six months"}>
          Add milestones for the big points the project must reach, and they'll line up here.
        </Empty>
      ) : (
        <div className="timeline">
          {months.map((m) => (
            <section key={m.key} className="timeline-month">
              <h2 className="timeline-month-label">{m.label}</h2>
              {m.days.map((d) => (
                <div key={d.key} className={`timeline-day ${d.key === dayKey(today) ? "is-today" : ""}`}>
                  <div className="timeline-date">
                    <span className="timeline-dow">{d.key === dayKey(today) ? "Today" : fmt.weekday(d.date)}</span>
                    <span className="timeline-dnum num">{d.date.getDate()}</span>
                  </div>
                  <div className="rows">
                    {d.items.map((e) => (
                      <EntryRow key={e.id} e={e} />
                    ))}
                  </div>
                </div>
              ))}
            </section>
          ))}
        </div>
      )}
    </div>
  );
}
