import { useState, type ReactNode } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import { ExternalLink, GitCommitHorizontal, ShieldCheck, ShieldAlert } from "lucide-react";
import { useQuery } from "../api";
import { timeAgo } from "../lib/dates";
import type { CommitDetail, RunDetail, RunSummary, SuiteReport } from "../types";
import { Section } from "../components/Page";
import { Badge, Empty, ErrorNote, Skeleton } from "../components/ui";
import { CheckBadge, HealthBadge, Reasons, TestsCell, fmtDuration, fmtPct, sha7 } from "../components/health";

const CONCLUSION: Record<RunSummary["conclusion"], { label: string; tone: "good" | "bad" | "muted" }> = {
  success: { label: "Succeeded", tone: "good" },
  failure: { label: "Failed", tone: "bad" },
  cancelled: { label: "Cancelled", tone: "muted" },
};

function Verified({ r }: { r: RunSummary }) {
  return r.verified ? (
    <span className="verified" title="Signed by the repository's GitHub workflow (OIDC)">
      <ShieldCheck size={14} aria-hidden /> Verified
    </span>
  ) : (
    <span className="unverified" title={`Sent with a project token${r.actor ? ` (${r.actor})` : ""}; not tied to a workflow`}>
      <ShieldAlert size={14} aria-hidden /> Token
    </span>
  );
}

export function CommitPage({ slug }: { slug: string }) {
  const { sha = "" } = useParams();
  const [branch, setBranch] = useState<string | null>(null);
  const q = useQuery<CommitDetail>(`/projects/${slug}/commits/${sha}${branch ? `?branch=${encodeURIComponent(branch)}` : ""}`);
  if (q.error?.status === 404)
    return (
      <Empty icon={GitCommitHorizontal} title="Commit not found">
        No reports mention {sha7(sha)}. <Link to={`/projects/${slug}/commits`}>All commits</Link>
      </Empty>
    );
  const c = q.data;
  if (!c) return q.error ? <ErrorNote>{q.error.message}</ErrorNote> : <Skeleton rows={6} />;
  return (
    <div className="stack-lg">
      <section className="health-summary">
        <div className="health-head">
          <HealthBadge status={c.status} under={c.conclusive_status} />
          <div className="health-head-text">
            <p className="health-answer">
              <span className="sha">{sha7(c.sha)}</span> {c.title || "Untitled commit"}
            </p>
            <p className="cell-sub">
              {c.author && <>{c.author} · </>}first reported {timeAgo(c.first_seen_at)}
              {c.introduced_by && c.introduced_by !== c.sha && (
                <>
                  {" "}
                  · failing since <Link className="sha" to={`/projects/${slug}/commits/${c.introduced_by}`}>{sha7(c.introduced_by)}</Link>
                </>
              )}
              {c.introduced_by === c.sha && <> · this commit introduced the failure</>}
            </p>
          </div>
          {c.branches.length > 1 && (
            <select className="branch-select" aria-label="Branch" value={c.branch} onChange={(e) => setBranch(e.target.value)}>
              {c.branches.map((b) => (
                <option key={b} value={b}>
                  {b}
                </option>
              ))}
            </select>
          )}
        </div>
        {!c.is_latest && c.newer_commit && (
          <p className="note-line">
            Not the newest commit on {c.branch}. The project's status comes from{" "}
            <Link className="sha" to={`/projects/${slug}/commits/${c.newer_commit}`}>
              {sha7(c.newer_commit)}
            </Link>
            .
          </p>
        )}
        <Reasons reasons={c.reasons} />
      </section>

      <Section title="Checks">
        {c.checks.length === 0 ? (
          <p className="muted">No checks reported for this commit.</p>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Check</th>
                  <th>Result</th>
                  <th className="num">Tests</th>
                  <th className="num hide-sm">Coverage</th>
                  <th className="num hide-sm">Time</th>
                </tr>
              </thead>
              <tbody>
                {c.checks.map((k) => (
                  <tr key={k.name}>
                    <td>
                      {k.run_id ? (
                        <Link className="link-btn strong" to={`/projects/${slug}/runs/${k.run_id}`}>
                          {k.name}
                        </Link>
                      ) : (
                        <span className="strong">{k.name}</span>
                      )}
                      <div className="cell-sub">
                        {k.required ? "Required" : "Optional"}
                        {k.from_commit && <> · result carried from {sha7(k.from_commit)}</>}
                      </div>
                    </td>
                    <td>
                      <CheckBadge state={k.state} />
                    </td>
                    <td className="num">
                      <TestsCell t={k.tests} />
                    </td>
                    <td className="num hide-sm">{fmtPct(k.coverage)}</td>
                    <td className="num hide-sm">{fmtDuration(k.duration_ms)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Section>

      <Section title="Every report for this commit">
        <RunTable runs={c.runs} slug={slug} />
      </Section>
    </div>
  );
}

function RunTable({ runs, slug }: { runs: RunSummary[]; slug: string }) {
  const navigate = useNavigate();
  if (!runs.length) return <p className="muted">None.</p>;
  return (
    <div className="table-wrap">
      <table className="table">
        <thead>
          <tr>
            <th>Check</th>
            <th>Result</th>
            <th className="num hide-sm">Tests</th>
            <th className="hide-sm">Source</th>
            <th className="hide-md">Received</th>
          </tr>
        </thead>
        <tbody>
          {runs.map((r) => {
            const s = CONCLUSION[r.conclusion];
            return (
              <tr key={r.id} className="is-clickable" onClick={() => navigate(`/projects/${slug}/runs/${r.id}`)}>
                <td>
                  <Link className="link-btn strong" to={`/projects/${slug}/runs/${r.id}`} onClick={(e) => e.stopPropagation()}>
                    {r.check}
                  </Link>
                  <div className="cell-sub">
                    {r.branch}
                    {r.attempt > 1 && <> · attempt {r.attempt}</>}
                  </div>
                </td>
                <td>
                  <Badge tone={s.tone}>{s.label}</Badge>
                </td>
                <td className="num hide-sm">
                  <TestsCell t={r.tests} />
                </td>
                <td className="hide-sm">
                  <Verified r={r} />
                </td>
                <td className="hide-md">{timeAgo(r.received_at)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

export function RunPage({ slug }: { slug: string }) {
  const { id = "" } = useParams();
  const q = useQuery<RunDetail>(`/projects/${slug}/runs/${id}`);
  if (q.error?.status === 404)
    return (
      <Empty icon={GitCommitHorizontal} title="Run not found">
        <Link to={`/projects/${slug}`}>Back to the project</Link>
      </Empty>
    );
  const r = q.data;
  if (!r) return q.error ? <ErrorNote>{q.error.message}</ErrorNote> : <Skeleton rows={6} />;
  const s = CONCLUSION[r.conclusion];
  const suites = r.suites ?? [];
  const failing = suites.filter((x) => x.failed > 0);
  const passing = suites.filter((x) => x.failed === 0);
  return (
    <div className="stack-lg">
      <section className="health-summary">
        <div className="health-head">
          <Badge tone={s.tone}>{s.label}</Badge>
          <div className="health-head-text">
            <p className="health-answer">
              {r.check} on{" "}
              <Link className="sha" to={`/projects/${slug}/commits/${r.commit}`}>
                {sha7(r.commit)}
              </Link>{" "}
              {r.commit_title}
            </p>
            <p className="cell-sub run-meta">
              <Verified r={r} />
              <span>
                {r.branch}
                {r.attempt > 1 && <> · attempt {r.attempt}</>}
              </span>
              {r.workflow && (
                <span>
                  {r.workflow}
                  {r.job && <> / {r.job}</>}
                </span>
              )}
              {r.runner && <span>{r.runner} runner</span>}
              <span>{fmtDuration(r.duration_ms)}</span>
              <span>received {timeAgo(r.received_at)}</span>
              {r.url && (
                <a href={r.url} target="_blank" rel="noreferrer noopener">
                  Open in CI <ExternalLink size={12} aria-hidden />
                </a>
              )}
            </p>
          </div>
        </div>
      </section>

      {r.details_purged_at && (
        <p className="note-line">Test details for this run were removed {timeAgo(r.details_purged_at)} under the retention policy. The totals below are kept.</p>
      )}

      <div className="stat-row">
        <Stat label="Tests">
          <TestsCell t={r.tests} />
        </Stat>
        <Stat label="Coverage">
          {fmtPct(r.coverage_detail?.lines ?? r.coverage)}
          {r.coverage_detail?.branches != null && <span className="muted"> · {fmtPct(r.coverage_detail.branches)} branches</span>}
        </Stat>
        <Stat label="Errors / warnings">
          <span className={r.errors ? "text-bad" : ""}>{r.errors}</span>
          <span className="muted"> / </span>
          <span className={r.warnings ? "text-warn" : ""}>{r.warnings}</span>
        </Stat>
      </div>

      {suites.length > 0 && (
        <Section title={failing.length ? `Suites · ${failing.length} failing` : "Suites"}>
          <ul className="suites">
            {[...failing, ...passing].map((x) => (
              <SuiteRow key={x.name} s={x} />
            ))}
          </ul>
        </Section>
      )}

      {r.benchmarks.length > 0 && (
        <Section title="Benchmarks">
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Benchmark</th>
                  <th className="num">Value</th>
                  <th className="num">Recent median</th>
                  <th className="num">Change</th>
                </tr>
              </thead>
              <tbody>
                {r.benchmarks.map((b) => {
                  const delta = b.baseline ? ((b.value - b.baseline) / b.baseline) * 100 : null;
                  const worse = delta != null && (b.lower_is_better ? delta > 10 : delta < -10);
                  return (
                    <tr key={b.name}>
                      <td className="strong">{b.name}</td>
                      <td className="num">
                        {b.value} <span className="muted">{b.unit}</span>
                      </td>
                      <td className="num">{b.baseline ?? "–"}</td>
                      <td className={`num ${worse ? "text-bad" : ""}`}>{delta == null ? "–" : `${delta > 0 ? "+" : ""}${delta.toFixed(1)}%`}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </Section>
      )}

      {r.security && r.security.length > 0 && (
        <Section title="Security scans">
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Tool</th>
                  <th className="num">Critical</th>
                  <th className="num">High</th>
                  <th className="num">Medium</th>
                  <th className="num">Low</th>
                </tr>
              </thead>
              <tbody>
                {r.security.map((x) => (
                  <tr key={x.tool}>
                    <td className="strong">{x.tool}</td>
                    <td className={`num ${x.critical ? "text-bad" : ""}`}>{x.critical}</td>
                    <td className={`num ${x.high ? "text-bad" : ""}`}>{x.high}</td>
                    <td className="num">{x.medium}</td>
                    <td className="num">{x.low}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Section>
      )}

      {r.diagnostics?.samples && r.diagnostics.samples.length > 0 && (
        <Section title="Compiler and lint messages">
          <pre className="log-sample">{r.diagnostics.samples.join("\n")}</pre>
          <p className="cell-sub">A sanitized sample. Full logs stay in CI.</p>
        </Section>
      )}

      <p className="cell-sub">
        CI run {r.ci_run_id} via {r.provider}
        {r.event && <>, triggered by {r.event}</>}
        {r.tool && <> · sent by {r.tool}</>}
      </p>
    </div>
  );
}

function Stat({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="stat">
      <span className="stat-label">{label}</span>
      <span className="stat-value num">{children}</span>
    </div>
  );
}

function SuiteRow({ s }: { s: SuiteReport }) {
  const head = (
    <>
      <span className={`status-dot is-${s.failed ? "failing" : "passing"}`} aria-hidden />
      <span className="strong suite-name">{s.name}</span>
      {s.group && <span className="cell-sub">{s.group}</span>}
      <span className="suite-counts num">
        {s.passed}
        <span className="muted">/{s.tests}</span>
        {s.failed > 0 && <span className="text-bad"> · {s.failed} failed</span>}
        {s.skipped > 0 && <span className="muted"> · {s.skipped} skipped</span>}
        {s.flaky && s.flaky.length > 0 && <span className="text-warn"> · {s.flaky.length} flaky</span>}
        <span className="muted"> · {fmtDuration(s.duration_ms)}</span>
      </span>
    </>
  );
  const hasDetail = (s.failures?.length ?? 0) > 0 || (s.flaky?.length ?? 0) > 0;
  if (!hasDetail) return <li className="suite">{<div className="suite-head">{head}</div>}</li>;
  return (
    <li className="suite">
      <details open={s.failed > 0}>
        <summary className="suite-head">{head}</summary>
        <ul className="failures">
          {s.failures?.map((f, i) => (
            <li key={i}>
              <p className="strong">{f.test}</p>
              {f.file && (
                <p className="cell-sub">
                  {f.file}
                  {f.line != null && `:${f.line}`}
                </p>
              )}
              {f.message && <pre className="log-sample">{f.message}</pre>}
            </li>
          ))}
          {s.flaky?.map((t) => (
            <li key={`flaky-${t}`}>
              <p>
                <Badge tone="warn">Flaky</Badge> {t}
              </p>
              <p className="cell-sub">Failed, then passed on a retry in the same run.</p>
            </li>
          ))}
        </ul>
      </details>
    </li>
  );
}
