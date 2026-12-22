import { useMemo, useState, type FormEvent, type ReactNode } from "react";
import { Link, NavLink, Navigate, Route, Routes, useNavigate, useParams } from "react-router-dom";
import { Activity, ExternalLink, GitCommitHorizontal, Plus } from "lucide-react";
import { api, useMutation, useQuery } from "../api";
import { useApp } from "../context";
import { timeAgo } from "../lib/dates";
import type { ProjectHistory, ProjectListItem, ProjectStatus, ScSummary } from "../types";
import { PageHeader, Section } from "../components/Page";
import { Badge, Button, Empty, ErrorNote, Field, Skeleton } from "../components/ui";
import { Segmented } from "../components/inputs";
import { CheckBadge, DayStrip, HEALTH, HealthBadge, MiniTrend, Reasons, TestsCell, fmtDuration, fmtPct, sha7 } from "../components/health";
import { CommitPage, RunPage } from "./ProjectRun";
import { ProjectSettingsPage } from "./ProjectSettings";
import { ScNodePage, ScOverview } from "./SourceControl";

const ORDER = ["failing", "unstable", "stale", "pending", "passing", "unknown"] as const;

export function Projects() {
  const { can } = useApp();
  const { data, loading, error } = useQuery<{ projects: ProjectListItem[] }>("/projects");
  const [adding, setAdding] = useState(false);
  const projects = data?.projects ?? [];
  const counts = useMemo(() => {
    const c: Record<string, number> = {};
    for (const p of projects) c[p.status.status] = (c[p.status.status] ?? 0) + 1;
    return c;
  }, [projects]);
  const sorted = useMemo(
    () => [...projects].sort((a, b) => ORDER.indexOf(a.status.status) - ORDER.indexOf(b.status.status) || a.name.localeCompare(b.name)),
    [projects],
  );

  return (
    <div className="page">
      <PageHeader
        title="Software health"
        lead={
          projects.length ? (
            <span className="health-counts">
              {ORDER.filter((s) => counts[s]).map((s) => (
                <span key={s}>
                  <span className={`status-dot is-${s}`} aria-hidden />
                  {counts[s]} {HEALTH[s].label.toLowerCase()}
                </span>
              ))}
            </span>
          ) : (
            "CI results from every ROMA repository, judged against each project's policy."
          )
        }
        actions={
          can("projects.manage") &&
          !adding && (
            <Button variant="primary" icon={Plus} onClick={() => setAdding(true)}>
              Add project
            </Button>
          )
        }
      />
      {adding && <NewProject onClose={() => setAdding(false)} />}
      <ErrorNote>{error?.message}</ErrorNote>
      {loading && !data ? (
        <Skeleton rows={5} />
      ) : projects.length === 0 ? (
        <Empty
          icon={Activity}
          title="No projects yet"
          action={can("projects.manage") && !adding && <Button size="sm" onClick={() => setAdding(true)}>Add a project</Button>}
        >
          Add a repository, then have its CI send reports with the Dashboard's GitHub Action or the dashboard-report tool.
        </Empty>
      ) : (
        <div className="table-wrap">
          <table className="table projects-table">
            <thead>
              <tr>
                <th>Project</th>
                <th>Status</th>
                <th className="hide-sm">Newest commit</th>
                <th className="num hide-sm">Tests</th>
                <th className="num hide-md">Coverage</th>
                <th className="hide-md">Last 30 days</th>
              </tr>
            </thead>
            <tbody>
              {sorted.map((p) => (
                <ProjectRow key={p.slug} p={p} />
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

function ProjectRow({ p }: { p: ProjectListItem }) {
  const navigate = useNavigate();
  const s = p.status;
  const go = () => navigate(`/projects/${p.slug}`);
  return (
    <tr className="is-clickable" onClick={go}>
      <td>
        <Link to={`/projects/${p.slug}`} className="link-btn strong" onClick={(e) => e.stopPropagation()}>
          {p.name}
        </Link>
        <div className="cell-sub">
          {p.repo || p.slug}
          {p.visibility !== "studio" && <> · {p.visibility === "public" ? "Public" : "Team only"}</>}
        </div>
      </td>
      <td>
        <HealthBadge status={s.status} under={s.conclusive_status} />
        {s.reasons[0] && s.status !== "passing" && <div className="cell-sub truncate-2 project-reason">{s.reasons[0].message}</div>}
      </td>
      <td className="hide-sm">
        {s.commit ? (
          <>
            <span className="sha">{sha7(s.commit.sha)}</span> <span className="truncate-2 commit-title">{s.commit.title}</span>
            <div className="cell-sub">{s.updated_at ? `reported ${timeAgo(s.updated_at)}` : ""}</div>
          </>
        ) : (
          <span className="muted">No reports yet</span>
        )}
      </td>
      <td className="num hide-sm">
        <TestsCell t={s.tests} />
      </td>
      <td className="num hide-md">{fmtPct(s.coverage)}</td>
      <td className="hide-md">
        <DayStrip days={p.uptime.days} label={`${p.name}, last 30 days`} />
        <div className="cell-sub">{p.uptime.healthy_pct == null ? "No data" : `${p.uptime.healthy_pct}% healthy`}</div>
      </td>
    </tr>
  );
}

function slugify(s: string) {
  return s
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60);
}

function NewProject({ onClose }: { onClose: () => void }) {
  const { teams } = useApp();
  const navigate = useNavigate();
  const [name, setName] = useState("");
  const [slug, setSlug] = useState("");
  const [slugTouched, setSlugTouched] = useState(false);
  const [repo, setRepo] = useState("");
  const [branch, setBranch] = useState("main");
  const [visibility, setVisibility] = useState<"studio" | "team" | "public">("studio");
  const [teamId, setTeamId] = useState<number | "">("");
  const { run, busy, error } = useMutation();
  const effectiveSlug = slugTouched ? slug : slugify(name);
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const r = await run(() =>
      api.post<{ slug: string }>("/projects", {
        name,
        slug: effectiveSlug,
        repo,
        default_branch: branch,
        visibility,
        team_id: visibility === "team" ? teamId || null : null,
      }),
    );
    if (r) navigate(`/projects/${r.slug}/settings`);
  };
  return (
    <form className="inline-panel stack" onSubmit={submit}>
      <div className="row-2">
        <Field label="Name">{(id) => <input id={id} value={name} onChange={(e) => setName(e.target.value)} required autoFocus placeholder="Engine" />}</Field>
        <Field label="Short name" hint="Used in badge links and reports. Can't change later.">
          {(id) => (
            <input
              id={id}
              value={effectiveSlug}
              onChange={(e) => {
                setSlugTouched(true);
                setSlug(e.target.value.toLowerCase());
              }}
              required
              pattern="[a-z0-9](?:[a-z0-9-]*[a-z0-9])?"
            />
          )}
        </Field>
      </div>
      <div className="row-2">
        <Field label="GitHub repository" hint="owner/name. Only this repository's workflows can send verified reports.">
          {(id) => <input id={id} value={repo} onChange={(e) => setRepo(e.target.value)} placeholder="ROMAGroup/Engine" />}
        </Field>
        <Field label="Branch to judge">{(id) => <input id={id} value={branch} onChange={(e) => setBranch(e.target.value)} required />}</Field>
      </div>
      <Field label="Who can see it" hint={visibility === "public" ? "Anyone with the link can see status, badges and the API, without signing in." : undefined}>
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
          Add project
        </Button>
        <Button variant="ghost" onClick={onClose}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

// ---------- one project ----------

export function ProjectPage() {
  const { slug = "" } = useParams();
  const { can } = useApp();
  const status = useQuery<ProjectStatus>(`/projects/${slug}/status`);
  // The SourceControl tab shows once an install has reported to this project.
  const sc = useQuery<ScSummary>(`/projects/${slug}/sourcecontrol`);
  const hasSc = !!sc.data && sc.data.instances.length + sc.data.servers.length > 0;
  const p = status.data?.project;
  if (status.error?.status === 404) {
    return (
      <div className="page">
        <Empty icon={Activity} title="Project not found">
          It may have been deleted, or it's limited to a team you're not in. <Link to="/projects">All projects</Link>
        </Empty>
      </div>
    );
  }
  const base = `/projects/${slug}`;
  return (
    <div className="page">
      <PageHeader
        title={
          <>
            <Link to="/projects" className="crumb">
              Software health
            </Link>
            <span className="crumb-sep" aria-hidden>
              /
            </span>
            {p?.name ?? slug}
          </>
        }
        lead={
          p && (
            <>
              {p.repo ? (
                <a href={`https://github.com/${p.repo}`} target="_blank" rel="noreferrer noopener">
                  {p.repo}
                </a>
              ) : (
                p.slug
              )}{" "}
              · judged on <span className="sha">{p.branch}</span>
              {p.visibility === "public" && <> · Public</>}
              {p.visibility === "team" && <> · Team only</>}
              {p.archived && <> · Archived</>}
            </>
          )
        }
      />
      <nav className="tabs" aria-label="Project">
        <NavLink end to={base} className={({ isActive }) => `tab ${isActive ? "is-on" : ""}`}>
          Overview
        </NavLink>
        <NavLink to={`${base}/commits`} className={({ isActive }) => `tab ${isActive ? "is-on" : ""}`}>
          Commits
        </NavLink>
        <NavLink to={`${base}/timeline`} className={({ isActive }) => `tab ${isActive ? "is-on" : ""}`}>
          Timeline
        </NavLink>
        {hasSc && (
          <NavLink to={`${base}/sourcecontrol`} className={({ isActive }) => `tab ${isActive ? "is-on" : ""}`}>
            SourceControl
          </NavLink>
        )}
        {can("projects.manage") && (
          <NavLink to={`${base}/settings`} className={({ isActive }) => `tab ${isActive ? "is-on" : ""}`}>
            Settings
          </NavLink>
        )}
      </nav>
      <ErrorNote>{status.error && status.error.status !== 404 ? status.error.message : null}</ErrorNote>
      <Routes>
        <Route index element={<Overview slug={slug} status={status.data} />} />
        <Route path="commits" element={<Commits slug={slug} />} />
        <Route path="commits/:sha" element={<CommitPage slug={slug} />} />
        <Route path="runs/:id" element={<RunPage slug={slug} />} />
        <Route path="timeline" element={<TimelineTab slug={slug} />} />
        <Route path="sourcecontrol" element={<ScOverview slug={slug} />} />
        <Route path="sourcecontrol/:kind/:id" element={<ScNodePage slug={slug} />} />
        {can("projects.manage") && <Route path="settings" element={<ProjectSettingsPage slug={slug} />} />}
        <Route path="*" element={<Navigate to={base} replace />} />
      </Routes>
    </div>
  );
}

function Headline({ s, slug }: { s: ProjectStatus; slug: string }) {
  const commitLink = (sha: string) => <Link to={`/projects/${slug}/commits/${sha}`} className="sha">{sha7(sha)}</Link>;
  let answer: ReactNode;
  switch (s.status) {
    case "failing":
      answer = s.introduced_by ? <>Failing since {commitLink(s.introduced_by)}{s.introduced_by !== s.commit?.sha && <>, still failing at {commitLink(s.commit!.sha)}</>}.</> : <>Failing.</>;
      break;
    case "passing":
      answer = <>Healthy at {s.commit && commitLink(s.commit.sha)}.</>;
      break;
    case "unstable":
      answer = <>Works at {s.commit && commitLink(s.commit.sha)}, with problems to look at.</>;
      break;
    case "pending":
      answer = <>Waiting for checks on {s.commit && commitLink(s.commit.sha)}. The last finished commit was {s.conclusive_status ? HEALTH[s.conclusive_status].label.toLowerCase() : "unknown"}.</>;
      break;
    case "stale":
      answer = <>Results are out of date. The last ones, for {s.commit && commitLink(s.commit.sha)}, were {s.conclusive_status ? HEALTH[s.conclusive_status].label.toLowerCase() : "unknown"}.</>;
      break;
    default:
      answer = <>No reports yet. Set up reporting in Settings.</>;
  }
  return (
    <div className="health-head">
      <HealthBadge status={s.status} />
      <div className="health-head-text">
        <p className="health-answer">{answer}</p>
        <p className="cell-sub">
          {s.commit && <>“{s.commit.title || "untitled commit"}”</>}
          {s.updated_at && <> · last report {timeAgo(s.updated_at)}</>}
          {s.duration_ms != null && <> · slowest check {fmtDuration(s.duration_ms)}</>}
        </p>
      </div>
    </div>
  );
}

function Overview({ slug, status }: { slug: string; status?: ProjectStatus }) {
  const history = useQuery<ProjectHistory>(`/projects/${slug}/history?days=30`);
  if (!status) return <Skeleton rows={6} />;
  const h = history.data;
  return (
    <div className="stack-lg">
      <section className="health-summary">
        <Headline s={status} slug={slug} />
        <Reasons reasons={status.reasons} limit={8} />
      </section>

      {status.checks.length > 0 && (
        <Section title="Checks on the newest commit">
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Check</th>
                  <th>Result</th>
                  <th className="num">Tests</th>
                  <th className="num hide-sm">Coverage</th>
                  <th className="num hide-sm">Time</th>
                  <th className="hide-md">Failing since</th>
                </tr>
              </thead>
              <tbody>
                {status.checks.map((c) => (
                  <tr key={c.name}>
                    <td>
                      {c.run_id ? (
                        <Link className="link-btn strong" to={`/projects/${slug}/runs/${c.run_id}`}>
                          {c.name}
                        </Link>
                      ) : (
                        <span className="strong">{c.name}</span>
                      )}
                      <div className="cell-sub">
                        {c.required ? "Required" : "Optional"}
                        {c.attempt && c.attempt > 1 && <> · attempt {c.attempt}</>}
                        {c.from_commit && <> · from {sha7(c.from_commit)}</>}
                      </div>
                    </td>
                    <td>
                      <CheckBadge state={c.state} />
                    </td>
                    <td className="num">
                      <TestsCell t={c.tests} />
                    </td>
                    <td className="num hide-sm">{fmtPct(c.coverage)}</td>
                    <td className="num hide-sm">{fmtDuration(c.duration_ms)}</td>
                    <td className="hide-md">
                      {c.introduced_by ? (
                        <Link to={`/projects/${slug}/commits/${c.introduced_by}`} className="sha">
                          {sha7(c.introduced_by)}
                        </Link>
                      ) : (
                        <span className="muted">–</span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Section>
      )}

      {!h ? (
        <Skeleton rows={4} />
      ) : (
        <>
          <Section title="Last 30 days">
            <div className="month-health">
              <DayStrip days={h.uptime.days} label="Health over the last 30 days" />
              <p className="cell-sub">
                {h.uptime.healthy_pct == null ? "No data in this period." : `Healthy ${h.uptime.healthy_pct}% of the time · ${h.commits.length} commits reported`}
                {h.reliability.map((r) => (
                  <span key={r.check}>
                    {" "}
                    · {r.check} succeeded {r.success_pct}% of {r.runs} runs
                  </span>
                ))}
              </p>
            </div>
          </Section>
          <div className="overview-grid">
            <div className="col-main stack-lg">
              <Section title="Suites that fail most">
                {h.suites.filter((s) => s.failed_runs > 0).length === 0 ? (
                  <p className="muted">No suite failed on {status.branch} in the last 30 days.</p>
                ) : (
                  <div className="table-wrap">
                    <table className="table">
                      <thead>
                        <tr>
                          <th>Suite</th>
                          <th className="num">Failed runs</th>
                          <th className="hide-sm">Last failed</th>
                        </tr>
                      </thead>
                      <tbody>
                        {h.suites
                          .filter((s) => s.failed_runs > 0)
                          .slice(0, 8)
                          .map((s) => (
                            <tr key={s.name}>
                              <td>
                                <span className="strong">{s.name}</span>
                                {s.group && <div className="cell-sub">{s.group}</div>}
                              </td>
                              <td className="num">
                                {s.failed_runs}
                                <span className="muted"> of {s.runs}</span>
                              </td>
                              <td className="hide-sm">{s.last_failed_at ? timeAgo(s.last_failed_at) : "–"}</td>
                            </tr>
                          ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </Section>
              <Section title="Flaky tests">
                {h.flaky.length === 0 ? (
                  <p className="muted">None seen. Tests that fail and then pass on a retry show up here.</p>
                ) : (
                  <ul className="rows plain-rows">
                    {h.flaky.slice(0, 8).map((f) => (
                      <li key={`${f.check}-${f.test}`}>
                        <span className="truncate">{f.test}</span>
                        <span className="cell-sub">
                          {f.check} · {f.times}× · {f.fixed_at ? <Badge tone="good">Fixed</Badge> : `last ${timeAgo(f.last_seen_at)}`}
                        </span>
                      </li>
                    ))}
                  </ul>
                )}
              </Section>
            </div>
            <div className="col-side stack-lg">
              <Section title="Is it getting slower?">
                {h.trends.length === 0 && h.benchmarks.length === 0 ? (
                  <p className="muted">No timings yet.</p>
                ) : (
                  <ul className="rows plain-rows trend-rows">
                    {h.trends
                      .filter((t) => t.points.some((p) => p.duration_ms != null))
                      .map((t) => {
                        const vals = t.points.filter((p) => p.duration_ms != null).map((p) => p.duration_ms!);
                        return (
                          <li key={t.check}>
                            <span>
                              <span className="strong">{t.check}</span>
                              <span className="cell-sub">build time, now {fmtDuration(vals[vals.length - 1])}</span>
                            </span>
                            <MiniTrend values={vals} label={`${t.check} build time`} width={110} />
                          </li>
                        );
                      })}
                    {h.benchmarks.map((b) => {
                      const vals = b.points.map((p) => p.value);
                      const last = b.points[b.points.length - 1];
                      return (
                        <li key={b.name}>
                          <span>
                            <span className="strong">{b.name}</span>
                            <span className="cell-sub">
                              benchmark, now {last.value} {last.unit}
                            </span>
                          </span>
                          <MiniTrend values={vals} label={`${b.name} benchmark`} width={110} lowerIsBetter={last.lower_is_better} />
                        </li>
                      );
                    })}
                  </ul>
                )}
              </Section>
              <Section title="Recent changes" action={<Link className="section-link" to={`/projects/${slug}/timeline`}>Timeline</Link>}>
                <EventList events={h.events.slice(0, 6)} slug={slug} compact />
              </Section>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

function Commits({ slug }: { slug: string }) {
  const { data } = useQuery<ProjectHistory>(`/projects/${slug}/history?days=90`);
  if (!data) return <Skeleton rows={8} />;
  if (!data.commits.length)
    return (
      <Empty icon={GitCommitHorizontal} title="No commits reported">
        Commits appear here when CI sends reports for {data.branch}.
      </Empty>
    );
  return (
    <div className="table-wrap">
      <table className="table">
        <thead>
          <tr>
            <th>Commit</th>
            <th>Status</th>
            <th className="num hide-sm">Tests</th>
            <th className="num hide-md">Coverage</th>
            <th className="num hide-md">Slowest check</th>
            <th className="hide-sm">Reported</th>
          </tr>
        </thead>
        <tbody>
          {data.commits.map((c) => (
            <tr key={c.sha}>
              <td>
                <Link to={`/projects/${slug}/commits/${c.sha}`} className="sha">
                  {sha7(c.sha)}
                </Link>{" "}
                <span className="commit-title truncate">{c.title}</span>
              </td>
              <td>
                <HealthBadge status={c.status} />
              </td>
              <td className="num hide-sm">
                <TestsCell t={c.tests} />
              </td>
              <td className="num hide-md">{fmtPct(c.coverage)}</td>
              <td className="num hide-md">{fmtDuration(c.duration_ms)}</td>
              <td className="hide-sm">{timeAgo(c.first_seen)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

const EVENT_TONE: Record<string, string> = {
  regression: "bad",
  recovered: "good",
  first_passing: "good",
  first_report: "neutral",
  suites_added: "neutral",
  coverage_change: "neutral",
  duration_change: "warn",
  performance_change: "warn",
  security_change: "bad",
  flaky_detected: "warn",
  flaky_fixed: "good",
};

function EventList({ events, slug, compact }: { events: ProjectHistory["events"]; slug: string; compact?: boolean }) {
  if (!events.length) return <p className="muted">Nothing notable yet.</p>;
  return (
    <ol className={`health-events ${compact ? "is-compact" : ""}`}>
      {events.map((e) => {
        const better = e.detail.better === true || (e.kind === "coverage_change" && Number(e.detail.to) > Number(e.detail.from)) || (e.kind === "duration_change" && Number(e.detail.to_ms) < Number(e.detail.from_ms));
        const tone = better ? "good" : (EVENT_TONE[e.kind] ?? "neutral");
        return (
          <li key={e.id}>
            <span className={`status-dot is-tone-${tone}`} aria-hidden />
            <div>
              <p>{e.title}</p>
              <p className="cell-sub">
                <time dateTime={e.at}>{timeAgo(e.at)}</time>
                {e.commit && (
                  <>
                    {" "}
                    · <Link to={`/projects/${slug}/commits/${e.commit}`} className="sha">{sha7(e.commit)}</Link>
                  </>
                )}
                {typeof e.detail.reason === "string" && !compact && <> · {e.detail.reason}</>}
              </p>
            </div>
          </li>
        );
      })}
    </ol>
  );
}

function TimelineTab({ slug }: { slug: string }) {
  const { data } = useQuery<ProjectHistory>(`/projects/${slug}/history?days=90`);
  if (!data) return <Skeleton rows={8} />;
  return (
    <div className="page narrow-inner">
      <p className="page-lead timeline-lead">
        Changes in health on {data.branch} over the last {data.days} days: regressions and recoveries, new suites, coverage and speed shifts, flaky tests.
      </p>
      <EventList events={data.events} slug={slug} />
      {data.events.length > 0 && (
        <p className="cell-sub">
          <ExternalLink size={12} aria-hidden /> Full logs stay in each CI run, linked from the run pages.
        </p>
      )}
    </div>
  );
}
