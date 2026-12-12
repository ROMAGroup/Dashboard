import { useState, type FormEvent } from "react";
import { Archive, ArchiveRestore, Landmark, Plus, UserPlus } from "lucide-react";
import { api, useMutation, useQuery } from "../api";
import { useApp } from "../context";
import { daysUntil } from "../lib/dates";
import type { Body, Permission, Regulation, PermissionDef, PositionDef, RoleDef, Term } from "../types";
import { BodiesSection, MotionsSection } from "./Motions";
import { RegulationsSection } from "./Regulations";
import { PageHeader, Section } from "../components/Page";
import { Avatar, Badge, Button, ConfirmButton, Empty, ErrorNote, Field, Skeleton, toast } from "../components/ui";

/** Terms ending within this many days are flagged. */
const SOON_DAYS = 14;

const dateFmt = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short", year: "numeric" });
const day = (iso: string) => dateFmt.format(new Date(iso));

export function Governance() {
  const { can } = useApp();
  const { data, loading } = useQuery<{ positions: PositionDef[] }>("/positions");
  const perms = useQuery<{ roles: RoleDef[]; permissions: PermissionDef[] }>("/roles").data?.permissions ?? [];
  const bodiesQ = useQuery<{ bodies: Body[] }>("/bodies");
  const bodies = bodiesQ.data?.bodies ?? [];
  const regsQ = useQuery<{ regulations: Regulation[] }>("/regulations");
  const regulations = regsQ.data?.regulations ?? [];
  const [creating, setCreating] = useState(false);
  const positions = data?.positions ?? [];
  const active = positions.filter((p) => !p.archived);
  const archived = positions.filter((p) => p.archived);
  return (
    <div className="page narrow">
      <PageHeader
        title="Governance"
        lead="Who holds which position, what the studio's bodies are voting on, and the studio's regulations. A position can come with extra permissions, which its holders have for as long as they hold it."
        actions={
          can("governance.manage") &&
          !creating && (
            <Button variant="primary" icon={Plus} onClick={() => setCreating(true)}>
              New position
            </Button>
          )
        }
      />
      {creating && (
        <div className="inline-panel">
          <PositionForm perms={perms} bodies={bodies} onDone={() => setCreating(false)} />
        </div>
      )}
      <MotionsSection bodies={bodies} positions={positions} regulations={regulations} />
      <RegulationsSection regulations={regulations} bodies={bodies} loading={regsQ.loading && !regsQ.data} />
      <BodiesSection bodies={bodies} positions={positions} loading={bodiesQ.loading && !bodiesQ.data} />
      <Section title="Positions">
        {loading && !data ? (
          <Skeleton />
        ) : active.length === 0 ? (
          <Empty icon={Landmark} title="No positions yet">
            {can("governance.manage") ? "Add a position for each seat people hold, such as Art director or Board member." : "Someone who manages positions can add them."}
          </Empty>
        ) : (
          <ul className="role-list">
            {active.map((p) => (
              <PositionItem key={p.key} p={p} perms={perms} bodies={bodies} />
            ))}
          </ul>
        )}
      </Section>
      {archived.length > 0 && (
        <Section title="Archived">
          <ul className="role-list">
            {archived.map((p) => (
              <PositionItem key={p.key} p={p} perms={perms} bodies={bodies} />
            ))}
          </ul>
        </Section>
      )}
    </div>
  );
}

function permLabels(keys: Permission[], perms: PermissionDef[]) {
  return keys.map((k) => perms.find((x) => x.key === k)?.label ?? k).join(" · ");
}

function PositionItem({ p, perms, bodies }: { p: PositionDef; perms: PermissionDef[]; bodies: Body[] }) {
  const { me, can, users, userName } = useApp();
  const [editing, setEditing] = useState(false);
  const [appointing, setAppointing] = useState(false);
  const m = useMutation();
  // Acting on a position needs every permission it grants (the server checks too).
  const within = p.permissions.every((k) => can(k));
  const manage = can("governance.manage") && within;
  const appoint = can("governance.appoint") && within && !p.archived;
  const full = p.holders.length >= p.seats;
  const body = bodies.find((b) => b.id === p.body_id);
  if (editing) {
    return (
      <li className="role-item">
        <PositionForm position={p} perms={perms} bodies={bodies} onDone={() => setEditing(false)} />
      </li>
    );
  }
  const candidates = users.filter((u) => !u.disabled && !p.holders.some((h) => h.user_id === u.id));
  return (
    <li className="role-item position">
      <div className="role-head">
        <strong>{p.name}</strong>
        <span className="muted num">
          {p.holders.length} of {p.seats} {p.seats === 1 ? "seat" : "seats"} filled
        </span>
        {p.term_days && <span className="muted">{termLabel(p.term_days)}</span>}
        {body && <Badge tone="muted">Seat on {body.name}</Badge>}
        <span className="grow" />
        {manage && !p.archived && (
          <Button size="sm" variant="ghost" onClick={() => setEditing(true)}>
            Edit
          </Button>
        )}
        {manage && p.archived && (
          <Button size="sm" variant="ghost" icon={ArchiveRestore} onClick={() => m.run(() => api.post(`/positions/${p.key}/archive`, { archived: false })).then((x) => x && toast("Position restored"))}>
            Restore
          </Button>
        )}
        {manage && !p.archived && p.holders.length === 0 && (
          <ConfirmButton
            label="Archive"
            icon={Archive}
            confirm={`Archive ${p.name}? Its history stays.`}
            onConfirm={() => m.run(() => api.post(`/positions/${p.key}/archive`, { archived: true })).then((x) => x && toast("Position archived"))}
          />
        )}
      </div>
      {p.description && <p className="role-desc">{p.description}</p>}
      <p className="role-perms">{p.permissions.length ? `Adds: ${permLabels(p.permissions, perms)}` : "Adds no permissions."}</p>
      {p.holders.length > 0 && (
        <ul className="holders">
          {p.holders.map((t) => (
            <HolderRow key={t.id} position={p} term={t} name={userName(t.user_id)} canEnd={appoint} self={t.user_id === me.id} />
          ))}
        </ul>
      )}
      {appoint && !full && !appointing && (
        <div>
          <Button size="sm" icon={UserPlus} onClick={() => setAppointing(true)}>
            Appoint someone
          </Button>
        </div>
      )}
      {appointing && (
        <AppointForm
          position={p}
          candidates={candidates.map((u) => ({ id: u.id, name: u.name }))}
          onDone={() => setAppointing(false)}
        />
      )}
      {p.past.length > 0 && (
        <details className="past-terms">
          <summary>Earlier holders ({p.past.length})</summary>
          <ul>
            {p.past.map((t) => (
              <li key={t.id}>
                <span>{userName(t.user_id)}</span>
                <span className="muted num">
                  {day(t.started_at)} to {day(t.ended_at ?? t.ends_at ?? t.started_at)}
                </span>
                <span className="muted">{t.end_reason || (t.ended_at ? "Ended" : "Term ran out")}</span>
              </li>
            ))}
          </ul>
        </details>
      )}
      <ErrorNote>{m.error}</ErrorNote>
    </li>
  );
}

function termLabel(days: number) {
  if (days % 365 === 0) return `${days / 365}-year term`;
  if (days % 30 === 0) return `${days / 30}-month term`;
  return `${days}-day term`;
}

function HolderRow({ position, term, name, canEnd, self }: { position: PositionDef; term: Term; name: string; canEnd: boolean; self: boolean }) {
  const [ending, setEnding] = useState(false);
  const [reason, setReason] = useState("");
  const m = useMutation();
  const left = term.ends_at ? daysUntil(new Date(term.ends_at)) : null;
  const end = async (e: FormEvent) => {
    e.preventDefault();
    const r = await m.run(() => api.post(`/positions/${position.key}/terms/${term.id}/end`, { reason }));
    if (r) {
      toast("Term ended");
      setEnding(false);
    }
  };
  return (
    <li className="holder">
      <div className="holder-main">
        <Avatar name={name} size={24} />
        <span className="holder-name">{name}</span>
        <span className="muted num">since {day(term.started_at)}</span>
        {term.how === "motion" && <span className="muted">by vote</span>}
        {left !== null && left <= SOON_DAYS ? (
          <Badge tone="warn">{left <= 0 ? "Ends today" : `Ends in ${left} ${left === 1 ? "day" : "days"}`}</Badge>
        ) : term.ends_at ? (
          <span className="muted num">until {day(term.ends_at)}</span>
        ) : null}
        <span className="grow" />
        {(canEnd || self) && !ending && (
          <Button size="sm" variant="ghost" onClick={() => setEnding(true)}>
            {self ? "Step down" : "End term"}
          </Button>
        )}
      </div>
      {ending && (
        <form className="end-term" onSubmit={end}>
          <Field label={self ? "Why you're stepping down" : `Why ${name}'s term ends`} hint="Kept in the record. Optional.">
            {(id) => <input id={id} maxLength={200} value={reason} onChange={(e) => setReason(e.target.value)} placeholder="Stepped down" autoFocus />}
          </Field>
          <div className="form-actions">
            <Button type="submit" size="sm" variant="danger" busy={m.busy}>
              End term now
            </Button>
            <Button type="button" size="sm" variant="ghost" onClick={() => setEnding(false)}>
              Cancel
            </Button>
          </div>
          <ErrorNote>{m.error}</ErrorNote>
        </form>
      )}
    </li>
  );
}

function AppointForm({ position, candidates, onDone }: { position: PositionDef; candidates: { id: number; name: string }[]; onDone: () => void }) {
  const [who, setWho] = useState<string>("");
  const m = useMutation();
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!who) return;
    const r = await m.run(() => api.post(`/positions/${position.key}/terms`, { user_id: Number(who) }));
    if (r) {
      toast("Appointed");
      onDone();
    }
  };
  return (
    <form className="appoint" onSubmit={submit}>
      <Field label={`Appoint to ${position.name}`} hint={position.term_days ? `The term ends by itself after ${termLabel(position.term_days).replace(/ term$/, "")}.` : "The term lasts until someone ends it."}>
        {(id) => (
          <select id={id} value={who} onChange={(e) => setWho(e.target.value)} required autoFocus>
            <option value="">Choose a person</option>
            {candidates.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </select>
        )}
      </Field>
      <div className="form-actions">
        <Button type="submit" size="sm" variant="primary" busy={m.busy} disabled={!who}>
          Appoint
        </Button>
        <Button type="button" size="sm" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
      <ErrorNote>{m.error}</ErrorNote>
    </form>
  );
}

function PositionForm({ position, perms, bodies, onDone }: { position?: PositionDef; perms: PermissionDef[]; bodies: Body[]; onDone: () => void }) {
  const { can } = useApp();
  const [bodyId, setBodyId] = useState(position?.body_id ? String(position.body_id) : "");
  const [name, setName] = useState(position?.name ?? "");
  const [description, setDescription] = useState(position?.description ?? "");
  const [seats, setSeats] = useState(String(position?.seats ?? 1));
  const [term, setTerm] = useState(position?.term_days ? String(position.term_days) : "");
  const [chosen, setChosen] = useState<Permission[]>(position?.permissions ?? []);
  const m = useMutation();
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const body = {
      name,
      description,
      seats: Number(seats),
      term_days: term.trim() ? Number(term) : null,
      permissions: chosen,
      body_id: bodyId ? Number(bodyId) : null,
    };
    const r = await m.run(() => (position ? api.put(`/positions/${position.key}`, body) : api.post("/positions", body)));
    if (r) {
      toast(position ? "Position saved" : "Position created");
      onDone();
    }
  };
  return (
    <form className="stack" onSubmit={submit}>
      <div className="row-2">
        <Field label="Name">
          {(id) => <input id={id} required maxLength={60} value={name} onChange={(e) => setName(e.target.value)} autoFocus={!position} placeholder="Art director" />}
        </Field>
        <Field label="What it's for">
          {(id) => <input id={id} maxLength={500} value={description} onChange={(e) => setDescription(e.target.value)} placeholder="Owns the look of the game" />}
        </Field>
      </div>
      <div className="row-2">
        <Field label="Seats" hint="How many people can hold it at once.">
          {(id) => <input id={id} type="number" inputMode="numeric" min={1} max={50} required value={seats} onChange={(e) => setSeats(e.target.value)} />}
        </Field>
        <Field label="Term in days" hint="Leave empty if a term doesn't end by itself. 365 is a year.">
          {(id) => <input id={id} type="number" inputMode="numeric" min={1} max={3650} value={term} onChange={(e) => setTerm(e.target.value)} placeholder="No end" />}
        </Field>
      </div>
      {bodies.length > 0 && (
        <Field label="Seat on a body" hint="Holders become members of the body and vote on its motions. Once it has voted, its seats change by motion.">
          {(id) => (
            <select id={id} value={bodyId} onChange={(e) => setBodyId(e.target.value)}>
              <option value="">Not part of a body</option>
              {bodies.map((b) => (
                <option key={b.id} value={b.id}>
                  {b.name}
                </option>
              ))}
            </select>
          )}
        </Field>
      )}
      <fieldset className="perm-grid">
        <legend>What holders can do on top of their role</legend>
        {perms.map((p) => {
          const mine = can(p.key);
          return (
            <label key={p.key} className={`perm ${mine ? "" : "is-locked"}`} title={mine ? undefined : "You don't have this permission, so you can't give it."}>
              <input
                type="checkbox"
                checked={chosen.includes(p.key)}
                disabled={!mine}
                onChange={(e) => setChosen((c) => (e.target.checked ? [...c, p.key] : c.filter((x) => x !== p.key)))}
              />
              <span>
                <span className="perm-label">{p.label}</span>
                <span className="perm-desc">{p.description}</span>
              </span>
            </label>
          );
        })}
      </fieldset>
      <ErrorNote>{m.error}</ErrorNote>
      <div className="form-actions">
        <Button type="submit" variant="primary" busy={m.busy}>
          {position ? "Save position" : "Create position"}
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
