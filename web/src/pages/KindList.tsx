import { useState } from "react";
import { Plus } from "lucide-react";
import { useQuery } from "../api";
import { useApp } from "../context";
import { dayKey, entryWhen, startOfDay } from "../lib/dates";
import { KINDS } from "../lib/kinds";
import type { Entry, Kind } from "../types";
import { EntryRow } from "../components/EntryRow";
import { Segmented } from "../components/inputs";
import { PageHeader, Section } from "../components/Page";
import { Button, Empty, Skeleton } from "../components/ui";

const LEADS: Partial<Record<Kind, string>> = {
  note: "Decisions in progress, ideas and things worth remembering.",
  meeting: "Agendas before, outcomes and action items after.",
};

export function KindList({ kind }: { kind: Kind }) {
  const { withLens, openNew, can, lens } = useApp();
  const meta = KINDS[kind];
  const [q, setQ] = useState("");
  const [tag, setTag] = useState("");
  const [when, setWhen] = useState<"upcoming" | "past">("upcoming");
  const isMeeting = kind === "meeting";
  const today = dayKey(startOfDay(new Date()));
  const params = new URLSearchParams({ kind });
  if (q.trim()) params.set("q", q.trim());
  if (tag) params.set("tag", tag);
  if (isMeeting) {
    if (when === "upcoming") {
      params.set("from", today);
      params.set("sort", "date");
    } else {
      params.set("to", today);
      params.set("sort", "-date");
    }
  }
  const { data, loading } = useQuery<Entry[]>(withLens(`/entries?${params}`));
  const tags = useQuery<{ tag: string; count: number }[]>("/tags").data ?? [];
  const items = (data ?? []).filter((e) => !isMeeting || when === "past" || (entryWhen(e) ?? new Date()) >= startOfDay(new Date()));
  const openActions = isMeeting ? items.flatMap((m) => (m.data.action_items ?? []).filter((a: { done: boolean }) => !a.done).map(() => m)) : [];

  return (
    <div className="page narrow">
      <PageHeader
        title={meta.plural}
        lead={LEADS[kind]}
        actions={
          can("entries.create") && (
            <Button variant="primary" icon={Plus} onClick={() => openNew(kind, lens ? { team_id: String(lens) } : {})}>
              New {meta.label.toLowerCase()}
            </Button>
          )
        }
      />
      <div className="toolbar">
        <input type="search" className="toolbar-search" placeholder={`Search ${meta.plural.toLowerCase()}`} aria-label={`Search ${meta.plural.toLowerCase()}`} value={q} onChange={(e) => setQ(e.target.value)} />
        <select aria-label="Filter by tag" value={tag} onChange={(e) => setTag(e.target.value)}>
          <option value="">All tags</option>
          {tags.map((t) => (
            <option key={t.tag} value={t.tag}>
              #{t.tag}
            </option>
          ))}
        </select>
        {isMeeting && (
          <Segmented
            label="When"
            value={when}
            onChange={setWhen}
            options={[
              { value: "upcoming", label: "Upcoming" },
              { value: "past", label: "Past" },
            ]}
          />
        )}
      </div>
      {isMeeting && when === "past" && openActions.length > 0 && (
        <p className="form-note">{openActions.length} action item{openActions.length === 1 ? " is" : "s are"} still open from past meetings.</p>
      )}
      {loading && !data ? (
        <Skeleton rows={6} />
      ) : items.length === 0 ? (
        <Empty
          icon={meta.icon}
          title={q || tag ? "Nothing matches" : isMeeting && when === "upcoming" ? "No upcoming meetings" : `No ${meta.plural.toLowerCase()} yet`}
          action={
            !q && !tag && can("entries.create") ? (
              <Button size="sm" onClick={() => openNew(kind, lens ? { team_id: String(lens) } : {})}>
                New {meta.label.toLowerCase()}
              </Button>
            ) : undefined
          }
        />
      ) : kind === "note" ? (
        <NoteGroups items={items} />
      ) : (
        <div className="rows">
          {items.map((e) => (
            <EntryRow key={e.id} e={e} showKind={false} />
          ))}
        </div>
      )}
    </div>
  );
}

function NoteGroups({ items }: { items: Entry[] }) {
  const pinned = items.filter((e) => e.pinned);
  const rest = items.filter((e) => !e.pinned);
  return (
    <>
      {pinned.length > 0 && (
        <Section title="Pinned">
          <div className="rows">
            {pinned.map((e) => (
              <EntryRow key={e.id} e={e} showKind={false} />
            ))}
          </div>
        </Section>
      )}
      <Section title={pinned.length ? "Everything else" : "Recently edited"}>
        <div className="rows">
          {rest.map((e) => (
            <EntryRow key={e.id} e={e} showKind={false} />
          ))}
        </div>
      </Section>
    </>
  );
}
