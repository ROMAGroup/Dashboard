import { useMemo, useState, type FormEvent } from "react";
import { Lock, Users } from "lucide-react";
import { api, useMutation, useQuery } from "../api";
import { useApp } from "../context";
import { dayKey, fromDateTimeInput, toDateInput, toDateTimeInput } from "../lib/dates";
import { KINDS, STATUS, STATUSES_FOR } from "../lib/kinds";
import type { ChecklistItem, Entry, InfoType, Kind } from "../types";
import { ChecklistEditor, PeoplePicker, PersonSelect, Segmented, TagInput } from "./inputs";
import { Button, ErrorNote, Field } from "./ui";

/** The body the API expects for create and update. */
const TITLE_HINT: Record<Kind, string> = {
  note: "What's this about?",
  meeting: "Weekly sync",
  event: "Name of the event",
  goal: "What does done look like?",
  milestone: "What must the project reach?",
  monitor: "What number are you watching?",
  info: "Name",
};

export function entryToInput(e: Entry) {
  return {
    kind: e.kind,
    title: e.title,
    body: e.body,
    // From a list this is only the start of the text, and saving it is refused.
    body_cut: e.body_cut,
    date_start: e.date_start,
    date_end: e.date_end,
    all_day: e.all_day,
    status: e.status,
    progress: e.progress,
    pinned: e.pinned,
    visibility: e.visibility,
    team_id: e.team_id,
    info_type_id: e.info_type_id,
    parent_id: e.parent_id,
    data: e.data,
    tags: e.tags,
    expected_version: e.version,
  };
}

interface Draft {
  title: string;
  body: string;
  start: string; // date or datetime-local input value
  end: string;
  allDay: boolean;
  status: string;
  progress: number;
  pinned: boolean;
  visibility: "studio" | "team";
  teamId: number | null;
  infoTypeId: number | null;
  parentId: number | null;
  tags: string[];
  location: string;
  link: string;
  attendees: number[];
  actionItems: ChecklistItem[];
  outcome: string;
  keyResults: ChecklistItem[];
  owner: number | null;
  unit: string;
  target: string;
  warnBelow: string;
  warnAbove: string;
  sourceUrl: string;
  values: Record<string, unknown>;
}

function nextHour(offsetHours = 1): string {
  const d = new Date();
  d.setMinutes(0, 0, 0);
  d.setHours(d.getHours() + offsetHours);
  return toDateTimeInput(d.toISOString());
}

function initialDraft(kind: Kind, e: Entry | null, preset: URLSearchParams, lens: number | null): Draft {
  const presetTeam = preset.get("team_id") ? Number(preset.get("team_id")) : lens;
  const presetDate = preset.get("date");
  const allDayDefault = kind === "event" || kind === "goal" || kind === "milestone";
  const allDay = e ? e.all_day : allDayDefault;
  const d = e?.data ?? {};
  const num = (v: unknown) => (typeof v === "number" ? String(v) : "");
  let start = "";
  let end = "";
  if (e) {
    start = allDay ? toDateInput(e.date_start, true) : toDateTimeInput(e.date_start);
    end = allDay ? toDateInput(e.date_end, true) : toDateTimeInput(e.date_end);
  } else if (kind === "meeting") {
    start = presetDate ? `${presetDate}T18:00` : nextHour(1);
    end = presetDate ? `${presetDate}T19:00` : nextHour(2);
  } else if (kind === "event" || kind === "milestone") {
    start = presetDate ?? dayKey(new Date());
  } else if (kind === "goal" && presetDate) {
    end = presetDate;
  }
  return {
    title: e?.title ?? "",
    body: e?.body ?? "",
    start,
    end,
    allDay,
    status: e?.status ?? STATUSES_FOR[kind]?.[0] ?? "",
    progress: e?.progress ?? 0,
    pinned: e?.pinned ?? false,
    visibility: e?.visibility ?? "studio",
    teamId: e ? e.team_id : presetTeam,
    infoTypeId: e?.info_type_id ?? (preset.get("info_type") ? Number(preset.get("info_type")) : null),
    parentId: e?.parent_id ?? (preset.get("parent") ? Number(preset.get("parent")) : null),
    tags: e?.tags ?? [],
    location: d.location ?? "",
    link: d.link ?? "",
    attendees: d.attendees ?? [],
    actionItems: d.action_items ?? [],
    outcome: d.outcome ?? "",
    keyResults: d.key_results ?? [],
    owner: d.owner ?? null,
    unit: d.unit ?? "",
    target: num(d.target),
    warnBelow: num(d.warn_below),
    warnAbove: num(d.warn_above),
    sourceUrl: d.source_url ?? "",
    values: d.values ?? {},
  };
}

function toNumber(s: string): number | null {
  if (!s.trim()) return null;
  const n = Number(s);
  return Number.isFinite(n) ? n : null;
}

export function EntryForm({
  kind,
  entry,
  preset,
  onSaved,
  onCancel,
}: {
  kind: Kind;
  entry: Entry | null;
  preset: URLSearchParams;
  onSaved: (e: Entry) => void;
  onCancel: () => void;
}) {
  const { me, can, teams, lens } = useApp();
  const [d, setD] = useState<Draft>(() => initialDraft(kind, entry, preset, lens));
  const set = <K extends keyof Draft>(k: K, v: Draft[K]) => setD((x) => ({ ...x, [k]: v }));
  const { run, busy, error } = useMutation();
  const infoTypes = useQuery<InfoType[]>(kind === "info" ? "/info-types" : null).data ?? [];
  const goals = useQuery<Entry[]>(kind === "goal" ? "/entries?kind=goal&sort=title" : null).data ?? [];
  const infoType = infoTypes.find((t) => t.id === d.infoTypeId);
  const writableTeams = useMemo(
    () => teams.filter((t) => can("entries.view_all") || me.teams.some((m) => m.team_id === t.id)),
    [teams, me],
  );

  // As it was when the form opened: `entry` may be reloaded under it.
  const [version] = useState(entry?.version);
  const toServerDate = (v: string) => (!v ? null : d.allDay ? v : fromDateTimeInput(v));

  const buildData = (): Record<string, unknown> => {
    switch (kind) {
      case "meeting":
      case "event":
        return { location: d.location, link: d.link, attendees: d.attendees, action_items: d.actionItems, outcome: d.outcome };
      case "goal":
        return { key_results: d.keyResults, owner: d.owner };
      case "milestone":
        return { owner: d.owner };
      case "monitor":
        return { unit: d.unit, target: toNumber(d.target), warn_below: toNumber(d.warnBelow), warn_above: toNumber(d.warnAbove), source_url: d.sourceUrl };
      case "info":
        return { values: d.values };
      default:
        return {};
    }
  };

  const submit = async (ev: FormEvent) => {
    ev.preventDefault();
    const isGoal = kind === "goal";
    const body = {
      kind,
      title: d.title,
      body: d.body,
      all_day: isGoal || kind === "milestone" ? true : d.allDay,
      date_start: isGoal ? null : toServerDate(d.start),
      date_end: kind === "milestone" ? null : toServerDate(d.end),
      status: d.status,
      progress: d.progress,
      pinned: d.pinned,
      visibility: d.visibility,
      team_id: d.teamId,
      info_type_id: d.infoTypeId,
      parent_id: d.parentId,
      data: buildData(),
      tags: d.tags,
      expected_version: version,
    };
    const saved = await run(() => (entry ? api.put<Entry>(`/entries/${entry.id}`, body) : api.post<Entry>("/entries", body)));
    if (saved) onSaved(saved);
  };

  const showDates = kind === "meeting" || kind === "event";
  const statuses = STATUSES_FOR[kind];

  return (
    <form className="entry-form stack" onSubmit={submit}>
      <Field label="Title">
        {(id) => (
          <input
            id={id}
            className="title-input"
            required
            maxLength={200}
            autoFocus={!entry}
            value={d.title}
            placeholder={TITLE_HINT[kind]}
            onChange={(e) => set("title", e.target.value)}
          />
        )}
      </Field>

      {kind === "info" && !entry && (
        <Field label="Info type" hint={infoTypes.length === 0 ? "No info types yet. An admin can add them in Settings." : undefined}>
          {(id) => (
            <select id={id} required value={d.infoTypeId ?? ""} onChange={(e) => set("infoTypeId", e.target.value ? Number(e.target.value) : null)}>
              <option value="">Choose…</option>
              {infoTypes.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.name}
                </option>
              ))}
            </select>
          )}
        </Field>
      )}

      {showDates && (
        <>
          {kind === "event" && (
            <label className="check">
              <input
                type="checkbox"
                checked={d.allDay}
                onChange={(e) => {
                  const allDay = e.target.checked;
                  setD((x) => ({ ...x, allDay, start: allDay ? x.start.slice(0, 10) : x.start ? `${x.start.slice(0, 10)}T18:00` : "", end: allDay ? x.end.slice(0, 10) : x.end ? `${x.end.slice(0, 10)}T19:00` : "" }));
                }}
              />
              All day
            </label>
          )}
          <div className="row-2">
            <Field label="Starts">{(id) => <input id={id} required type={d.allDay ? "date" : "datetime-local"} value={d.start} onChange={(e) => set("start", e.target.value)} />}</Field>
            <Field label="Ends">{(id) => <input id={id} type={d.allDay ? "date" : "datetime-local"} min={d.start} value={d.end} onChange={(e) => set("end", e.target.value)} />}</Field>
          </div>
          <div className="row-2">
            <Field label="Where">{(id) => <input id={id} value={d.location} placeholder="Voice channel, office…" onChange={(e) => set("location", e.target.value)} />}</Field>
            <Field label="Call link">{(id) => <input id={id} type="url" value={d.link} placeholder="https://" onChange={(e) => set("link", e.target.value)} />}</Field>
          </div>
        </>
      )}

      {kind === "milestone" && (
        <div className="row-2">
          <Field label="Date">{(id) => <input id={id} required type="date" value={d.start} onChange={(e) => set("start", e.target.value)} />}</Field>
          <Field label="Owner">{(id) => <PersonSelect id={id} value={d.owner} onChange={(v) => set("owner", v)} />}</Field>
        </div>
      )}

      {kind === "goal" && (
        <>
          <div className="row-2">
            <Field label="Due">{(id) => <input id={id} type="date" value={d.end} onChange={(e) => set("end", e.target.value)} />}</Field>
            <Field label="Owner">{(id) => <PersonSelect id={id} value={d.owner} onChange={(v) => set("owner", v)} />}</Field>
          </div>
          <Field label="Key results" hint="Tick them off and progress updates itself.">
            {() => <ChecklistEditor items={d.keyResults} onChange={(v) => set("keyResults", v)} placeholder="Add a key result" />}
          </Field>
          {d.keyResults.length === 0 && (
            <Field label={`Progress: ${d.progress}%`}>
              {(id) => <input id={id} type="range" min={0} max={100} step={5} value={d.progress} onChange={(e) => set("progress", Number(e.target.value))} />}
            </Field>
          )}
          <Field label="Part of a bigger goal">
            {(id) => (
              <select id={id} value={d.parentId ?? ""} onChange={(e) => set("parentId", e.target.value ? Number(e.target.value) : null)}>
                <option value="">None</option>
                {goals
                  .filter((g) => g.id !== entry?.id)
                  .map((g) => (
                    <option key={g.id} value={g.id}>
                      {g.title}
                    </option>
                  ))}
              </select>
            )}
          </Field>
        </>
      )}

      {statuses && (
        <Field label="Status">
          {() => <Segmented label="Status" value={d.status} onChange={(v) => set("status", v)} options={statuses.map((s) => ({ value: s, label: STATUS[s].label }))} />}
        </Field>
      )}

      {kind === "monitor" && (
        <>
          <div className="row-2">
            <Field label="Unit">{(id) => <input id={id} value={d.unit} maxLength={24} placeholder="people, MB, ms…" onChange={(e) => set("unit", e.target.value)} />}</Field>
            <Field label="Target">{(id) => <input id={id} inputMode="decimal" value={d.target} onChange={(e) => set("target", e.target.value)} />}</Field>
          </div>
          <div className="row-2">
            <Field label="Warn below" hint="Flag it when a reading drops under this.">{(id) => <input id={id} inputMode="decimal" value={d.warnBelow} onChange={(e) => set("warnBelow", e.target.value)} />}</Field>
            <Field label="Warn above" hint="Flag it when a reading goes over this.">{(id) => <input id={id} inputMode="decimal" value={d.warnAbove} onChange={(e) => set("warnAbove", e.target.value)} />}</Field>
          </div>
          <Field label="Where the number comes from">{(id) => <input id={id} type="url" value={d.sourceUrl} placeholder="https://" onChange={(e) => set("sourceUrl", e.target.value)} />}</Field>
        </>
      )}

      {kind === "info" && infoType && infoType.fields.length > 0 && (
        <fieldset className="info-fields">
          <legend>{infoType.name}</legend>
          {infoType.fields.map((f) => (
            <InfoFieldInput key={f.key} field={f} value={d.values[f.key]} onChange={(v) => set("values", { ...d.values, [f.key]: v })} />
          ))}
        </fieldset>
      )}

      {kind === "meeting" && (
        <Field label="Who's coming">{(id) => <PeoplePicker id={id} value={d.attendees} onChange={(v) => set("attendees", v)} />}</Field>
      )}

      <Field
        label={kind === "meeting" ? "Agenda" : kind === "monitor" ? "What this tracks and why" : kind === "note" ? "Note" : "Details"}
        hint="Markdown works: **bold**, - lists, [links](https://…), tables."
      >
        {(id) => <textarea id={id} rows={kind === "note" ? 12 : 5} value={d.body} onChange={(e) => set("body", e.target.value)} />}
      </Field>

      {kind === "meeting" && (
        <>
          <Field label="Outcome" hint="Fill in after the meeting: what was decided.">
            {(id) => <textarea id={id} rows={3} value={d.outcome} onChange={(e) => set("outcome", e.target.value)} />}
          </Field>
          <Field label="Action items">{() => <ChecklistEditor items={d.actionItems} onChange={(v) => set("actionItems", v)} placeholder="Add an action item" withOwner />}</Field>
        </>
      )}

      <Field label="Tags" hint="Teams follow tags, so tagging is how the right people see this.">
        {(id) => <TagInput id={id} value={d.tags} onChange={(v) => set("tags", v)} />}
      </Field>

      <div className="row-2">
        <Field label="Team">
          {(id) => (
            <select
              id={id}
              value={d.teamId ?? ""}
              onChange={(e) => {
                const t = e.target.value ? Number(e.target.value) : null;
                setD((x) => ({ ...x, teamId: t, visibility: t ? x.visibility : "studio" }));
              }}
            >
              <option value="">No team</option>
              {teams.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.name}
                </option>
              ))}
            </select>
          )}
        </Field>
        <Field label="Who can see it">
          {() => (
            <Segmented
              label="Who can see it"
              value={d.visibility}
              onChange={(v) => set("visibility", v)}
              options={[
                { value: "studio", label: "Everyone" },
                ...(d.teamId && writableTeams.some((t) => t.id === d.teamId) ? [{ value: "team" as const, label: "Team only" }] : []),
              ]}
            />
          )}
        </Field>
      </div>
      {d.visibility === "team" && (
        <p className="form-note">
          <Lock size={14} aria-hidden /> Only {teams.find((t) => t.id === d.teamId)?.name} members and admins will see this. It won't sync to Google Calendar.
        </p>
      )}
      {d.visibility === "studio" && d.teamId && (
        <p className="form-note">
          <Users size={14} aria-hidden /> Everyone can see it. It also shows in {teams.find((t) => t.id === d.teamId)?.name}'s view.
        </p>
      )}

      {kind !== "monitor" && (
        <label className="check">
          <input type="checkbox" checked={d.pinned} onChange={(e) => set("pinned", e.target.checked)} />
          Pin to the overview
        </label>
      )}

      <ErrorNote>{error}</ErrorNote>
      <div className="form-actions">
        <Button variant="primary" type="submit" busy={busy}>
          {entry ? "Save changes" : `Add ${KINDS[kind].label.toLowerCase()}`}
        </Button>
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

function InfoFieldInput({ field, value, onChange }: { field: InfoType["fields"][number]; value: unknown; onChange: (v: unknown) => void }) {
  const label = field.required ? `${field.label} (required)` : field.label;
  switch (field.type) {
    case "longtext":
      return <Field label={label}>{(id) => <textarea id={id} rows={3} value={String(value ?? "")} onChange={(e) => onChange(e.target.value)} />}</Field>;
    case "number":
      return <Field label={label}>{(id) => <input id={id} inputMode="decimal" value={value == null ? "" : String(value)} onChange={(e) => onChange(e.target.value === "" ? null : e.target.value)} />}</Field>;
    case "date":
      return <Field label={label}>{(id) => <input id={id} type="date" value={String(value ?? "")} onChange={(e) => onChange(e.target.value)} />}</Field>;
    case "url":
      return <Field label={label}>{(id) => <input id={id} type="url" placeholder="https://" value={String(value ?? "")} onChange={(e) => onChange(e.target.value)} />}</Field>;
    case "select":
      return (
        <Field label={label}>
          {(id) => (
            <select id={id} value={String(value ?? "")} onChange={(e) => onChange(e.target.value || null)}>
              <option value="">Not set</option>
              {field.options.map((o) => (
                <option key={o}>{o}</option>
              ))}
            </select>
          )}
        </Field>
      );
    case "checkbox":
      return (
        <label className="check">
          <input type="checkbox" checked={value === true} onChange={(e) => onChange(e.target.checked)} />
          {field.label}
        </label>
      );
    case "person":
      return <Field label={label}>{(id) => <PersonSelect id={id} value={typeof value === "number" ? value : null} onChange={onChange} />}</Field>;
    default:
      return <Field label={label}>{(id) => <input id={id} value={String(value ?? "")} onChange={(e) => onChange(e.target.value)} />}</Field>;
  }
}
