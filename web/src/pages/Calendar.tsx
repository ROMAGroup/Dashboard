import { useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { ChevronLeft, ChevronRight, Plus, RefreshCw } from "lucide-react";
import { useQuery } from "../api";
import { useApp } from "../context";
import { addDays, addMonths, dayKey, entryWhen, fmt, monthGrid, occursOn, parseDate, startOfDay } from "../lib/dates";
import type { Entry, GoogleStatus } from "../types";
import { EntryRow } from "../components/EntryRow";
import { PageHeader } from "../components/Page";
import { Button, IconButton, LeftOut } from "../components/ui";

const WEEKDAYS = Array.from({ length: 7 }, (_, i) =>
  new Intl.DateTimeFormat(undefined, { weekday: "short" }).format(new Date(2026, 1, 1 + i)),
);

export function CalendarPage() {
  const { withLens, openNew, openEntry, can, lens } = useApp();
  const [month, setMonth] = useState(() => new Date(new Date().getFullYear(), new Date().getMonth(), 1));
  const [selected, setSelected] = useState<Date>(() => startOfDay(new Date()));
  const weeks = useMemo(() => monthGrid(month), [month]);
  const first = weeks[0][0];
  const last = weeks[weeks.length - 1][6];
  const { data, leftOut } = useQuery<Entry[]>(
    withLens(`/entries?kind=meeting,event,milestone,goal&from=${dayKey(addDays(first, -1))}&to=${dayKey(addDays(last, 1))}&sort=date&limit=1000`),
  );
  const google = useQuery<GoogleStatus>("/google").data;
  const entries = data ?? [];
  const on = (d: Date) =>
    entries.filter((e) => (e.kind === "goal" ? e.date_end && dayKey(parseDate(e.date_end, true)) === dayKey(d) : occursOn(e, d)));
  const today = dayKey(new Date());
  const selectedItems = on(selected);

  return (
    <div className="page calendar-page">
      <PageHeader
        title={fmt.month(month)}
        lead={
          google?.connected ? (
            <span className="sync-note">
              <RefreshCw size={13} aria-hidden /> Synced with Google Calendar{google.last_sync_at ? `, last ${new Date(google.last_sync_at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}` : ""}
            </span>
          ) : can("integrations.manage") ? (
            <Link to="/settings/integrations">Connect Google Calendar</Link>
          ) : undefined
        }
        actions={
          <div className="cal-nav">
            <IconButton icon={ChevronLeft} label="Previous month" onClick={() => setMonth((m) => addMonths(m, -1))} />
            <Button
              size="sm"
              onClick={() => {
                const n = new Date();
                setMonth(new Date(n.getFullYear(), n.getMonth(), 1));
                setSelected(startOfDay(n));
              }}
            >
              Today
            </Button>
            <IconButton icon={ChevronRight} label="Next month" onClick={() => setMonth((m) => addMonths(m, 1))} />
          </div>
        }
      />
      <LeftOut when={leftOut} />
      <div className="cal-layout">
        <div className="cal" role="grid" aria-label={fmt.month(month)}>
          <div className="cal-row cal-head" role="row">
            {WEEKDAYS.map((w) => (
              <div key={w} role="columnheader">
                {w}
              </div>
            ))}
          </div>
          {weeks.map((week) => (
            <div className="cal-row" role="row" key={dayKey(week[0])}>
              {week.map((d) => {
                const items = on(d);
                const k = dayKey(d);
                const outside = d.getMonth() !== month.getMonth();
                return (
                  <div
                    key={k}
                    role="gridcell"
                    aria-selected={k === dayKey(selected)}
                    className={`cal-cell ${outside ? "is-outside" : ""} ${k === today ? "is-today" : ""} ${k === dayKey(selected) ? "is-selected" : ""}`}
                  >
                    <button className="cal-daynum" onClick={() => setSelected(d)} aria-label={`${fmt.longDay(d)}, ${items.length} item${items.length === 1 ? "" : "s"}`}>
                      {d.getDate()}
                    </button>
                    <div className="cal-items">
                      {items.slice(0, 3).map((e) => (
                        <button key={e.id} className={`cal-chip kind-${e.kind} ${e.status === "cancelled" ? "is-cancelled" : ""}`} onClick={() => openEntry(e.id)} title={e.title}>
                          {!e.all_day && e.date_start && e.kind !== "goal" && <span className="cal-time">{fmt.time(entryWhen(e)!).replace(":00", "")}</span>}
                          <span className="truncate">{e.kind === "goal" ? `Due: ${e.title}` : e.title}</span>
                        </button>
                      ))}
                      {items.length > 3 && (
                        <button className="cal-more" onClick={() => setSelected(d)}>
                          {items.length - 3} more
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          ))}
        </div>
        <aside className="cal-day" aria-label={fmt.longDay(selected)}>
          <div className="section-head">
            <h2>{fmt.longDay(selected)}</h2>
          </div>
          {selectedItems.length ? (
            <div className="rows">
              {selectedItems.map((e) => (
                <EntryRow key={e.id} e={e} />
              ))}
            </div>
          ) : (
            <p className="muted">Nothing on this day.</p>
          )}
          {can("entries.create") && (
            <div className="cal-day-add">
              <Button size="sm" icon={Plus} onClick={() => openNew("meeting", { date: dayKey(selected), ...(lens ? { team_id: String(lens) } : {}) })}>
                Meeting
              </Button>
              <Button size="sm" icon={Plus} onClick={() => openNew("event", { date: dayKey(selected), ...(lens ? { team_id: String(lens) } : {}) })}>
                Event
              </Button>
              <Button size="sm" icon={Plus} onClick={() => openNew("milestone", { date: dayKey(selected), ...(lens ? { team_id: String(lens) } : {}) })}>
                Milestone
              </Button>
            </div>
          )}
        </aside>
      </div>
    </div>
  );
}
