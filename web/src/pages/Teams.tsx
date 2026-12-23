import { useState, type FormEvent } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import { Eye, Pencil, Plus, Trash2, UsersRound, X } from "lucide-react";
import { api, useMutation } from "../api";
import { useApp } from "../context";
import { TEAM_COLORS, TEAM_KIND_LABEL } from "../lib/kinds";
import type { Team } from "../types";
import { Segmented, TagInput } from "../components/inputs";
import { PageHeader, Section } from "../components/Page";
import { Avatar, Badge, Button, ConfirmButton, Dot, Empty, ErrorNote, Field, IconButton, toast } from "../components/ui";
import { Overview } from "./Overview";

export function Teams() {
  const { teams, me, can, userName } = useApp();
  const [creating, setCreating] = useState(false);
  return (
    <div className="page narrow">
      <PageHeader
        title="Teams"
        lead="Teams, roles and projects. Each one sees what's assigned to it plus anything tagged with the tags it follows."
        actions={
          can("teams.manage") &&
          !creating && (
            <Button variant="primary" icon={Plus} onClick={() => setCreating(true)}>
              New team
            </Button>
          )
        }
      />
      {creating && (
        <div className="inline-panel">
          <TeamForm onDone={() => setCreating(false)} />
        </div>
      )}
      {teams.length === 0 && !creating ? (
        <Empty icon={UsersRound} title="No teams yet">
          {can("teams.manage") ? "Create a team for each group that needs its own view: Art, Engine, Design, a project, or a role like Producer." : "Someone who manages teams can create them."}
        </Empty>
      ) : (
        <ul className="team-list">
          {teams.map((t) => (
            <li key={t.id}>
              <Link to={`/teams/${t.id}`} className="team-card">
                <span className="team-card-head">
                  <Dot color={t.color} />
                  <strong>{t.name}</strong>
                  <Badge tone="muted">{TEAM_KIND_LABEL[t.kind]}</Badge>
                  {me.teams.some((m) => m.team_id === t.id) && <Badge tone="accent">You're in it</Badge>}
                </span>
                {t.description && <span className="team-card-desc">{t.description}</span>}
                <span className="team-card-foot">
                  <span className="avatar-stack" aria-label={`${t.members.length} members`}>
                    {t.members.slice(0, 6).map((m) => (
                      <Avatar key={m.user_id} name={userName(m.user_id)} size={22} />
                    ))}
                  </span>
                  {t.followed_tags.length > 0 && <span className="muted">Follows {t.followed_tags.map((x) => `#${x}`).join(" ")}</span>}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function TeamForm({ team, onDone }: { team?: Team; onDone: (id?: number) => void }) {
  const [name, setName] = useState(team?.name ?? "");
  const [kind, setKind] = useState<Team["kind"]>(team?.kind ?? "team");
  const [description, setDescription] = useState(team?.description ?? "");
  const [color, setColor] = useState(team?.color ?? "ember");
  const [tags, setTags] = useState<string[]>(team?.followed_tags ?? []);
  const [version] = useState(team?.version);
  const { run, busy, error } = useMutation();
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const body = { name, kind, description, color, followed_tags: tags, expected_version: version };
    const r = await run(() => (team ? api.put(`/teams/${team.id}`, body) : api.post<{ id: number }>("/teams", body)));
    if (r) {
      toast(team ? "Team saved" : "Team created");
      onDone(team ? team.id : (r as { id: number }).id);
    }
  };
  return (
    <form className="stack" onSubmit={submit}>
      <div className="row-2">
        <Field label="Name">{(id) => <input id={id} required maxLength={60} value={name} onChange={(e) => setName(e.target.value)} autoFocus />}</Field>
        <Field label="It's a">
          {() => (
            <Segmented
              label="Kind"
              value={kind}
              onChange={setKind}
              options={[
                { value: "team", label: "Team" },
                { value: "role", label: "Role" },
                { value: "project", label: "Project" },
              ]}
            />
          )}
        </Field>
      </div>
      <Field label="What it's for">{(id) => <textarea id={id} rows={2} value={description} onChange={(e) => setDescription(e.target.value)} />}</Field>
      <Field label="Tags it follows" hint="Anything tagged with these shows up in this team's view, even if it isn't assigned to the team.">
        {(id) => <TagInput id={id} value={tags} onChange={setTags} />}
      </Field>
      <Field label="Colour">
        {() => (
          <div className="swatches" role="radiogroup" aria-label="Colour">
            {TEAM_COLORS.map((c) => (
              <button type="button" key={c} role="radio" aria-checked={color === c} aria-label={c} className={`swatch ${color === c ? "is-on" : ""}`} style={{ background: `var(--${c})` }} onClick={() => setColor(c)} />
            ))}
          </div>
        )}
      </Field>
      <ErrorNote>{error}</ErrorNote>
      <div className="form-actions">
        <Button variant="primary" type="submit" busy={busy}>
          {team ? "Save team" : "Create team"}
        </Button>
        <Button type="button" variant="ghost" onClick={() => onDone()}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

export function TeamPage() {
  const { id } = useParams();
  const { team, me, can, users, userName, setLens, lens } = useApp();
  const navigate = useNavigate();
  const t = team(Number(id));
  const [editing, setEditing] = useState(false);
  const [adding, setAdding] = useState("");
  const { run, busy, error } = useMutation();
  if (!t) return <div className="page"><Empty icon={UsersRound} title="Team not found" /></div>;

  const canManage = can("teams.manage") || me.teams.some((m) => m.team_id === t.id && m.role === "lead");
  const isMember = me.teams.some((m) => m.team_id === t.id);
  const nonMembers = users.filter((u) => !u.disabled && !t.members.some((m) => m.user_id === u.id));

  return (
    <div className="page">
      <PageHeader
        title={
          <span className="team-title">
            <Dot color={t.color} />
            {t.name}
          </span>
        }
        lead={t.description || `${TEAM_KIND_LABEL[t.kind]}.`}
        actions={
          <>
            {lens !== t.id && (
              <Button variant="ghost" icon={Eye} onClick={() => setLens(t.id)} title="Filter every page to this team">
                View everything as {t.name}
              </Button>
            )}
            {canManage && !editing && (
              <Button icon={Pencil} onClick={() => setEditing(true)}>
                Edit
              </Button>
            )}
          </>
        }
      />
      {editing && (
        <div className="inline-panel">
          <TeamForm team={t} onDone={() => setEditing(false)} />
          {can("teams.manage") && (
            <div className="danger-zone">
              <ConfirmButton
                label="Delete team"
                icon={Trash2}
                confirm="Delete this team? Its team-only entries become visible to admins only."
                onConfirm={() =>
                  run(() => api.del(`/teams/${t.id}`)).then((r) => {
                    if (r) {
                      if (lens === t.id) setLens(null);
                      navigate("/teams");
                    }
                  })
                }
              />
            </div>
          )}
        </div>
      )}
      <div className="team-layout">
        <div className="team-main">
          <Overview teamId={t.id} />
        </div>
        <aside className="team-side">
          <Section title={`Members · ${t.members.length}`}>
            <ul className="member-list">
              {t.members.map((m) => (
                <li key={m.user_id}>
                  <Avatar name={userName(m.user_id)} size={26} />
                  <span className="member-name">
                    {userName(m.user_id)}
                    {m.role === "lead" && <Badge tone="accent">Lead</Badge>}
                  </span>
                  {canManage && (
                    <span className="member-actions">
                      <select
                        aria-label={`Role of ${userName(m.user_id)}`}
                        value={m.role}
                        onChange={(e) => run(() => api.put(`/teams/${t.id}/members`, { user_id: m.user_id, role: e.target.value }))}
                      >
                        <option value="member">Member</option>
                        <option value="lead">Lead</option>
                      </select>
                      <IconButton icon={X} label={`Remove ${userName(m.user_id)}`} onClick={() => run(() => api.del(`/teams/${t.id}/members/${m.user_id}`))} />
                    </span>
                  )}
                </li>
              ))}
            </ul>
            {t.members.length === 0 && <p className="muted">No members yet.</p>}
            {canManage && nonMembers.length > 0 && (
              <form
                className="add-member"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (adding) run(() => api.put(`/teams/${t.id}/members`, { user_id: Number(adding), role: "member" })).then(() => setAdding(""));
                }}
              >
                <select aria-label="Add a member" value={adding} onChange={(e) => setAdding(e.target.value)}>
                  <option value="">Add someone…</option>
                  {nonMembers.map((u) => (
                    <option key={u.id} value={u.id}>
                      {u.name}
                    </option>
                  ))}
                </select>
                <Button type="submit" size="sm" busy={busy} disabled={!adding}>
                  Add
                </Button>
              </form>
            )}
            {isMember && !canManage && (
              <Button size="sm" variant="ghost" onClick={() => run(() => api.del(`/teams/${t.id}/members/${me.id}`))}>
                Leave team
              </Button>
            )}
            <ErrorNote>{error}</ErrorNote>
          </Section>
          {t.followed_tags.length > 0 && (
            <Section title="Follows">
              <div className="tag-list">
                {t.followed_tags.map((tag) => (
                  <Link key={tag} className="meta-tag" to={`/search?tag=${encodeURIComponent(tag)}`}>
                    #{tag}
                  </Link>
                ))}
              </div>
            </Section>
          )}
        </aside>
      </div>
    </div>
  );
}
