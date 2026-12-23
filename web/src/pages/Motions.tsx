import { useState, type FormEvent } from "react";
import { Gavel, Plus, Users } from "lucide-react";
import { api, useMutation, useQuery } from "../api";
import { useApp } from "../context";
import { daysUntil } from "../lib/dates";
import { bodyPassable } from "../lib/grants";
import type { Body, Motion, MotionKind, PositionDef, Regulation, VoteChoice } from "../types";
import { Markdown } from "../components/Markdown";
import { Changes } from "./Regulations";
import { Section } from "../components/Page";
import { Avatar, Badge, Button, ConfirmButton, Empty, ErrorNote, Field, Skeleton, toast } from "../components/ui";

const dateFmt = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short", year: "numeric" });
const day = (iso: string) => dateFmt.format(new Date(iso));

/** The rule in plain words, for a body or an open motion. */
export function ruleText(quorum: number, threshold: number) {
  const pass = threshold === 50 ? "more yes than no" : threshold === 67 ? "two thirds yes" : `${threshold}% yes`;
  return `${quorum}% of members must vote; passes with ${pass}`;
}

const KIND_LABEL: Record<Body["kind"], string> = { board: "Board", council: "Council", committee: "Committee" };
const STATUS_TONE = { draft: "muted", open: "accent", passed: "good", failed: "bad", withdrawn: "muted" } as const;
const STATUS_LABEL = { draft: "Draft", open: "Voting", passed: "Passed", failed: "Failed", withdrawn: "Withdrawn" } as const;
const CHOICE_LABEL: Record<VoteChoice, string> = { yes: "Yes", no: "No", abstain: "Abstain" };

/** The bodies above this one, nearest first. */
export function bodiesAbove(id: number, bodies: Body[]) {
  const out: number[] = [];
  let at = bodies.find((b) => b.id === id)?.parent_id ?? null;
  while (at !== null && !out.includes(at) && at !== id) {
    out.push(at);
    at = bodies.find((b) => b.id === at)?.parent_id ?? null;
  }
  return out;
}

/** This body and every body below it. */
export function bodyAndBelow(id: number, bodies: Body[]) {
  return bodies.filter((b) => b.id === id || bodiesAbove(b.id, bodies).includes(id)).map((b) => b.id);
}

/** How deep bodies may nest; the server's `MAX_DEPTH`. */
const MAX_DEPTH = 10;

/** Where a motion of `by` may put `target`: under one of these, or at the
 *  top. It can't go under itself, stay where it is, leave a body above `by`,
 *  or nest what comes along too deep; the server checks the same
 *  (`check_move`). */
export function placesFor(by: number, target: number, bodies: Body[]) {
  const current = bodies.find((b) => b.id === target)?.parent_id ?? null;
  const keep = bodiesAbove(by, bodies);
  const own = bodyAndBelow(target, bodies);
  const levels = (id: number) => bodiesAbove(id, bodies).length + 1;
  const height = Math.max(0, ...own.map(levels)) - levels(target) + 1;
  return {
    top: keep.length === 0 && current !== null,
    under: bodies.filter((b) => b.id !== current && !own.includes(b.id) && levels(b.id) + height <= MAX_DEPTH && keep.every((k) => k === b.id || bodiesAbove(b.id, bodies).includes(k))),
  };
}

/** Bodies in tree order, each with how deep it sits. */
export function bodyTree(bodies: Body[]) {
  const out: { body: Body; depth: number }[] = [];
  const known = new Set(bodies.map((b) => b.id));
  const walk = (parent: number | null, depth: number) => {
    for (const b of bodies.filter((x) => (x.parent_id !== null && known.has(x.parent_id) ? x.parent_id : null) === parent)) {
      if (out.some((o) => o.body.id === b.id)) continue;
      out.push({ body: b, depth });
      walk(b.id, depth + 1);
    }
  };
  walk(null, 0);
  return out;
}

/** People who hold a seat in the body now. */
export function bodyMembers(body: Body, positions: PositionDef[]) {
  const ids = new Set<number>();
  positions.filter((p) => p.body_id === body.id && !p.archived).forEach((p) => p.holders.forEach((t) => ids.add(t.user_id)));
  return [...ids];
}

export function MotionsSection({ bodies, positions, regulations }: { bodies: Body[]; positions: PositionDef[]; regulations: Regulation[] }) {
  const { me, can } = useApp();
  const { data, loading } = useQuery<{ motions: Motion[] }>("/motions");
  const [proposing, setProposing] = useState(false);
  const motions = data?.motions ?? [];
  const live = motions.filter((m) => m.status === "open" || m.status === "draft");
  const decided = motions.filter((m) => m.status !== "open" && m.status !== "draft");
  const proposable = bodies.filter((b) => can("governance.propose") || bodyMembers(b, positions).includes(me.id));
  return (
    <Section
      title="Motions"
      action={
        proposable.length > 0 &&
        !proposing && (
          <Button size="sm" icon={Plus} onClick={() => setProposing(true)}>
            Propose a motion
          </Button>
        )
      }
    >
      {proposing && (
        <div className="inline-panel">
          <MotionForm bodies={proposable} allBodies={bodies} positions={positions} regulations={regulations} onDone={() => setProposing(false)} />
        </div>
      )}
      {loading && !data ? (
        <Skeleton rows={2} />
      ) : live.length === 0 ? (
        <Empty icon={Gavel} title="Nothing to vote on">
          {bodies.length === 0 ? "Motions belong to a body, such as a board. Once there is one, its members propose and vote here." : "When a member of a body proposes something, it shows here until the vote ends."}
        </Empty>
      ) : (
        <ul className="role-list">
          {live.map((m) => (
            <MotionItem key={m.id} m={m} bodies={bodies} positions={positions} regulations={regulations} />
          ))}
        </ul>
      )}
      {decided.length > 0 && (
        <details className="past-terms decided">
          <summary>Decided ({decided.length})</summary>
          <ul className="role-list">
            {decided.map((m) => (
              <MotionItem key={m.id} m={m} bodies={bodies} positions={positions} regulations={regulations} />
            ))}
          </ul>
        </details>
      )}
    </Section>
  );
}

function effectText(m: Motion, bodies: Body[], positions: PositionDef[], regulations: Regulation[], userName: (id: number) => string) {
  const seat = positions.find((p) => p.key === m.position_key)?.name ?? m.position_key;
  const reg = regulations.find((r) => r.id === m.regulation_id);
  const rn = reg ? `R-${reg.number} ${reg.title}` : "a regulation";
  if (m.kind === "adopt") return `Adopts a new regulation, "${m.reg_title}", for this body and the bodies under it.`;
  if (m.kind === "amend") return `Changes ${rn} from version ${m.reg_base_version}${reg && m.reg_title !== reg.title ? `, renaming it "${m.reg_title}"` : ""}.`;
  if (m.kind === "repeal") return `Repeals ${rn}.`;
  if (m.kind === "move") {
    const name = (id: number | null) => bodies.find((b) => b.id === id)?.name ?? "a body";
    return m.new_parent_id === null
      ? `Makes ${name(m.target_body_id)} a top body, so no higher body's regulations bind it.`
      : `Puts ${name(m.target_body_id)} under ${name(m.new_parent_id)}, which can then change its regulations and those of the bodies under it.`;
  }
  if (m.kind === "appoint" && m.user_id) return `Gives ${userName(m.user_id)} a seat as ${seat}.`;
  if (m.kind === "remove" && m.user_id) return `Ends ${userName(m.user_id)}'s term as ${seat}.`;
  return null;
}

function MotionItem({ m, bodies, positions, regulations }: { m: Motion; bodies: Body[]; positions: PositionDef[]; regulations: Regulation[] }) {
  const { me, userName } = useApp();
  const act = useMutation();
  const body = bodies.find((b) => b.id === m.body_id);
  const mine = m.votes.find((v) => v.user_id === me.id)?.choice;
  const left = m.closes_at ? daysUntil(new Date(m.closes_at)) : null;
  const effect = effectText(m, bodies, positions, regulations, userName);
  const base = regulations.find((r) => r.id === m.regulation_id)?.versions.find((v) => v.version === m.reg_base_version);
  const voted = m.votes.length;
  const cast = (choice: VoteChoice) =>
    act.run(() => api.post(`/motions/${m.id}/vote`, { choice })).then((r) => r && toast(`Voted ${CHOICE_LABEL[choice].toLowerCase()}`));
  return (
    <li className="role-item motion">
      <div className="role-head">
        <strong>{m.title}</strong>
        <Badge tone={STATUS_TONE[m.status]}>{STATUS_LABEL[m.status]}</Badge>
        {m.visibility === "body" && <Badge tone="muted">Members only</Badge>}
      </div>
      <p className="role-perms">
        {body?.name ?? "A body"} · proposed by {userName(m.proposer_id)}
        {m.status === "open" && left !== null && ` · closes ${left <= 0 ? "today" : left === 1 ? "tomorrow" : `in ${left} days`}`}
        {m.decided_at && m.status !== "open" && ` · ${day(m.decided_at)}`}
      </p>
      {effect && <p className="role-desc">{effect}</p>}
      {m.text && <p className="motion-text">{m.text}</p>}
      {m.reg_text && (
        <details className="past-terms">
          <summary>{m.kind === "amend" ? "Proposed changes" : "Proposed text"}</summary>
          {m.kind === "amend" && base ? <Changes before={base.text} after={m.reg_text} /> : <Markdown>{m.reg_text}</Markdown>}
        </details>
      )}
      {m.status === "open" && (
        <>
          <p className="role-perms num">
            {m.yes} yes · {m.no} no · {m.abstain} abstained · {voted} of {m.electorate.length} voted. {ruleText(m.quorum_pct ?? 50, m.threshold_pct ?? 50)}.
          </p>
          {m.can_vote && (
            <div className="vote-row" role="group" aria-label={`Your vote on ${m.title}`}>
              {(["yes", "no", "abstain"] as const).map((c) => (
                <Button key={c} size="sm" variant={mine === c ? "primary" : "secondary"} aria-pressed={mine === c} disabled={act.busy} onClick={() => cast(c)}>
                  {CHOICE_LABEL[c]}
                </Button>
              ))}
              <span className="muted">{mine ? "You can change your vote until it closes." : "You haven't voted yet."}</span>
            </div>
          )}
        </>
      )}
      {m.status !== "open" && m.outcome && <p className="role-desc">{m.outcome}</p>}
      {m.votes.length > 0 && (
        <details className="past-terms">
          <summary>Who voted how ({m.votes.length})</summary>
          <ul>
            {m.votes.map((v) => (
              <li key={v.user_id}>
                <Avatar name={userName(v.user_id)} size={18} />
                <span>{userName(v.user_id)}</span>
                <span className="muted">{CHOICE_LABEL[v.choice]}</span>
              </li>
            ))}
          </ul>
        </details>
      )}
      {m.proposer_id === me.id && (m.status === "draft" || m.status === "open") && (
        <div className="form-actions">
          {m.status === "draft" && (
            <Button size="sm" variant="primary" onClick={() => act.run(() => api.post(`/motions/${m.id}/open`)).then((r) => r && toast("Voting is open"))}>
              Open voting
            </Button>
          )}
          <ConfirmButton
            label="Withdraw"
            confirm="Withdraw this motion? It stays in the record."
            onConfirm={() => act.run(() => api.post(`/motions/${m.id}/withdraw`)).then((r) => r && toast("Motion withdrawn"))}
          />
        </div>
      )}
      <ErrorNote>{act.error}</ErrorNote>
    </li>
  );
}

function MotionForm({ bodies, allBodies, positions, regulations, onDone }: { bodies: Body[]; allBodies: Body[]; positions: PositionDef[]; regulations: Regulation[]; onDone: () => void }) {
  const { users, userName } = useApp();
  const [bodyId, setBodyId] = useState(String(bodies[0]?.id ?? ""));
  const [kind, setKind] = useState<MotionKind>("general");
  const [title, setTitle] = useState("");
  const [text, setText] = useState("");
  const [seat, setSeat] = useState("");
  const [who, setWho] = useState("");
  const [term, setTerm] = useState("");
  const [membersOnly, setMembersOnly] = useState(false);
  const [target, setTarget] = useState("");
  const [place, setPlace] = useState("");
  const [regId, setRegId] = useState("");
  const [regTitle, setRegTitle] = useState("");
  const [regText, setRegText] = useState("");
  const inForce = regulations.filter((r) => r.status === "in_force");
  // A body changes its own regulations and those of bodies below it.
  const below = bodyAndBelow(Number(bodyId), allBodies);
  const changeable = inForce.filter((r) => r.body_id === null || below.includes(r.body_id));
  const chosenBody = allBodies.find((b) => b.id === Number(bodyId));
  const needs = (pct: number) => ` (needs ${pct === 50 ? "more yes than no" : pct === 67 ? "two thirds" : `${pct}%`})`;
  const regRule = chosenBody ? needs(chosenBody.reg_threshold_pct) : "";
  const moveRule = chosenBody ? needs(Math.max(chosenBody.threshold_pct, chosenBody.reg_threshold_pct)) : "";
  const movable = allBodies.filter((b) => {
    const p = placesFor(Number(bodyId), b.id, allBodies);
    return below.includes(b.id) && (p.top || p.under.length > 0);
  });
  const places = placesFor(Number(bodyId), Number(target), allBodies);
  const isReg = kind === "adopt" || kind === "amend" || kind === "repeal";
  // Everyone sees the regulations and how the bodies are arranged.
  const forAll = isReg || kind === "move";
  const chooseReg = (id: string) => {
    setRegId(id);
    const r = changeable.find((x) => String(x.id) === id);
    setRegTitle(r?.title ?? "");
    setRegText(r?.versions[0]?.text ?? "");
  };
  const m = useMutation();
  const seats = positions.filter((p) => p.body_id === Number(bodyId) && !p.archived);
  const terms = seats.flatMap((p) => p.holders.map((t) => ({ id: t.id, label: `${userName(t.user_id)}, ${p.name}` })));
  const submit = (open: boolean) => async (e?: FormEvent) => {
    e?.preventDefault();
    const r = await m.run(() =>
      api.post("/motions", {
        body_id: Number(bodyId),
        title,
        text,
        kind,
        position_key: kind === "appoint" ? seat : null,
        user_id: kind === "appoint" ? Number(who) : null,
        term_id: kind === "remove" ? Number(term) : null,
        regulation_id: kind === "amend" || kind === "repeal" ? Number(regId) : null,
        // The version the text was written against, so a change that passed
        // meanwhile isn't silently undone.
        reg_base_version: kind === "amend" || kind === "repeal" ? (changeable.find((x) => String(x.id) === regId)?.versions[0]?.version ?? null) : null,
        reg_title: kind === "adopt" || kind === "amend" ? regTitle : null,
        reg_text: kind === "adopt" || kind === "amend" ? regText : null,
        target_body_id: kind === "move" ? Number(target) : null,
        new_parent_id: kind === "move" && place !== "top" ? Number(place) : null,
        visibility: membersOnly && !forAll ? "body" : "studio",
        open,
      }),
    );
    if (r) {
      toast(open ? "Motion proposed. Voting is open." : "Draft saved. Only you can see it.");
      onDone();
    }
  };
  return (
    <form className="stack" onSubmit={submit(true)}>
      <div className="row-2">
        <Field label="Body">
          {(id) => (
            <select
              id={id}
              value={bodyId}
              onChange={(e) => {
                setBodyId(e.target.value);
                setTarget("");
                setPlace("");
              }}
            >
              {bodies.map((b) => (
                <option key={b.id} value={b.id}>
                  {b.name}
                </option>
              ))}
            </select>
          )}
        </Field>
        <Field label="What it does">
          {(id) => (
            <select id={id} value={kind} onChange={(e) => setKind(e.target.value as MotionKind)}>
              <option value="general">A decision</option>
              <option value="appoint">Give someone a seat</option>
              <option value="remove">End someone's term (needs two thirds)</option>
              <option value="adopt">Adopt a regulation{regRule}</option>
              {changeable.length > 0 && <option value="amend">Change a regulation{regRule}</option>}
              {changeable.length > 0 && <option value="repeal">Repeal a regulation{regRule}</option>}
              {(movable.length > 0 || kind === "move") && <option value="move">Move a body{moveRule}</option>}
            </select>
          )}
        </Field>
      </div>
      <Field label="Title">
        {(id) => <input id={id} required maxLength={120} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Hold a playtest every second Friday" autoFocus />}
      </Field>
      <Field label="Details" hint="Optional. What it means and why.">
        {(id) => <textarea id={id} rows={3} maxLength={5000} value={text} onChange={(e) => setText(e.target.value)} />}
      </Field>
      {kind === "appoint" && (
        <div className="row-2">
          <Field label="Seat">
            {(id) => (
              <select id={id} required value={seat} onChange={(e) => setSeat(e.target.value)}>
                <option value="">Choose a seat</option>
                {seats.map((p) => (
                  <option key={p.key} value={p.key}>
                    {p.name}
                  </option>
                ))}
              </select>
            )}
          </Field>
          <Field label="Person">
            {(id) => (
              <select id={id} required value={who} onChange={(e) => setWho(e.target.value)}>
                <option value="">Choose a person</option>
                {users
                  .filter((u) => !u.disabled)
                  .map((u) => (
                    <option key={u.id} value={u.id}>
                      {u.name}
                    </option>
                  ))}
              </select>
            )}
          </Field>
        </div>
      )}
      {kind === "remove" && (
        <Field label="Whose term">
          {(id) => (
            <select id={id} required value={term} onChange={(e) => setTerm(e.target.value)}>
              <option value="">Choose a term</option>
              {terms.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.label}
                </option>
              ))}
            </select>
          )}
        </Field>
      )}
      {kind === "move" && (
        <div className="row-2">
          <Field label="Body to move" hint="This body, or one under it. The bodies under it move along.">
            {(id) => (
              <select
                id={id}
                required
                value={target}
                onChange={(e) => {
                  setTarget(e.target.value);
                  setPlace("");
                }}
              >
                <option value="">Choose a body</option>
                {movable.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.name}
                  </option>
                ))}
              </select>
            )}
          </Field>
          <Field label="Where it goes" hint="A body follows the regulations of every body above it, and those can change its own.">
            {(id) => (
              <select id={id} required disabled={!target} value={place} onChange={(e) => setPlace(e.target.value)}>
                <option value="">Choose a place</option>
                {target && places.top && <option value="top">Under nothing (a top body)</option>}
                {target &&
                  places.under.map((b) => (
                    <option key={b.id} value={b.id}>
                      Under {b.name}
                    </option>
                  ))}
              </select>
            )}
          </Field>
        </div>
      )}
      {(kind === "amend" || kind === "repeal") && (
        <Field label="Regulation">
          {(id) => (
            <select id={id} required value={regId} onChange={(e) => chooseReg(e.target.value)}>
              <option value="">Choose a regulation</option>
              {changeable.map((r) => (
                <option key={r.id} value={r.id}>
                  R-{r.number} {r.title}
                </option>
              ))}
            </select>
          )}
        </Field>
      )}
      {(kind === "adopt" || (kind === "amend" && regId)) && (
        <>
          <Field label="Regulation title">
            {(id) => <input id={id} required maxLength={120} value={regTitle} onChange={(e) => setRegTitle(e.target.value)} placeholder="Crunch limit" />}
          </Field>
          <Field label={kind === "amend" ? "Its new text" : "Its text"} hint="The whole rule as it will read. You can use Markdown, like **bold** and lists.">
            {(id) => <textarea id={id} required rows={8} maxLength={20000} value={regText} onChange={(e) => setRegText(e.target.value)} />}
          </Field>
        </>
      )}
      {forAll ? (
        <p className="muted">{isReg ? "Regulations are" : "How the bodies are arranged is"} for the whole studio, so everyone can see this motion.</p>
      ) : (
        <label className="check">
          <input type="checkbox" checked={membersOnly} onChange={(e) => setMembersOnly(e.target.checked)} />
          <span>Only the body's members can see it</span>
        </label>
      )}
      <ErrorNote>{m.error}</ErrorNote>
      <div className="form-actions">
        <Button type="submit" variant="primary" busy={m.busy}>
          Propose and open voting
        </Button>
        <Button type="button" variant="secondary" onClick={() => submit(false)()}>
          Save as draft
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

export function BodiesSection({ bodies, positions, loading }: { bodies: Body[]; positions: PositionDef[]; loading: boolean }) {
  const { me, can, userName } = useApp();
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<number | null>(null);
  return (
    <Section
      title="Bodies"
      action={
        can("governance.manage") &&
        !creating && (
          <Button size="sm" icon={Plus} onClick={() => setCreating(true)}>
            New body
          </Button>
        )
      }
    >
      {creating && (
        <div className="inline-panel">
          <BodyForm bodies={bodies} locked={false} onDone={() => setCreating(false)} />
        </div>
      )}
      {loading ? (
        <Skeleton rows={1} />
      ) : bodies.length === 0 ? (
        <Empty icon={Users} title="No bodies yet">
          A body, such as a board, is a group of seats whose holders vote on motions.
        </Empty>
      ) : (
        <ul className="role-list">
          {bodyTree(bodies).map(({ body: b, depth }) =>
            editing === b.id ? (
              <li key={b.id} className="role-item">
                <BodyForm body={b} bodies={bodies} locked={!bodyPassable(me, b.id, positions)} onDone={() => setEditing(null)} />
              </li>
            ) : (
              <li key={b.id} className={`role-item body-depth-${Math.min(depth, 3)}`}>
                <div className="role-head">
                  <strong>{b.name}</strong>
                  {KIND_LABEL[b.kind] !== b.name && <span className="muted">{KIND_LABEL[b.kind]}</span>}
                  {b.parent_id !== null && <span className="muted">under {bodies.find((x) => x.id === b.parent_id)?.name}</span>}
                  <span className="grow" />
                  {can("governance.manage") && (
                    <Button size="sm" variant="ghost" onClick={() => setEditing(b.id)}>
                      Edit
                    </Button>
                  )}
                </div>
                {b.description && <p className="role-desc">{b.description}</p>}
                <p className="role-perms">
                  {ruleText(b.quorum_pct, b.threshold_pct)}. Voting stays open {b.window_days} {b.window_days === 1 ? "day" : "days"}.
                </p>
                <p className="role-perms">
                  Regulations pass with {b.reg_threshold_pct === 50 ? "more yes than no" : b.reg_threshold_pct === 67 ? "two thirds yes" : `${b.reg_threshold_pct}% yes`}, and bind {b.name} and every body under it.
                </p>
                <p className="role-perms">
                  Members:{" "}
                  {bodyMembers(b, positions).map(userName).join(", ") || "none yet. Give its seats to people under Positions."}
                </p>
              </li>
            ),
          )}
        </ul>
      )}
    </Section>
  );
}

/** `locked`: its seats give more than this person's role, so its voting rule isn't theirs to change. */
function BodyForm({ body, bodies, locked, onDone }: { body?: Body; bodies: Body[]; locked: boolean; onDone: () => void }) {
  const [name, setName] = useState(body?.name ?? "");
  const [kind, setKind] = useState<Body["kind"]>(body?.kind ?? "board");
  const [description, setDescription] = useState(body?.description ?? "");
  const [quorum, setQuorum] = useState(String(body?.quorum_pct ?? 50));
  const [threshold, setThreshold] = useState(String(body?.threshold_pct ?? 50));
  const [windowDays, setWindowDays] = useState(String(body?.window_days ?? 7));
  const [parent, setParent] = useState(body?.parent_id ? String(body.parent_id) : "");
  const [regThreshold, setRegThreshold] = useState(String(body?.reg_threshold_pct ?? 67));
  const [version] = useState(body?.version);
  // It can't sit under itself or a body below it.
  const parents = bodies.filter((b) => !body || !bodyAndBelow(body.id, bodies).includes(b.id));
  const m = useMutation();
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const input = {
      name,
      kind,
      description,
      quorum_pct: Number(quorum),
      threshold_pct: Number(threshold),
      window_days: Number(windowDays),
      parent_id: parent ? Number(parent) : null,
      reg_threshold_pct: Number(regThreshold),
      expected_version: version,
    };
    const r = await m.run(() => (body ? api.put(`/bodies/${body.id}`, input) : api.post("/bodies", input)));
    if (r) {
      toast(body ? "Body saved" : "Body created");
      onDone();
    }
  };
  return (
    <form className="stack" onSubmit={submit}>
      <div className="row-2">
        <Field label="Name">
          {(id) => <input id={id} required maxLength={60} value={name} onChange={(e) => setName(e.target.value)} placeholder="Board" autoFocus={!body} />}
        </Field>
        <Field label="Kind">
          {(id) => (
            <select id={id} value={kind} onChange={(e) => setKind(e.target.value as Body["kind"])}>
              <option value="board">Board</option>
              <option value="council">Council</option>
              <option value="committee">Committee</option>
            </select>
          )}
        </Field>
      </div>
      <Field label="What it's for">
        {(id) => <input id={id} maxLength={500} value={description} onChange={(e) => setDescription(e.target.value)} placeholder="Votes on the studio's big decisions" />}
      </Field>
      <div className="row-3">
        <Field label="Quorum %" hint="Share of members who must vote.">
          {(id) => <input id={id} type="number" inputMode="numeric" min={1} max={100} required disabled={locked} value={quorum} onChange={(e) => setQuorum(e.target.value)} />}
        </Field>
        <Field label="Yes needed %" hint="50 means more yes than no.">
          {(id) => <input id={id} type="number" inputMode="numeric" min={50} max={100} required disabled={locked} value={threshold} onChange={(e) => setThreshold(e.target.value)} />}
        </Field>
        <Field label="Days to vote">
          {(id) => <input id={id} type="number" inputMode="numeric" min={1} max={60} required disabled={locked} value={windowDays} onChange={(e) => setWindowDays(e.target.value)} />}
        </Field>
      </div>
      <div className="row-2">
        <Field
          label="Sits under"
          hint={
            body?.parent_by_motion
              ? "It, or a body under it, has started voting, so this changes by a motion. Propose one under Motions."
              : "Its regulations bind it and the bodies under it. A higher body's regulations bind it too. Once it has voted, this changes by motion."
          }
        >
          {(id) => (
            <select id={id} value={parent} disabled={body?.parent_by_motion} onChange={(e) => setParent(e.target.value)}>
              <option value="">Nothing (a top body)</option>
              {parents.map((b) => (
                <option key={b.id} value={b.id}>
                  {b.name}
                </option>
              ))}
            </select>
          )}
        </Field>
        <Field label="Yes needed for regulations %" hint="Its own process for adopting, changing or repealing one. 67 is two thirds.">
          {(id) => <input id={id} type="number" inputMode="numeric" min={50} max={100} required disabled={locked} value={regThreshold} onChange={(e) => setRegThreshold(e.target.value)} />}
        </Field>
      </div>
      <p className="muted">
        {locked
          ? "Seats on this body give permissions your role doesn't have, so you can't change how it votes."
          : "Changes apply to motions opened from now on. Open motions keep the rule they opened with."}
      </p>
      <ErrorNote>{m.error}</ErrorNote>
      <div className="form-actions">
        <Button type="submit" variant="primary" busy={m.busy}>
          {body ? "Save body" : "Create body"}
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
