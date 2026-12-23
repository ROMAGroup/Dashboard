import { useEffect, useRef, useState, type FormEvent } from "react";
import { Link, useSearchParams } from "react-router-dom";
import {
  Archive,
  ArchiveRestore,
  CalendarPlus,
  Share2,
  ExternalLink,
  Link2,
  Lock,
  MapPin,
  MoreHorizontal,
  Pencil,
  Pin,
  PinOff,
  RefreshCw,
  Trash2,
  Video,
  X,
} from "lucide-react";
import { api, useMutation, useQuery } from "../api";
import { useApp } from "../context";
import { fmt, timeAgo, whenLabel } from "../lib/dates";
import { KINDS } from "../lib/kinds";
import type { ChecklistItem, Entry, EntryDetail, InfoType, Kind } from "../types";
import { EntryForm, entryToInput } from "./EntryForm";
import { EntryRow, KindIcon, dueLabel, goalTone } from "./EntryRow";
import { Markdown } from "./Markdown";
import {
  Avatar,
  Badge,
  Button,
  ConfirmButton,
  Dot,
  ErrorNote,
  IconButton,
  LeftOut,
  Menu,
  MenuItem,
  Progress,
  Skeleton,
  StatusBadge,
  TrendChart,
  toast,
} from "./ui";
import { describeAction } from "../pages/History";

export function EntryPanel() {
  const [params] = useSearchParams();
  const { closePanel, openEntry } = useApp();
  const id = params.get("e");
  const newKind = params.get("new") as Kind | null;
  const panelRef = useRef<HTMLDivElement>(null);
  const [editing, setEditing] = useState(false);

  useEffect(() => setEditing(false), [id]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector(".menu")) closePanel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [closePanel]);

  // Move focus into the panel when it opens, and back when it closes.
  // Remember what had focus before the panel rendered (children may autofocus).
  const [prev] = useState(() => document.activeElement as HTMLElement | null);
  useEffect(() => {
    // Keep focus if a field inside already took it (the title of a new entry).
    if (!panelRef.current?.contains(document.activeElement)) panelRef.current?.focus();
    return () => prev?.focus?.();
  }, [prev]);

  return (
    <>
      <div className="panel-scrim" onClick={closePanel} aria-hidden />
      <aside className="panel" ref={panelRef} tabIndex={-1} role="dialog" aria-modal="false" aria-label={newKind ? `New ${newKind}` : "Entry"}>
        {newKind && KINDS[newKind] ? (
          <div className="panel-inner">
            <div className="panel-head">
              <KindIcon kind={newKind} />
              <h2 className="panel-kind">New {KINDS[newKind].label.toLowerCase()}</h2>
              <IconButton icon={X} label="Close" onClick={closePanel} />
            </div>
            <EntryForm
              kind={newKind}
              entry={null}
              preset={params}
              onSaved={(e) => {
                toast(`${KINDS[e.kind].label} added`);
                openEntry(e.id);
              }}
              onCancel={closePanel}
            />
          </div>
        ) : id ? (
          <EntryView id={Number(id)} editing={editing} setEditing={setEditing} />
        ) : null}
      </aside>
    </>
  );
}

function EntryView({ id, editing, setEditing }: { id: number; editing: boolean; setEditing: (v: boolean) => void }) {
  const { closePanel, team, can, userName } = useApp();
  const [params] = useSearchParams();
  const { data, error, loading } = useQuery<EntryDetail>(`/entries/${id}`);
  const { run, busy, error: actionError } = useMutation();
  const [tab, setTab] = useState<"comments" | "history">("comments");

  if (loading && !data)
    return (
      <div className="panel-inner">
        <div className="panel-head">
          <span />
          <IconButton icon={X} label="Close" onClick={closePanel} />
        </div>
        <Skeleton rows={6} />
      </div>
    );
  if (error || !data)
    return (
      <div className="panel-inner">
        <div className="panel-head">
          <span />
          <IconButton icon={X} label="Close" onClick={closePanel} />
        </div>
        <p className="error-note">{error?.status === 404 ? "This entry doesn't exist, or you don't have access to it." : error?.message}</p>
      </div>
    );

  const e = data.entry;
  const t = team(e.team_id);
  const save = (patch: Partial<Entry>) => run(() => api.put<Entry>(`/entries/${e.id}`, { ...entryToInput(e), ...patch }), true);
  const toggleItem = (key: "key_results" | "action_items", i: number) => {
    const items: ChecklistItem[] = (e.data[key] ?? []).map((x: ChecklistItem, j: number) => (j === i ? { ...x, done: !x.done } : x));
    save({ data: { ...e.data, [key]: items } });
  };

  if (editing)
    return (
      <div className="panel-inner">
        <div className="panel-head">
          <KindIcon kind={e.kind} />
          <h2 className="panel-kind">Edit {KINDS[e.kind].label.toLowerCase()}</h2>
          <IconButton icon={X} label="Close" onClick={closePanel} />
        </div>
        <EntryForm
          kind={e.kind}
          entry={e}
          preset={params}
          onSaved={() => {
            toast("Saved");
            setEditing(false);
          }}
          onCancel={() => setEditing(false)}
        />
      </div>
    );

  const link = `${window.location.origin}${window.location.pathname}?e=${e.id}`;
  const canShare = typeof navigator.share === "function";
  const share = async () => {
    try {
      await navigator.share({ title: e.title, url: link });
    } catch {
      /* closed the share sheet */
    }
  };
  const dated = Boolean(e.date_start || e.date_end) && ["meeting", "event", "milestone", "goal"].includes(e.kind);

  const copyLink = async () => {
    const url = link;
    try {
      await navigator.clipboard.writeText(url);
      toast("Link copied");
    } catch {
      toast("Couldn't copy the link", "bad");
    }
  };

  return (
    <div className="panel-inner">
      <div className="panel-head">
        <KindIcon kind={e.kind} />
        <span className="panel-kind">{KINDS[e.kind].label}</span>
        {e.archived_at && <Badge tone="muted">Archived</Badge>}
        <span className="grow" />
        {e.can_edit && !e.archived_at && (
          <Button size="sm" icon={Pencil} onClick={() => setEditing(true)}>
            Edit
          </Button>
        )}
        <Menu
          align="end"
          trigger={({ toggle, open, id: mid }) => <IconButton icon={MoreHorizontal} label="More actions" onClick={toggle} aria-expanded={open} aria-controls={mid} aria-haspopup="menu" />}
        >
          {(close) => (
            <>
              <MenuItem
                icon={Link2}
                onSelect={() => {
                  close();
                  copyLink();
                }}
              >
                Copy link
              </MenuItem>
              {canShare && (
                <MenuItem
                  icon={Share2}
                  onSelect={() => {
                    close();
                    share();
                  }}
                >
                  Share…
                </MenuItem>
              )}
              {dated && (
                <MenuItem
                  icon={CalendarPlus}
                  hint="Download it for your own calendar app"
                  onSelect={() => {
                    close();
                    window.location.href = `/api/entries/${e.id}/calendar.ics`;
                  }}
                >
                  Add to my calendar
                </MenuItem>
              )}
              {e.can_edit && e.kind !== "monitor" && (
                <MenuItem
                  icon={e.pinned ? PinOff : Pin}
                  onSelect={() => {
                    close();
                    save({ pinned: !e.pinned });
                  }}
                >
                  {e.pinned ? "Unpin" : "Pin to overview"}
                </MenuItem>
              )}
              {can("entries.archive") && (e.source === "dashboard" || can("integrations.manage")) && !e.archived_at && (
                <MenuItem
                  icon={Archive}
                  hint="Hidden from views, kept in history"
                  onSelect={() => {
                    close();
                    run(() => api.del(`/entries/${e.id}`)).then((r) => r && toast("Archived"));
                  }}
                >
                  Archive
                </MenuItem>
              )}
              {e.archived_at && can("entries.archive") && (
                <MenuItem
                  icon={ArchiveRestore}
                  onSelect={() => {
                    close();
                    run(() => api.post(`/entries/${e.id}/restore`)).then((r) => r && toast("Restored"));
                  }}
                >
                  Restore
                </MenuItem>
              )}
            </>
          )}
        </Menu>
        <IconButton icon={X} label="Close" onClick={closePanel} />
      </div>

      <h2 className="panel-title">{e.title}</h2>
      <div className="panel-meta">
        {whenLabel(e) && e.kind !== "goal" && <span>{whenLabel(e)}</span>}
        {e.kind === "goal" && dueLabel(e) && <span className={dueLabel(e)!.overdue ? "text-bad" : ""}>{dueLabel(e)!.text}</span>}
        {e.status && <StatusBadge status={e.status} />}
        {t && (
          <span className="meta-team">
            <Dot color={t.color} />
            {t.name}
          </span>
        )}
        {e.visibility === "team" && (
          <span className="meta-private">
            <Lock size={13} aria-hidden /> Team only
          </span>
        )}
        {e.source === "google" && (
          <span className="meta-private">
            <RefreshCw size={13} aria-hidden /> From Google Calendar, edit it there
          </span>
        )}
        {e.synced_to_google && (
          <span className="meta-private">
            <RefreshCw size={13} aria-hidden /> On Google Calendar
          </span>
        )}
      </div>
      {e.tags.length > 0 && (
        <div className="tag-list">
          {e.tags.map((tag) => (
            <Link key={tag} className="meta-tag" to={`/search?tag=${encodeURIComponent(tag)}`}>
              #{tag}
            </Link>
          ))}
        </div>
      )}
      <ErrorNote>{actionError}</ErrorNote>

      <div className="panel-body">
        {(e.kind === "meeting" || e.kind === "event") && <WhereWho e={e} />}
        {e.kind === "goal" && <GoalBody e={e} children={data.children} more={!!data.children_left_out} onToggle={(i) => toggleItem("key_results", i)} busy={busy} />}
        {e.kind === "monitor" && <MonitorBody e={e} />}
        {e.kind === "info" && <InfoBody e={e} />}
        {(e.kind === "milestone" || e.kind === "goal") && e.data.owner && (
          <p className="owner-line">
            <Avatar name={userName(e.data.owner)} size={20} /> Owned by {userName(e.data.owner)}
          </p>
        )}
        {e.body && (
          <section className="panel-section">
            {e.kind === "meeting" && <h3>Agenda</h3>}
            <Markdown>{e.body}</Markdown>
          </section>
        )}
        {e.kind === "meeting" && (
          <>
            {e.data.outcome && (
              <section className="panel-section">
                <h3>Outcome</h3>
                <Markdown>{e.data.outcome}</Markdown>
              </section>
            )}
            {(e.data.action_items ?? []).length > 0 && (
              <section className="panel-section">
                <h3>Action items</h3>
                <Checklist items={e.data.action_items} canEdit={e.can_edit} onToggle={(i) => toggleItem("action_items", i)} />
              </section>
            )}
          </>
        )}
        {!e.body && e.kind === "note" && <p className="muted">This note is empty.</p>}
      </div>

      <div className="panel-tabs" role="tablist">
        <button role="tab" aria-selected={tab === "comments"} onClick={() => setTab("comments")}>
          Comments {data.comments.length > 0 && <span className="count">{data.comments.length}</span>}
        </button>
        <button role="tab" aria-selected={tab === "history"} onClick={() => setTab("history")}>
          History
        </button>
      </div>
      {tab === "comments" ? (
        <Comments entryId={e.id} detail={data} />
      ) : (
        <ol className="mini-history">
          {data.history.map((h) => (
            <li key={h.id}>
              <Avatar name={h.actor_name ?? "System"} size={20} />
              <span>
                <strong>{h.actor_name ?? "Sync"}</strong> {describeAction(h)}
                <time dateTime={h.at} title={new Date(h.at).toLocaleString()}>
                  {timeAgo(h.at)}
                </time>
              </span>
            </li>
          ))}
        </ol>
      )}
      <p className="panel-foot">
        Added by {e.created_by_name ?? "Google Calendar"} {timeAgo(e.created_at)}
        {e.updated_by_name && e.updated_at !== e.created_at && <> · edited by {e.updated_by_name} {timeAgo(e.updated_at)}</>}
        {e.archived_at && can("entries.delete") && (
          <span className="purge">
            <ConfirmButton
              label="Delete permanently"
              icon={Trash2}
              confirm="Delete for good? History keeps only that something was removed."
              onConfirm={() => run(() => api.post(`/entries/${e.id}/purge`)).then((r) => r && closePanel())}
            />
          </span>
        )}
      </p>
    </div>
  );
}

function WhereWho({ e }: { e: Entry }) {
  const { userName } = useApp();
  const attendees: number[] = e.data.attendees ?? [];
  const safeLink = typeof e.data.link === "string" && /^https?:\/\//i.test(e.data.link) ? e.data.link : null;
  if (!e.data.location && !safeLink && attendees.length === 0) return null;
  return (
    <section className="panel-section where-who">
      {e.data.location && (
        <p>
          <MapPin size={15} aria-hidden /> {e.data.location}
        </p>
      )}
      {safeLink && (
        <p>
          <Video size={15} aria-hidden />
          <a href={safeLink} target="_blank" rel="noopener noreferrer">
            Join the call <ExternalLink size={12} aria-hidden />
          </a>
        </p>
      )}
      {attendees.length > 0 && (
        <div className="attendees" aria-label="Attendees">
          {attendees.map((id) => (
            <span key={id} className="attendee">
              <Avatar name={userName(id)} size={20} />
              {userName(id)}
            </span>
          ))}
        </div>
      )}
    </section>
  );
}

function Checklist({ items, canEdit, onToggle }: { items: ChecklistItem[]; canEdit: boolean; onToggle: (i: number) => void }) {
  const { userName } = useApp();
  return (
    <ul className="checklist">
      {items.map((it, i) => (
        <li key={i} className={it.done ? "is-done" : ""}>
          <label>
            <input type="checkbox" checked={it.done} disabled={!canEdit} onChange={() => onToggle(i)} />
            <span>{it.text}</span>
          </label>
          {it.owner && <span className="checklist-owner">{userName(it.owner)}</span>}
        </li>
      ))}
    </ul>
  );
}

function GoalBody({ e, children, more, onToggle }: { e: Entry; children: Entry[]; more: boolean; onToggle: (i: number) => void; busy: boolean }) {
  const krs: ChecklistItem[] = e.data.key_results ?? [];
  const { openNew } = useApp();
  return (
    <>
      <section className="panel-section goal-progress">
        <div className="goal-progress-head">
          <span className="num big-num">{e.progress ?? 0}%</span>
          <span className="muted">{krs.length ? `${krs.filter((k) => k.done).length} of ${krs.length} key results done` : "Progress set by hand"}</span>
        </div>
        <Progress value={e.progress ?? 0} tone={goalTone(e)} label="Goal progress" />
      </section>
      {krs.length > 0 && (
        <section className="panel-section">
          <h3>Key results</h3>
          <Checklist items={krs} canEdit={e.can_edit} onToggle={onToggle} />
        </section>
      )}
      <section className="panel-section">
        <div className="section-head-row">
          <h3>Smaller goals</h3>
          {e.can_edit && (
            <Button size="sm" variant="ghost" onClick={() => openNew("goal", { parent: String(e.id), ...(e.team_id ? { team_id: String(e.team_id) } : {}) })}>
              Add one
            </Button>
          )}
        </div>
        <LeftOut when={more} />
        {children.length ? (
          <div className="rows">{children.map((c) => <EntryRow key={c.id} e={c} showKind={false} />)}</div>
        ) : (
          <p className="muted">Break this goal down when it helps.</p>
        )}
      </section>
    </>
  );
}

function MonitorBody({ e }: { e: Entry }) {
  const [value, setValue] = useState("");
  const [note, setNote] = useState("");
  const { run, busy, error } = useMutation();
  const { can } = useApp();
  const unit = e.data.unit ? ` ${e.data.unit}` : "";
  const last = e.readings[e.readings.length - 1];
  const prev = e.readings[e.readings.length - 2];
  const submit = async (ev: FormEvent) => {
    ev.preventDefault();
    const n = Number(value);
    if (!value.trim() || !Number.isFinite(n)) return;
    const ok = await run(() => api.post(`/entries/${e.id}/readings`, { value: n, note }));
    if (ok) {
      setValue("");
      setNote("");
      toast("Reading logged");
    }
  };
  return (
    <>
      <section className="panel-section monitor-now">
        <div>
          <span className="num big-num">{last ? fmtNum(last.value) : "–"}</span>
          <span className="muted">{unit}</span>
          {last && prev && <Delta now={last.value} before={prev.value} />}
        </div>
        <p className="muted">
          {e.data.target != null && <>Target {fmtNum(e.data.target)}{unit}. </>}
          {e.data.warn_above != null && <>Warns above {fmtNum(e.data.warn_above)}. </>}
          {e.data.warn_below != null && <>Warns below {fmtNum(e.data.warn_below)}. </>}
          {last && <>Last logged {timeAgo(last.at)}.</>}
        </p>
        <TrendChart readings={e.readings} target={e.data.target} warnAbove={e.data.warn_above} warnBelow={e.data.warn_below} width={480} height={120} label={`${e.title} over time`} />
      </section>
      {can("readings.log") && !e.archived_at && (
        <form className="reading-form" onSubmit={submit}>
          <input inputMode="decimal" aria-label="New reading" placeholder={`New reading${unit}`} value={value} onChange={(ev) => setValue(ev.target.value)} />
          <input aria-label="Note (optional)" placeholder="Note (optional)" value={note} onChange={(ev) => setNote(ev.target.value)} />
          <Button type="submit" variant="primary" size="sm" busy={busy}>
            Log
          </Button>
        </form>
      )}
      <ErrorNote>{error}</ErrorNote>
      {e.data.source_url && /^https?:\/\//i.test(e.data.source_url) && (
        <p>
          <a href={e.data.source_url} target="_blank" rel="noopener noreferrer">
            Where this number comes from <ExternalLink size={12} aria-hidden />
          </a>
        </p>
      )}
      {e.readings.length > 0 && (
        <details className="panel-section">
          <summary>All readings ({e.readings.length})</summary>
          <table className="table compact">
            <thead>
              <tr>
                <th>When</th>
                <th className="num">Value</th>
                <th>Note</th>
              </tr>
            </thead>
            <tbody>
              {[...e.readings].reverse().map((r) => (
                <tr key={r.id}>
                  <td>{fmt.short(new Date(r.at))}</td>
                  <td className="num">{fmtNum(r.value)}</td>
                  <td>{r.note}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </details>
      )}
    </>
  );
}

export function fmtNum(n: number): string {
  return new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 }).format(n);
}

export function Delta({ now, before }: { now: number; before: number }) {
  const d = now - before;
  if (d === 0) return <span className="delta">no change</span>;
  return (
    <span className="delta">
      {d > 0 ? "+" : "−"}
      {fmtNum(Math.abs(d))} since last
    </span>
  );
}

function InfoBody({ e }: { e: Entry }) {
  const types = useQuery<InfoType[]>("/info-types").data ?? [];
  const { userName } = useApp();
  const type = types.find((t) => t.id === e.info_type_id);
  if (!type) return null;
  const values = e.data.values ?? {};
  return (
    <section className="panel-section">
      <p className="muted">{type.name}</p>
      <dl className="info-dl">
        {type.fields.map((f) => {
          const v = values[f.key];
          if (v === undefined || v === null || v === "") return null;
          let shown: React.ReactNode = String(v);
          if (f.type === "checkbox") shown = v ? "Yes" : "No";
          if (f.type === "person") shown = userName(v);
          if (f.type === "date") shown = fmt.day(new Date(`${v}T00:00`));
          if (f.type === "number") shown = fmtNum(v);
          if (f.type === "url" && /^(https?:|mailto:)/i.test(String(v)))
            shown = (
              <a href={String(v)} target="_blank" rel="noopener noreferrer">
                {String(v).replace(/^https?:\/\//, "")}
              </a>
            );
          if (f.type === "longtext") shown = <Markdown>{String(v)}</Markdown>;
          return (
            <div key={f.key}>
              <dt>{f.label}</dt>
              <dd>{shown}</dd>
            </div>
          );
        })}
      </dl>
    </section>
  );
}

function Comments({ entryId, detail }: { entryId: number; detail: EntryDetail }) {
  const { can } = useApp();
  const [body, setBody] = useState("");
  const { run, busy, error } = useMutation();
  const submit = async (ev: FormEvent) => {
    ev.preventDefault();
    if (!body.trim()) return;
    const ok = await run(() => api.post(`/entries/${entryId}/comments`, { body }));
    if (ok) setBody("");
  };
  return (
    <div className="comments" role="tabpanel">
      {detail.comments.length === 0 && <p className="muted">No comments yet.</p>}
      {detail.comments.map((c) => (
        <article key={c.id} className="comment">
          <Avatar name={c.user_name} size={24} />
          <div>
            <p className="comment-head">
              <strong>{c.user_name ?? "Former member"}</strong>
              <time dateTime={c.created_at} title={new Date(c.created_at).toLocaleString()}>
                {timeAgo(c.created_at)}
              </time>
              {c.can_delete && (
                <button className="link-btn" onClick={() => run(() => api.del(`/comments/${c.id}`))}>
                  Delete
                </button>
              )}
            </p>
            <Markdown>{c.body}</Markdown>
          </div>
        </article>
      ))}
      {can("comments.add") && (
        <form onSubmit={submit} className="comment-form">
          <textarea
            rows={2}
            aria-label="Write a comment"
            placeholder="Write a comment"
            value={body}
            onChange={(ev) => setBody(ev.target.value)}
            onKeyDown={(ev) => {
              if (ev.key === "Enter" && (ev.metaKey || ev.ctrlKey)) submit(ev);
            }}
          />
          <ErrorNote>{error}</ErrorNote>
          <Button type="submit" size="sm" busy={busy} disabled={!body.trim()}>
            Comment
          </Button>
        </form>
      )}
    </div>
  );
}
