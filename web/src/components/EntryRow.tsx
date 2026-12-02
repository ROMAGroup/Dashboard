import { Lock, MessageSquare, Pin, RefreshCw } from "lucide-react";
import { useApp } from "../context";
import { daysUntil, fmt, parseDate, whenLabel } from "../lib/dates";
import { KINDS } from "../lib/kinds";
import type { Entry } from "../types";
import { Dot, Progress, StatusBadge } from "./ui";

export function KindIcon({ kind, size = 16 }: { kind: Entry["kind"]; size?: number }) {
  const Icon = KINDS[kind].icon;
  return (
    <span className={`kind-icon kind-${kind}`} aria-hidden>
      <Icon size={size} />
    </span>
  );
}

export function goalTone(e: Entry) {
  return e.status === "off_track" ? "bad" : e.status === "at_risk" ? "warn" : e.status === "done" ? "accent" : "good";
}

export function dueLabel(e: Entry): { text: string; overdue: boolean } | null {
  if (!e.date_end) return null;
  const d = parseDate(e.date_end, true);
  const n = daysUntil(d);
  const done = e.status === "done";
  if (done) return { text: `Was due ${fmt.short(d)}`, overdue: false };
  if (n < 0) return { text: `${-n} day${n === -1 ? "" : "s"} overdue`, overdue: true };
  if (n === 0) return { text: "Due today", overdue: false };
  return { text: `Due in ${n} day${n === 1 ? "" : "s"}`, overdue: false };
}

/** One line for any entry, used in every list. */
export function EntryRow({ e, showKind = true, compact = false }: { e: Entry; showKind?: boolean; compact?: boolean }) {
  const { openEntry, team } = useApp();
  const t = team(e.team_id);
  const due = e.kind === "goal" ? dueLabel(e) : null;
  const when = e.kind !== "goal" && e.kind !== "note" && e.kind !== "info" && e.kind !== "monitor" ? whenLabel(e) : null;
  return (
    <button className={`entry-row ${compact ? "is-compact" : ""} ${e.status === "cancelled" ? "is-cancelled" : ""}`} onClick={() => openEntry(e.id)}>
      {showKind && <KindIcon kind={e.kind} />}
      <span className="entry-row-main">
        <span className="entry-row-title">
          {e.pinned && <Pin size={13} className="pin-mark" aria-label="Pinned" />}
          <span className="truncate">{e.title}</span>
        </span>
        {!compact && (
          <span className="entry-row-meta">
            {when && <span>{when}</span>}
            {due && <span className={due.overdue ? "text-bad" : ""}>{due.text}</span>}
            {t && (
              <span className="meta-team">
                <Dot color={t.color} />
                {t.name}
              </span>
            )}
            {e.tags.slice(0, 3).map((tag) => (
              <span key={tag} className="meta-tag">
                #{tag}
              </span>
            ))}
          </span>
        )}
      </span>
      <span className="entry-row-end">
        {e.kind === "goal" && e.progress !== null && (
          <span className="goal-mini">
            <Progress value={e.progress} tone={goalTone(e)} label={`${e.title} progress`} />
            <span className="num">{e.progress}%</span>
          </span>
        )}
        {e.visibility === "team" && <Lock size={14} aria-label="Team only" className="muted-icon" />}
        {e.source === "google" && <RefreshCw size={14} aria-label="From Google Calendar" className="muted-icon" />}
        {e.comment_count > 0 && (
          <span className="comment-count" aria-label={`${e.comment_count} comments`}>
            <MessageSquare size={13} aria-hidden />
            {e.comment_count}
          </span>
        )}
        {e.kind !== "note" && e.kind !== "info" && e.status && e.status !== "scheduled" && e.status !== "planned" && <StatusBadge status={e.status} />}
      </span>
    </button>
  );
}
