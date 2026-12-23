import { useEffect, useState } from "react";
import { History as HistoryIcon } from "lucide-react";
import { api, useQuery } from "../api";
import { useApp } from "../context";
import { dayKey, fmt, relativeDay } from "../lib/dates";
import { KINDS } from "../lib/kinds";
import type { Activity, Kind } from "../types";
import { PageHeader } from "../components/Page";
import { Avatar, Button, Empty, Skeleton } from "../components/ui";

/** Plain-language sentence for a history row, without the actor's name. */
export function describeAction(a: Activity): string {
  const kind = a.entry_kind && a.entry_kind in KINDS ? KINDS[a.entry_kind as Kind].label.toLowerCase() : "";
  switch (a.action) {
    case "entry.created":
      return `added ${kind ? `a ${kind}` : "an entry"}`;
    case "entry.updated":
      return a.detail ? `${a.detail}` : "edited it";
    case "entry.archived":
      return "archived it";
    case "entry.restored":
      return "restored it";
    case "entry.commented":
      return "commented";
    case "entry.reading":
      return a.detail.toLowerCase();
    case "entry.purged":
      return "permanently deleted an entry";
    case "team.created":
      return "created the team";
    case "team.updated":
      return "edited the team";
    case "team.member":
    case "team.member_removed":
      return a.detail;
    case "position.created":
      return "created the position";
    case "position.updated":
      return "edited the position";
    case "position.archived":
      return "archived the position";
    case "position.restored":
      return "restored the position";
    case "position.appointed":
      return `appointed ${a.detail}`;
    case "position.ended":
      return `ended the term of ${a.detail}`;
    case "body.created":
      return "created the body";
    case "body.updated":
      return "edited the body";
    case "body.moved":
      return `moved the body ${a.detail}`;
    case "motion.opened":
      return "opened voting on";
    case "motion.voted":
      return a.detail ? `voted ${a.detail} on` : "voted on";
    case "motion.withdrawn":
      return "withdrew";
    case "motion.passed":
      return "passed";
    case "motion.failed":
      return "failed";
    case "regulation.adopted":
      return "adopted";
    case "regulation.amended":
      return a.detail ? `amended to ${a.detail}:` : "amended";
    case "regulation.repealed":
      return "repealed";
    case "entry.reading_removed":
      return `removed the reading ${a.detail} from`;
    case "entry.comment_removed":
      return "removed a comment on";
    case "access.signed_in":
      return "signed in";
    case "access.signed_out_everywhere":
      return "signed out everywhere";
    case "access.exported":
      return "downloaded everything";
    case "access.feed_made":
      return "made a calendar feed link";
    case "access.feed_ended":
      return "turned their calendar feed link off";
    case "google.sync":
      return `synced Google Calendar: ${a.detail}`;
    default:
      return a.detail || a.action.replace(/[._]/g, " ");
  }
}

/** Who to name when nobody did it by hand. */
function actorless(a: Activity) {
  if (a.action.startsWith("google")) return "Google Calendar";
  if (a.action === "motion.passed" || a.action === "motion.failed") return "The motion";
  if (a.action.startsWith("position.") || a.action.startsWith("body.") || a.action.startsWith("regulation.")) return "A vote";
  return "Someone";
}

export function ActivityList({ items, compact = false }: { items: Activity[]; compact?: boolean }) {
  const { openEntry } = useApp();
  if (items.length === 0) return <p className="muted">Nothing has happened yet.</p>;
  return (
    <ol className={`activity ${compact ? "is-compact" : ""}`}>
      {items.map((a) => (
        <li key={a.id}>
          <Avatar name={a.actor_name ?? actorless(a)} size={compact ? 20 : 26} />
          <div className="activity-text">
            <p>
              <strong>{a.actor_name ?? actorless(a)}</strong> {describeAction(a)}
              {a.entry_id && a.entry_title !== "(deleted)" ? (
                <>
                  {" "}
                  <button className="link-btn" onClick={() => openEntry(a.entry_id!)}>
                    {a.entry_title}
                  </button>
                </>
              ) : a.entry_title && !a.action.startsWith("google") && !a.action.startsWith("entry.") && a.entry_title !== a.actor_name ? (
                <> · {a.entry_title}</>
              ) : null}
            </p>
            {!compact && a.action === "entry.commented" && a.detail && <p className="activity-quote">{a.detail}</p>}
          </div>
          <time dateTime={a.at} title={new Date(a.at).toLocaleString()}>
            {fmt.time(new Date(a.at))}
          </time>
        </li>
      ))}
    </ol>
  );
}

/** Sign-ins are nobody's team's, so with a team picked they are all shown still. */
export function historyPath(actor: string, access: boolean, withLens: (path: string) => string) {
  const path = `/activity?limit=100${actor && `&actor=${actor}`}`;
  return access ? `${path}&access=true` : withLens(path);
}

export function History() {
  const { withLens, users, can } = useApp();
  const [actor, setActor] = useState<string>("");
  const [access, setAccess] = useState(false);
  const base = historyPath(actor, access, withLens);
  const { data, loading } = useQuery<Activity[]>(base);
  const [more, setMore] = useState<Activity[]>([]);
  const [done, setDone] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setMore([]);
    setDone(false);
  }, [base]);

  const all = [...(data ?? []), ...more];
  const loadMore = async () => {
    const last = all[all.length - 1];
    if (!last) return;
    setBusy(true);
    const next = await api.get<Activity[]>(`${base}&before=${last.id}`).catch(() => []);
    setMore((m) => [...m, ...next]);
    if (next.length < 100) setDone(true);
    setBusy(false);
  };

  const groups: { key: string; items: Activity[] }[] = [];
  for (const a of all) {
    const k = dayKey(new Date(a.at));
    const g = groups[groups.length - 1];
    if (g && g.key === k) g.items.push(a);
    else groups.push({ key: k, items: [a] });
  }

  return (
    <div className="page narrow">
      <PageHeader
        title="History"
        lead="Every change anyone made, newest first. Nothing here can be edited."
        actions={
          <>
            {can("people.manage") && (
              <select aria-label="What to show" value={access ? "access" : ""} onChange={(e) => setAccess(e.target.value === "access")}>
                <option value="">Changes</option>
                <option value="access">Sign-ins and exports</option>
              </select>
            )}
            <select aria-label="Filter by person" value={actor} onChange={(e) => setActor(e.target.value)}>
              <option value="">Everyone</option>
              {users.map((u) => (
                <option key={u.id} value={u.id}>
                  {u.name}
                </option>
              ))}
            </select>
          </>
        }
      />
      {loading && !data ? (
        <Skeleton rows={8} />
      ) : all.length === 0 ? (
        <Empty icon={HistoryIcon} title="No history yet" />
      ) : (
        <>
          {groups.map((g) => (
            <section key={g.key} className="history-day">
              <h2 className="day-heading">
                {relativeDay(new Date(`${g.key}T00:00`))}
                <span className="agenda-date">{fmt.short(new Date(`${g.key}T00:00`))}</span>
              </h2>
              <ActivityList items={g.items} />
            </section>
          ))}
          {!done && (data?.length ?? 0) >= 100 && (
            <Button onClick={loadMore} busy={busy}>
              Load older
            </Button>
          )}
        </>
      )}
    </div>
  );
}
