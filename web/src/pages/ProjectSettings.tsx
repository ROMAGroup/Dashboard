import { useEffect, useState, type FormEvent } from "react";
import { useNavigate } from "react-router-dom";
import { KeyRound, Plus, RotateCcw, Trash2 } from "lucide-react";
import { api, invalidate, useMutation, useQuery } from "../api";
import { useApp } from "../context";
import { timeAgo } from "../lib/dates";
import type { ProjectInfo, ProjectSettings } from "../types";
import { Section } from "../components/Page";
import { Badge, Button, ConfirmButton, ErrorNote, Field, Skeleton, toast } from "../components/ui";
import { Segmented } from "../components/inputs";
import { CopyField } from "../components/health";

type Visibility = ProjectInfo["visibility"];

export function ProjectSettingsPage({ slug }: { slug: string }) {
  const q = useQuery<ProjectSettings>(`/projects/${slug}/settings`);
  const s = q.data;
  if (!s) return q.error ? <ErrorNote>{q.error.message}</ErrorNote> : <Skeleton rows={8} />;
  return (
    <div className="settings-stack stack-lg">
      <Details s={s} slug={slug} />
      <Setup s={s} />
      <Tokens s={s} slug={slug} />
      <Badges s={s} slug={slug} />
      <Policy s={s} slug={slug} />
      <Danger s={s} slug={slug} />
    </div>
  );
}

function baseBody(s: ProjectSettings) {
  const p = s.project;
  return { name: p.name, description: s.description, repo: p.repo, default_branch: p.default_branch, visibility: p.visibility, team_id: p.team_id };
}

/**
 * The version the details form may save over. The policy and archiving share
 * the project's version, and changing those is no clash with this form: only
 * newer details are.
 */
export function detailsVersion(opened: ProjectSettings, now: ProjectSettings): number {
  return JSON.stringify(baseBody(opened)) === JSON.stringify(baseBody(now)) ? now.version : opened.version;
}

function Details({ s, slug }: { s: ProjectSettings; slug: string }) {
  const { teams } = useApp();
  const p = s.project;
  const [opened, setOpened] = useState(s);
  // After a save, compare with what the server made of it.
  useEffect(() => {
    if (s.version === opened.version) setOpened(s);
  }, [s, opened.version]);
  const [name, setName] = useState(p.name);
  const [description, setDescription] = useState(s.description);
  const [repo, setRepo] = useState(p.repo);
  const [branch, setBranch] = useState(p.default_branch);
  const [visibility, setVisibility] = useState<Visibility>(p.visibility);
  const [teamId, setTeamId] = useState<number | "">(p.team_id ?? "");
  const { run, busy, error } = useMutation();
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const details = {
      name: name.trim(),
      description: description.trim(),
      repo: repo.trim(),
      default_branch: branch.trim(),
      visibility,
      team_id: visibility === "team" ? teamId || null : null,
    };
    const ok = await run(() => api.put<{ version: number }>(`/projects/${slug}`, { ...details, expected_version: detailsVersion(opened, s) }));
    if (ok) {
      toast("Project saved");
      setOpened({ ...s, description: details.description, project: { ...p, ...details }, version: ok.version });
    }
  };
  const repoChanged = repo.trim().toLowerCase() !== p.repo.toLowerCase();
  return (
    <Section title="Project">
      <form className="stack" onSubmit={save}>
        <div className="row-2">
          <Field label="Name">{(id) => <input id={id} value={name} onChange={(e) => setName(e.target.value)} required />}</Field>
          <Field label="Branch to judge" hint="Status and badges follow the newest commit on this branch.">
            {(id) => <input id={id} value={branch} onChange={(e) => setBranch(e.target.value)} required />}
          </Field>
        </div>
        <Field label="Description">{(id) => <input id={id} value={description} onChange={(e) => setDescription(e.target.value)} />}</Field>
        <Field
          label="GitHub repository"
          hint={
            repoChanged
              ? "Changing it unlinks the old repository. The next verified report links the new one."
              : s.repo_verified
                ? "Linked: only workflows in this repository can send verified reports."
                : "Not linked yet. The first verified report from this repository links it."
          }
        >
          {(id) => <input id={id} value={repo} onChange={(e) => setRepo(e.target.value)} placeholder="ROMAGroup/Engine" />}
        </Field>
        <Field label="Who can see it" hint={visibility === "public" ? "Anyone with the link can see status, badges and the API without signing in. Failure messages are visible too." : undefined}>
          {() => (
            <div className="row-inline">
              <Segmented
                label="Who can see it"
                value={visibility}
                onChange={setVisibility}
                options={[
                  { value: "studio", label: "Everyone in the studio" },
                  { value: "team", label: "One team" },
                  { value: "public", label: "Public" },
                ]}
              />
              {visibility === "team" && (
                <select aria-label="Team" value={teamId} onChange={(e) => setTeamId(e.target.value ? Number(e.target.value) : "")} required>
                  <option value="">Pick a team</option>
                  {teams.map((t) => (
                    <option key={t.id} value={t.id}>
                      {t.name}
                    </option>
                  ))}
                </select>
              )}
            </div>
          )}
        </Field>
        <ErrorNote>{error}</ErrorNote>
        <div className="form-actions">
          <Button variant="primary" type="submit" busy={busy}>
            Save
          </Button>
        </div>
      </form>
    </Section>
  );
}

function Setup({ s }: { s: ProjectSettings }) {
  const p = s.project;
  const origin = s.ingest_url.replace(/\/v1\/ingest$/, "");
  const [how, setHow] = useState<"action" | "cli">("action");
  const action = `# In the job that runs your tests:
permissions:
  contents: read
  id-token: write   # lets the job prove which repository it is

steps:
  # ... build and test, writing JUnit XML and coverage ...
  - uses: ROMAGroup/Dashboard/report-action@main
    if: \${{ !cancelled() }}
    with:
      server: ${origin}
      project: ${p.slug}
      outcome: \${{ job.status }}
      junit: target/junit/*.xml
      coverage: target/lcov.info`;
  const cli = `# Any other CI or a build machine. Create an "ingest" token below
# and store it as a secret; never put it on the command line.
export DASHBOARD_TOKEN=…
dashboard-report --server ${origin} --project ${p.slug} \\
  --check build --outcome success \\
  --junit 'target/junit/*.xml' --coverage target/lcov.info`;
  return (
    <Section title="Send reports">
      <div className="stack">
        <Segmented
          label="How CI reports"
          value={how}
          onChange={setHow}
          options={[
            { value: "action", label: "GitHub Actions" },
            { value: "cli", label: "Other CI" },
          ]}
        />
        <pre className="code-block">{how === "action" ? action : cli}</pre>
        <p className="cell-sub">
          {how === "action"
            ? `Reports from GitHub Actions are verified: the Dashboard checks GitHub's signed token says the job ran in ${p.repo || "the linked repository"} at that exact commit. No secret is stored.`
            : "Token reports are marked unverified, because anyone holding the token can send them. Use them only where GitHub Actions isn't available."}
        </p>
        <Field label="Report address">{() => <CopyField value={s.ingest_url} label="report address" />}</Field>
      </div>
    </Section>
  );
}

function Tokens({ s, slug }: { s: ProjectSettings; slug: string }) {
  const [name, setName] = useState("");
  const [scope, setScope] = useState<"ingest" | "read">("ingest");
  const [created, setCreated] = useState<string | null>(null);
  const { run, busy, error } = useMutation();
  const create = async (e: FormEvent) => {
    e.preventDefault();
    const r = await run(() => api.post<{ token: string }>(`/projects/${slug}/tokens`, { name, scope }));
    if (r) {
      setCreated(r.token);
      setName("");
    }
  };
  const revoke = (id: number) => run(() => api.del(`/projects/${slug}/tokens/${id}`));
  const live = s.tokens.filter((t) => !t.revoked_at);
  const revoked = s.tokens.filter((t) => t.revoked_at);
  return (
    <Section title="Tokens">
      <div className="stack">
        <p className="cell-sub">
          An <strong>ingest</strong> token sends reports from CI that can't use GitHub's signed tokens. A <strong>read</strong> token lets a script or agent read a
          private project's API.
        </p>
        {created && (
          <div className="inline-panel stack">
            <p className="strong">Copy this token now. It won't be shown again.</p>
            <CopyField value={created} label="new token" />
            <div>
              <Button size="sm" variant="ghost" onClick={() => setCreated(null)}>
                Done
              </Button>
            </div>
          </div>
        )}
        {live.length > 0 && (
          <ul className="rows plain-rows">
            {live.map((t) => (
              <li key={t.id}>
                <span>
                  <span className="strong">{t.name}</span> <Badge tone="neutral">{t.scope}</Badge>
                  <span className="cell-sub">
                    created {timeAgo(t.created_at)}
                    {t.created_by && <> by {t.created_by}</>} · {t.last_used_at ? `used ${timeAgo(t.last_used_at)}` : "never used"}
                  </span>
                </span>
                <ConfirmButton label="Revoke" confirm="Revoke this token?" icon={Trash2} onConfirm={() => revoke(t.id)} />
              </li>
            ))}
          </ul>
        )}
        <form className="row-inline token-form" onSubmit={create}>
          <input aria-label="Token name" placeholder="Where it's used, e.g. build machine" value={name} onChange={(e) => setName(e.target.value)} required maxLength={80} />
          <Segmented
            label="Token scope"
            value={scope}
            onChange={setScope}
            options={[
              { value: "ingest", label: "Ingest" },
              { value: "read", label: "Read" },
            ]}
          />
          <Button type="submit" icon={Plus} busy={busy}>
            Create token
          </Button>
        </form>
        <ErrorNote>{error}</ErrorNote>
        {revoked.length > 0 && <p className="cell-sub">{revoked.length} revoked token{revoked.length === 1 ? "" : "s"} kept for the record.</p>}
      </div>
    </Section>
  );
}

const BADGE_KINDS = ["health", "build", "tests", "coverage", "status"] as const;

function Badges({ s, slug }: { s: ProjectSettings; slug: string }) {
  const p = s.project;
  const { run, busy, error } = useMutation();
  const [theme, setTheme] = useState<"light" | "dark">("light");
  const key = p.visibility === "public" ? null : s.badge_key;
  const url = (kind: (typeof BADGE_KINDS)[number], extra = "") => {
    const params = new URLSearchParams();
    if (key) params.set("key", key);
    if (extra) params.set("theme", extra);
    const qs = params.toString();
    return `${p.badges[kind]}${qs ? `?${qs}` : ""}`;
  };
  const preview = (kind: (typeof BADGE_KINDS)[number]) => {
    // Previews go through this origin so they load under the CSP.
    const path = new URL(p.badges[kind]).pathname;
    const params = new URLSearchParams();
    if (key) params.set("key", key);
    if (theme === "dark") params.set("theme", "dark");
    const qs = params.toString();
    return `${path}${qs ? `?${qs}` : ""}`;
  };
  const md = `[![${p.name} health](${url("health")})](${p.url})`;
  const canShow = p.visibility === "public" || key;
  return (
    <Section title="Badges">
      <div className="stack">
        {p.visibility !== "public" && (
          <p className="cell-sub">
            This project isn't public, so badges need a badge key in the link. Anyone with the link can see the badge (only the status, never details). Rotate the
            key to cut off old links.
          </p>
        )}
        {canShow ? (
          <>
            <div className="row-inline">
              <Segmented
                label="Preview theme"
                value={theme}
                onChange={setTheme}
                options={[
                  { value: "light", label: "Light" },
                  { value: "dark", label: "Dark" },
                ]}
              />
            </div>
            <div className={`badge-preview ${theme === "dark" ? "is-dark" : ""}`}>
              {BADGE_KINDS.map((k) => (
                <img key={k} src={preview(k)} alt={`${k} badge`} />
              ))}
            </div>
            <Field label="Markdown for a README">{() => <CopyField value={md} label="badge Markdown" />}</Field>
            <p className="cell-sub">
              Other badges: swap <code>/health/</code> for <code>/build/</code>, <code>/tests/</code>, <code>/coverage/</code> or <code>/status/</code>. Add{" "}
              <code>layout=compact</code> or <code>expanded</code>, <code>style=minimal</code> or <code>expressive</code>, <code>theme=dark</code>.
            </p>
          </>
        ) : (
          <p className="muted">No badge key yet.</p>
        )}
        {p.visibility !== "public" && (
          <div className="row-inline">
            <Button size="sm" icon={KeyRound} busy={busy} onClick={() => run(() => api.post(`/projects/${slug}/badge-key`))}>
              {s.badge_key ? "Rotate badge key" : "Create badge key"}
            </Button>
            {s.badge_key && <ConfirmButton label="Remove key" confirm="Break every existing badge link?" onConfirm={() => run(() => api.del(`/projects/${slug}/badge-key`))} />}
          </div>
        )}
        <ErrorNote>{error}</ErrorNote>
      </div>
    </Section>
  );
}

function Policy({ s, slug }: { s: ProjectSettings; slug: string }) {
  const [text, setText] = useState(() => JSON.stringify(s.policy, null, 2));
  useEffect(() => setText(JSON.stringify(s.policy, null, 2)), [s.policy]);
  const [parseError, setParseError] = useState<string | null>(null);
  const { run, busy, error } = useMutation();
  const save = async (e: FormEvent) => {
    e.preventDefault();
    let policy: unknown;
    try {
      policy = JSON.parse(text);
    } catch (err) {
      setParseError(`Not valid JSON: ${(err as Error).message}`);
      return;
    }
    setParseError(null);
    const ok = await run(() => api.put(`/projects/${slug}`, { ...baseBody(s), policy, expected_version: s.version }));
    if (ok) toast("Policy saved");
  };
  return (
    <Section title="Health policy">
      <form className="stack" onSubmit={save}>
        <p className="cell-sub">
          Decides what counts as healthy: required and optional checks, test, coverage, benchmark and security rules, and when results go stale. Leave a field out to use
          the default. See docs/software-health.md for every field.
        </p>
        <Field label="Policy (JSON)" error={parseError}>
          {(id) => <textarea id={id} className="code-input" rows={14} spellCheck={false} value={text} onChange={(e) => setText(e.target.value)} />}
        </Field>
        <ErrorNote>{error}</ErrorNote>
        <div className="form-actions">
          <Button variant="primary" type="submit" busy={busy}>
            Save policy
          </Button>
          <Button variant="ghost" icon={RotateCcw} onClick={() => setText(JSON.stringify(s.default_policy, null, 2))}>
            Show the defaults
          </Button>
        </div>
      </form>
    </Section>
  );
}

function Danger({ s, slug }: { s: ProjectSettings; slug: string }) {
  const navigate = useNavigate();
  const p = s.project;
  const { run, busy, error } = useMutation();
  return (
    <Section title="Other actions">
      <ul className="rows plain-rows danger-rows">
        {s.repo_verified && (
          <li>
            <span>
              <span className="strong">Re-link the repository</span>
              <span className="cell-sub">Only if {p.repo} was deleted and created again. The next verified report links the new one.</span>
            </span>
            <ConfirmButton label="Re-link" confirm="Unlink the current repository?" onConfirm={() => run(() => api.post(`/projects/${slug}/relink`))} busy={busy} />
          </li>
        )}
        <li>
          <span>
            <span className="strong">{p.archived ? "Unarchive" : "Archive"}</span>
            <span className="cell-sub">{p.archived ? "Accept reports again." : "Stop accepting reports. History and badges stay."}</span>
          </span>
          <Button size="sm" variant="ghost" busy={busy} onClick={() => run(() => api.put(`/projects/${slug}`, { ...baseBody(s), archived: !p.archived, expected_version: s.version }), true)}>
            {p.archived ? "Unarchive" : "Archive"}
          </Button>
        </li>
        <li>
          <span>
            <span className="strong">Delete project</span>
            <span className="cell-sub">Removes every report, run and event. Can't be undone.</span>
          </span>
          <ConfirmButton
            label="Delete"
            icon={Trash2}
            confirm={`Delete ${p.name} and all its reports?`}
            onConfirm={async () => {
              const ok = await run(() => api.del(`/projects/${slug}`));
              if (ok) {
                invalidate();
                navigate("/projects");
              }
            }}
          />
        </li>
      </ul>
      <ErrorNote>{error}</ErrorNote>
    </Section>
  );
}
