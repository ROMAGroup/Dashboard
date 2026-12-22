// SourceControl analysis: the product, each working copy (instance) and each
// host (server). Server side: server/src/sourcecontrol, docs/sourcecontrol.md.

import { Link, useParams } from "react-router-dom";
import { AlertTriangle, Check, Clock, GitBranch, X, type LucideIcon } from "lucide-react";
import { useQuery } from "../api";
import { timeAgo } from "../lib/dates";
import type { Tone } from "../lib/kinds";
import type { ScCheck, ScLevel, ScNode, ScNodeDetail, ScRepo, ScSummary } from "../types";
import { Section } from "../components/Page";
import { Badge, Empty, ErrorNote, Skeleton } from "../components/ui";
import { HealthBadge, MiniTrend } from "../components/health";

export const LEVEL: Record<ScLevel, { label: string; tone: Tone; icon: LucideIcon }> = {
  ok: { label: "Healthy", tone: "good", icon: Check },
  warning: { label: "Needs attention", tone: "warn", icon: AlertTriangle },
  problem: { label: "Problem", tone: "bad", icon: X },
  stale: { label: "Not heard from", tone: "muted", icon: Clock },
};

/** Plain words for the finding codes the server sends. */
export const ISSUE: Record<string, string> = {
  damaged: "Damaged repository",
  journal: "Journal doesn't verify",
  leaks: "Secrets in public files",
  merging: "Merge left open",
  disk: "Disk nearly full",
  tls: "Certificate expiring",
  backup: "No recent backup",
  errors: "Many failed requests",
  outdated: "Older version",
  stale: "Not heard from",
};
export const issueName = (code: string) => ISSUE[code] ?? code;

const OS: Record<string, string> = { linux: "Linux", windows: "Windows", macos: "macOS", other: "Other" };

export function fmtBytes(n: number | null | undefined): string {
  if (n == null) return "–";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(v < 10 ? 1 : 0)} ${units[i]}`;
}

export function freePct(disk: ScNode["disk"]): number | null {
  if (!disk || disk.total_bytes <= 0) return null;
  return (disk.free_bytes / disk.total_bytes) * 100;
}

export function LevelBadge({ level }: { level: ScLevel }) {
  const l = LEVEL[level];
  const Icon = l.icon;
  return (
    <Badge tone={l.tone}>
      <Icon size={12} aria-hidden strokeWidth={2.5} />
      {l.label}
    </Badge>
  );
}

function CheckCell({ state, what }: { state: ScCheck; what: string }) {
  if (state === "ok") return <span>Passed</span>;
  if (state === "failed") return <span className="text-bad strong">Failed</span>;
  return <span className="muted" title={`${what} was not run`}>Not run</span>;
}

/** "3 healthy, 1 needs attention" for a set of counts. */
export function countLine(c: ScSummary["product"]["instances"]): string {
  const parts = [
    c.ok && `${c.ok} healthy`,
    c.warning && `${c.warning} need${c.warning === 1 ? "s" : ""} attention`,
    c.problem && `${c.problem} with a problem`,
    c.stale && `${c.stale} not heard from`,
  ].filter(Boolean);
  return parts.length ? parts.join(", ") : "none yet";
}

export function ScOverview({ slug }: { slug: string }) {
  const q = useQuery<ScSummary>(`/projects/${slug}/sourcecontrol`);
  if (q.error) return <ErrorNote>{q.error.message}</ErrorNote>;
  if (!q.data) return <Skeleton rows={5} />;
  const d = q.data;
  const p = d.product;
  if (!d.instances.length && !d.servers.length) {
    return (
      <Empty icon={GitBranch} title="No SourceControl installs have reported yet">
        On each machine with sc, set DASHBOARD_TOKEN to an ingest token for this project and run{" "}
        <code>dashboard-report sc instance</code> in a working copy, or <code>dashboard-report sc server</code> on the host. See
        docs/sourcecontrol.md.
      </Empty>
    );
  }
  return (
    <div className="stack-lg">
      <Section title="The product">
        <div className="health-summary">
          <div className="health-head">
            <HealthBadge status={d.ci.status} />
            <p className="health-head-text">
              Builds and tests of {d.project.name}.{" "}
              <Link to={`/projects/${slug}`}>See the checks</Link>
            </p>
          </div>
          <div className="stat-row">
            <div className="stat">
              <span className="stat-label">Newest version in use</span>
              <span className="stat-value num">{p.latest_version ?? "–"}</span>
            </div>
            <div className="stat">
              <span className="stat-label">On the newest version</span>
              <span className="stat-value num">{p.on_latest_pct == null ? "–" : `${Math.round(p.on_latest_pct)}%`}</span>
            </div>
            <div className="stat">
              <span className="stat-label">Instances</span>
              <span className="stat-value num">{p.instances.total}</span>
              <span className="cell-sub">{countLine(p.instances)}</span>
            </div>
            <div className="stat">
              <span className="stat-label">Servers</span>
              <span className="stat-value num">{p.servers.total}</span>
              <span className="cell-sub">{countLine(p.servers)}</span>
            </div>
          </div>
        </div>
      </Section>
      <div className="overview-grid">
        <div className="col-main stack-lg">
          <NodeList title="Instances" empty="No working copy has reported yet." nodes={d.instances} slug={slug} latest={p.latest_version} />
          <NodeList title="Servers" empty="No server has reported yet." nodes={d.servers} slug={slug} latest={p.latest_version} />
        </div>
        <div className="col-side stack-lg">
          <Section title="Most common problems">
            {p.issues.length === 0 ? (
              <p className="muted">Nothing found on any install heard from in the last {d.rules.active_days} days.</p>
            ) : (
              <ul className="rows plain-rows">
                {p.issues.map((i) => (
                  <li key={i.code}>
                    <span>{issueName(i.code)}</span>
                    <span className="num">{i.nodes}</span>
                  </li>
                ))}
              </ul>
            )}
          </Section>
          <Split title="Versions" rows={p.versions} label={(v) => v} />
          <Split title="Operating systems" rows={p.os} label={(o) => OS[o] ?? o} />
        </div>
      </div>
    </div>
  );
}

function Split({ title, rows, label }: { title: string; rows: ScSummary["product"]["versions"]; label: (s: string) => string }) {
  return (
    <Section title={title}>
      {rows.length === 0 ? (
        <p className="muted">No installs heard from recently.</p>
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>{title === "Versions" ? "Version" : "System"}</th>
                <th className="num">Instances</th>
                <th className="num">Servers</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.name}>
                  <td className="num">{label(r.name)}</td>
                  <td className="num">{r.instances}</td>
                  <td className="num">{r.servers}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Section>
  );
}

/** The grey line under an install's name. A signed-out reader gets no
 * person (null) and an agent's copy has none (""): either leaves no gap. */
export function nodeLine(n: ScNode, latest: string | null): string {
  return [
    n.person,
    `sc ${n.sc_version}${latest && n.sc_version !== latest ? ` (newest ${latest})` : ""}`,
    OS[n.os] ?? n.os,
    n.kind === "server" ? `${n.repos.length} repositor${n.repos.length === 1 ? "y" : "ies"}` : null,
    `heard from ${timeAgo(n.last_seen_at)}`,
  ]
    .filter(Boolean)
    .join(" · ");
}

function NodeList({ title, empty, nodes, slug, latest }: { title: string; empty: string; nodes: ScNode[]; slug: string; latest: string | null }) {
  return (
    <Section title={title}>
      {nodes.length === 0 ? (
        <p className="muted">{empty}</p>
      ) : (
        <ul className="rows plain-rows sc-nodes">
          {nodes.map((n) => (
            <li key={`${n.kind}-${n.id}`}>
              <span>
                <Link className="strong truncate" to={`/projects/${slug}/sourcecontrol/${n.kind}/${encodeURIComponent(n.id)}`}>
                  {n.name}
                </Link>
                <span className="cell-sub">{nodeLine(n, latest)}</span>
                {n.findings.length > 0 && <span className="cell-sub">{n.findings.map((f) => f.text).join(" · ")}</span>}
              </span>
              <LevelBadge level={n.level} />
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

export function aheadBehind(r: ScRepo): string {
  if (r.has_remote === false) return "No remote";
  if (r.ahead == null || r.behind == null) return "–";
  if (!r.ahead && !r.behind) return "In step";
  return [r.ahead && `${r.ahead} to push`, r.behind && `${r.behind} to pull`].filter(Boolean).join(", ");
}

export function ScNodePage({ slug }: { slug: string }) {
  const { kind = "", id = "" } = useParams();
  const q = useQuery<ScNodeDetail>(`/projects/${slug}/sourcecontrol/${kind}/${encodeURIComponent(id)}`);
  const back = (
    <Link to={`/projects/${slug}/sourcecontrol`} className="section-link">
      All installs
    </Link>
  );
  if (q.error?.status === 404) {
    return (
      <Empty icon={GitBranch} title="Install not found">
        It hasn't reported to this project. {back}
      </Empty>
    );
  }
  if (q.error) return <ErrorNote>{q.error.message}</ErrorNote>;
  if (!q.data) return <Skeleton rows={5} />;
  const n = q.data;
  const free = freePct(n.disk);
  const sizes = [...n.history].reverse().map((h) => h.store_bytes);
  return (
    <div className="stack-lg">
      <Section title={n.kind === "server" ? `Server: ${n.name}` : `Instance: ${n.name}`} action={back}>
        <div className="health-summary">
          <div className="health-head">
            <LevelBadge level={n.level} />
            <p className="health-head-text">
              {n.findings.length ? n.findings.map((f) => f.text).join(" ") : "Nothing found in the last snapshot."}
            </p>
          </div>
          <div className="stat-row">
            <div className="stat">
              <span className="stat-label">Version</span>
              <span className="stat-value num">sc {n.sc_version}</span>
              {n.latest_version && n.sc_version !== n.latest_version && <span className="cell-sub">newest in use is {n.latest_version}</span>}
            </div>
            <div className="stat">
              <span className="stat-label">System</span>
              <span className="stat-value">{OS[n.os] ?? n.os}</span>
              {n.person && <span className="cell-sub">{n.person}</span>}
            </div>
            <div className="stat">
              <span className="stat-label">Disk free</span>
              <span className="stat-value num">{n.disk ? fmtBytes(n.disk.free_bytes) : "–"}</span>
              {free != null && <span className="cell-sub">{Math.round(free)}% of {fmtBytes(n.disk!.total_bytes)}</span>}
            </div>
            <div className="stat">
              <span className="stat-label">Last heard from</span>
              <span className="stat-value">{timeAgo(n.last_seen_at)}</span>
              <span className="cell-sub">first {timeAgo(n.first_seen_at)}</span>
            </div>
          </div>
        </div>
      </Section>
      <Section title={n.kind === "server" ? "Hosted repositories" : "Repository"}>
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                {n.kind === "server" && <th>Name</th>}
                <th className="num">Commits</th>
                <th className="num hide-sm">Branches</th>
                <th className="num">Store</th>
                <th>Damage check</th>
                <th>Journal</th>
                <th className="num">Leaks</th>
                {n.kind === "instance" && <th className="num">Changed files</th>}
                {n.kind === "instance" && <th>Remote</th>}
                <th className="num hide-sm">Locks</th>
              </tr>
            </thead>
            <tbody>
              {n.repos.map((r, i) => (
                <tr key={r.name || i}>
                  {n.kind === "server" && <td className="strong">{r.name}</td>}
                  <td className="num">
                    {r.commits}
                    {r.last_commit_at && <div className="cell-sub">newest {timeAgo(r.last_commit_at)}</div>}
                  </td>
                  <td className="num hide-sm">{r.branches}</td>
                  <td className="num">{fmtBytes(r.store_bytes)}</td>
                  <td>
                    <CheckCell state={r.fsck} what="The damage check" />
                  </td>
                  <td>
                    <CheckCell state={r.journal} what="The journal check" />
                  </td>
                  <td className={`num ${r.leaks ? "text-bad strong" : ""}`}>{r.leaks ?? "–"}</td>
                  {n.kind === "instance" && (
                    <td className="num">
                      {r.changed_files ?? "–"}
                      {r.merging && <div className="cell-sub text-warn">merge open</div>}
                    </td>
                  )}
                  {n.kind === "instance" && <td>{aheadBehind(r)}</td>}
                  <td className="num hide-sm">{r.locks ?? "–"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Section>
      {n.service && (
        <Section title="Network service">
          <ul className="rows plain-rows">
            {n.service.requests != null && (
              <li>
                <span>Requests</span>
                <span className="num">
                  {n.service.requests}, {n.service.errors ?? 0} failed
                </span>
              </li>
            )}
            {n.service.clients != null && (
              <li>
                <span>Clients</span>
                <span className="num">{n.service.clients}</span>
              </li>
            )}
            {n.service.p95_ms != null && (
              <li>
                <span>Slowest 5% of requests</span>
                <span className="num">over {n.service.p95_ms} ms</span>
              </li>
            )}
            {n.service.tls_expires_at && (
              <li>
                <span>Certificate expires</span>
                <span>{new Date(n.service.tls_expires_at).toLocaleDateString()}</span>
              </li>
            )}
            {n.service.last_backup_at && (
              <li>
                <span>Last backup</span>
                <span>{timeAgo(n.service.last_backup_at)}</span>
              </li>
            )}
          </ul>
        </Section>
      )}
      {n.not_measured.length > 0 && (
        <Section title="Not measured">
          <ul className="rows plain-rows">
            {n.not_measured.map((m) => (
              <li key={m}>
                <span className="muted">{m}</span>
              </li>
            ))}
          </ul>
        </Section>
      )}
      <Section title="History" action={<MiniTrend values={sizes} label="Store size over time" width={140} lowerIsBetter />}>
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Received</th>
                <th className="num">Version</th>
                <th className="num">Commits</th>
                <th className="num">Store</th>
                {n.kind === "instance" && <th className="num hide-sm">Changed</th>}
                {n.kind === "instance" && <th className="num hide-sm">To push / pull</th>}
                <th className="num hide-sm">Disk free</th>
              </tr>
            </thead>
            <tbody>
              {n.history.slice(0, 30).map((h, i) => (
                <tr key={`${h.received_at}-${i}`}>
                  <td>{timeAgo(h.received_at)}</td>
                  <td className="num">{h.sc_version}</td>
                  <td className="num">{h.commits}</td>
                  <td className="num">{fmtBytes(h.store_bytes)}</td>
                  {n.kind === "instance" && <td className="num hide-sm">{h.changed_files}</td>}
                  {n.kind === "instance" && (
                    <td className="num hide-sm">{h.ahead == null || h.behind == null ? "–" : `${h.ahead} / ${h.behind}`}</td>
                  )}
                  <td className="num hide-sm">{fmtBytes(h.disk_free_bytes)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {n.history.length > 30 && <p className="cell-sub">Newest 30 of {n.history.length} kept.</p>}
      </Section>
    </div>
  );
}
