import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { Check, CalendarCheck, CircleGauge, Gavel, Pin, Target } from "lucide-react";
import { useQuery } from "../api";
import { useApp } from "../context";
import { addDays, dayKey, entryWhen, fmt, occursOn, relativeDay, startOfDay } from "../lib/dates";
import type { Activity, Entry } from "../types";
import { EntryRow, dueLabel } from "../components/EntryRow";
import { PageHeader, Section } from "../components/Page";
import { Button, Empty, LeftOut, Skeleton, TrendChart } from "../components/ui";
import { ActivityList } from "./History";
import { fmtNum } from "../components/EntryPanel";
import { readSeen, saveSeen, unseen } from "../lib/seen";

function greeting(d = new Date()) {
  const h = d.getHours();
  if (h < 5) return "Working late";
  if (h < 12) return "Good morning";
  if (h < 18) return "Good afternoon";
  return "Good evening";
}

const ACTIVE_GOALS = "not_started,on_track,at_risk,off_track";

export function Overview({ teamId }: { teamId?: number }) {
  const app = useApp();
  const { me, can, openNew } = app;
  // A team page passes its own team; otherwise the global lens applies.
  const scope = (p: string) => (teamId ? `${p}${p.includes("?") ? "&" : "?"}team=${teamId}` : app.withLens(p));
  const today = startOfDay(new Date());
  const horizon = addDays(today, 14);
  const upcoming = useQuery<Entry[]>(scope(`/entries?kind=meeting,event,milestone,goal&from=${dayKey(addDays(today, -1))}&to=${dayKey(horizon)}&sort=date`));
  const goals = useQuery<Entry[]>(scope(`/entries?kind=goal&status=${ACTIVE_GOALS}&sort=date`));
  const monitors = useQuery<Entry[]>(scope("/entries?kind=monitor&sort=title"));
  const pinned = useQuery<Entry[]>(scope("/entries?pinned=true&limit=8"));
  const activity = useQuery<Activity[]>(scope("/activity?limit=10"));
  // Only the main overview tracks what you've seen; team pages don't.
  const latest = useQuery<Activity[]>(teamId ? null : "/activity?limit=50");
  const ballots = useQuery<{ ids: number[] }>(teamId ? null : "/motions/waiting");
  const toVote = ballots.data?.ids.length ?? 0;
  const [seenId, setSeenId] = useState(() => readSeen(me.id));
  const newest = latest.data?.[0]?.id;
  useEffect(() => {
    // First visit on this device: start from now rather than listing everything.
    if (seenId === null && newest !== undefined) {
      saveSeen(me.id, newest);
      setSeenId(newest);
    }
  }, [seenId, newest, me.id]);
  const fresh = unseen(latest.data ?? [], seenId, me.id);
  const markSeen = () => {
    if (newest === undefined) return;
    saveSeen(me.id, newest);
    setSeenId(newest);
  };

  // Group dated entries into days, today first. Goals appear on their due day.
  const days: { day: Date; items: Entry[] }[] = [];
  // A multi-day event shows once, on the first day it's in view.
  const seen = new Set<number>();
  for (let d = today; d < horizon; d = addDays(d, 1)) {
    const items = (upcoming.data ?? []).filter(
      (e) => !seen.has(e.id) && (e.kind === "goal" ? e.date_end && dayKey(entryWhen(e)!) === dayKey(d) : occursOn(e, d)),
    );
    items.forEach((e) => seen.add(e.id));
    if (items.length) days.push({ day: d, items });
  }

  const atRiskGoals = (goals.data ?? []).filter((g) => g.status === "at_risk" || g.status === "off_track" || dueLabel(g)?.overdue);
  const warnMonitors = (monitors.data ?? []).filter((m) => m.status === "warn");
  const thisWeek = days.filter((d) => d.day < addDays(today, 7)).reduce((n, d) => n + d.items.length, 0);

  const summary: string[] = [];
  if (upcoming.data) summary.push(thisWeek === 0 ? "Nothing scheduled this week" : `${thisWeek} thing${thisWeek === 1 ? "" : "s"} on the calendar this week`);
  if (atRiskGoals.length) summary.push(`${atRiskGoals.length} goal${atRiskGoals.length === 1 ? "" : "s"} need${atRiskGoals.length === 1 ? "s" : ""} attention`);
  if (toVote) summary.push(`${toVote} motion${toVote === 1 ? "" : "s"} waiting for your vote`);
  if (fresh.length) summary.push(`${fresh.length === 50 ? "50+" : fresh.length} change${fresh.length === 1 ? "" : "s"} since your last visit`);
  if (warnMonitors.length) summary.push(`${warnMonitors.length} monitor${warnMonitors.length === 1 ? " is" : "s are"} out of range`);

  return (
    <div className="page overview">
      {!teamId && (
        <PageHeader
          title={`${greeting()}, ${me.name.split(" ")[0]}`}
          lead={
            <>
              {fmt.longDay(new Date())}
              {summary.length > 0 && <>. {summary.join(", ")}.</>}
            </>
          }
        />
      )}

      <LeftOut when={upcoming.leftOut || goals.leftOut || monitors.leftOut} />
      <div className="overview-grid">
        <div className="col-main">
          {fresh.length > 0 && (
            <Section
              title="Since your last visit"
              className="since-visit"
              action={
                <Button size="sm" variant="ghost" icon={Check} onClick={markSeen}>
                  Mark as seen
                </Button>
              }
            >
              <ActivityList items={fresh.slice(0, 8)} compact />
              {fresh.length > 8 && (
                <Link className="section-link more-link" to="/history">
                  {fresh.length - 8} more in History
                </Link>
              )}
            </Section>
          )}
          <Section title="Coming up" action={<Link className="section-link" to="/calendar">Calendar</Link>}>
            {upcoming.loading && !upcoming.data ? (
              <Skeleton rows={4} />
            ) : days.length === 0 ? (
              <Empty
                icon={CalendarCheck}
                title="Nothing in the next two weeks"
                action={
                  can("entries.create") && (
                    <Button size="sm" onClick={() => openNew("meeting", teamId ? { team_id: String(teamId) } : {})}>
                      Schedule a meeting
                    </Button>
                  )
                }
              />
            ) : (
              <div className="agenda">
                {days.map(({ day, items }) => (
                  <div key={dayKey(day)} className="agenda-day">
                    <h3 className={dayKey(day) === dayKey(today) ? "is-today" : ""}>
                      {relativeDay(day)}
                      <span className="agenda-date">{fmt.short(day)}</span>
                    </h3>
                    <div className="rows">
                      {items.map((e) => (
                        <EntryRow key={e.id} e={e} />
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </Section>

          <Section title="Goals" action={<Link className="section-link" to="/goals">All goals</Link>}>
            {goals.loading && !goals.data ? (
              <Skeleton rows={3} />
            ) : (goals.data ?? []).length === 0 ? (
              <Empty icon={Target} title="No active goals" action={can("entries.create") && <Button size="sm" onClick={() => openNew("goal", teamId ? { team_id: String(teamId) } : {})}>Set a goal</Button>}>
                Goals with key results show progress here as people tick them off.
              </Empty>
            ) : (
              <div className="rows">
                {(goals.data ?? []).slice(0, 8).map((g) => (
                  <EntryRow key={g.id} e={g} />
                ))}
              </div>
            )}
          </Section>
        </div>

        <div className="col-side">
          {(atRiskGoals.length > 0 || warnMonitors.length > 0 || toVote > 0) && (
            <Section title="Needs attention" className="attention">
              <div className="rows">
                {toVote > 0 && (
                  <Link className="ballot-row" to="/governance">
                    <Gavel size={16} aria-hidden />
                    <span>
                      {toVote} motion{toVote === 1 ? " is" : "s are"} waiting for your vote
                    </span>
                  </Link>
                )}
                {[...warnMonitors, ...atRiskGoals].map((e) => (
                  <EntryRow key={e.id} e={e} />
                ))}
              </div>
            </Section>
          )}

          <Section title="Monitors" action={<Link className="section-link" to="/monitors">All</Link>}>
            {(monitors.data ?? []).length === 0 ? (
              monitors.loading ? <Skeleton rows={2} /> : <Empty icon={CircleGauge} title="Nothing monitored yet">Track a number that matters, like community size or build size.</Empty>
            ) : (
              <MonitorList items={monitors.data ?? []} />
            )}
          </Section>

          {(pinned.data ?? []).length > 0 && (
            <Section title={<><Pin size={15} aria-hidden /> Pinned</>}>
              <div className="rows">
                {(pinned.data ?? []).map((e) => (
                  <EntryRow key={e.id} e={e} compact />
                ))}
              </div>
            </Section>
          )}

          <Section title="Recent activity" action={<Link className="section-link" to="/history">History</Link>}>
            {activity.data ? <ActivityList items={activity.data} compact /> : <Skeleton rows={4} />}
          </Section>
        </div>
      </div>
    </div>
  );
}

export function MonitorList({ items }: { items: Entry[] }) {
  const { openEntry } = useApp();
  return (
    <ul className="monitor-list">
      {items.map((m) => {
        const last = m.readings[m.readings.length - 1];
        return (
          <li key={m.id}>
            <button className={`monitor-row ${m.status === "warn" ? "is-warn" : ""}`} onClick={() => openEntry(m.id)}>
              <span className="monitor-name truncate">{m.title}</span>
              <span className="monitor-value num">
                {last ? fmtNum(last.value) : "–"}
                {m.data.unit && <span className="unit"> {m.data.unit}</span>}
              </span>
              <TrendChart readings={m.readings} target={m.data.target} warnAbove={m.data.warn_above} warnBelow={m.data.warn_below} width={96} height={28} label={`${m.title} trend`} />
            </button>
          </li>
        );
      })}
    </ul>
  );
}
