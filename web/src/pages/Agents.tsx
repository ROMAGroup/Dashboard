import { useMemo, useState } from "react";
import { Bot } from "lucide-react";
import { useQuery } from "../api";
import { timeAgo } from "../lib/dates";
import type { Tone } from "../lib/kinds";
import type { AgentGroup, AgentPr, AgentScoresResponse } from "../types";
import { PageHeader, Section } from "../components/Page";
import { Badge, Empty, ErrorNote, Skeleton } from "../components/ui";
import { Segmented } from "../components/inputs";

/** Under this many merged PRs a rate is shown but not worth ranking. */
const FEW = 10;

const AGENT: Record<string, string> = {
  "claude-code": "Claude Code",
  codex: "Codex",
  gemini: "Gemini CLI",
  copilot: "Copilot",
  human: "People",
};
export const agentName = (a: string) => AGENT[a] ?? a;

const pct = (v: number | null | undefined) => (v == null ? "–" : `${Math.round(v * 100)}%`);

export function fmtHours(h: number | null | undefined): string {
  if (h == null) return "–";
  if (h < 1) return `${Math.max(1, Math.round(h * 60))} min`;
  if (h < 48) return `${Math.round(h * 10) / 10} h`;
  return `${Math.round(h / 24)} days`;
}

/** What happened to a PR, in words first; the tone only repeats it. */
export function prResult(p: AgentPr): { label: string; tone: Tone } {
  if (p.state === "open") return { label: "Open", tone: "neutral" };
  if (p.state === "closed") return { label: "Closed unmerged", tone: "muted" };
  if (p.reverted_by) return { label: "Reverted", tone: "bad" };
  if (p.ci === "failure" || p.ci === "pending") return { label: "Merged with red CI", tone: "bad" };
  if (p.fixups.length) return { label: "Fixed later", tone: "warn" };
  return { label: "Held up", tone: "good" };
}

type Filter = "all" | "trouble" | "open";

export function Agents() {
  const { data, loading, error } = useQuery<AgentScoresResponse>("/agents");
  const board = data?.scoreboard;
  const [filter, setFilter] = useState<Filter>("all");
  const prs = useMemo(() => {
    const all = board?.prs ?? [];
    if (filter === "trouble") return all.filter((p) => p.state === "merged" && !p.held_up);
    if (filter === "open") return all.filter((p) => p.state !== "merged");
    return all;
  }, [board, filter]);
  const trouble = board?.prs.filter((p) => p.state === "merged" && !p.held_up).length ?? 0;

  return (
    <div className="page">
      <PageHeader
        title="Agents"
        lead={
          board && data?.received_at
            ? `How AI agents' pull requests held up in ${board.repos.length} ${board.repos.length === 1 ? "repository" : "repositories"} over the last ${board.window_days} days. Updated ${timeAgo(data.received_at)}.`
            : "How AI agents' pull requests hold up: merged, kept, reverted or fixed later, and what they cost in CI."
        }
      />
      <ErrorNote>{error?.message}</ErrorNote>
      {loading && !data ? (
        <Skeleton rows={5} />
      ) : !board ? (
        <Empty icon={Bot} title="No scores yet">
          {data?.configured
            ? "AgentEvals sends a new scoreboard once a day. The first one shows up here after its next daily run."
            : "An admin turns this on by setting AGENT_SCORES_REPOSITORY on the server and DASHBOARD_URL in AgentEvals. The Help page explains how."}
        </Empty>
      ) : (
        <>
          <Section title="By agent and model">
            <GroupTable groups={board.groups} settleDays={board.settle_days} />
            <p className="cell-sub agents-note">
              A pull request held up if it merged with passing checks and wasn't reverted or fixed by a later one.
              Settled means merged at least {board.settle_days} days ago; those rates are the ones to trust. Under{" "}
              {FEW} merged, a rate is too uncertain to compare.
            </p>
          </Section>
          <Section
            title="Pull requests"
            action={
              <Segmented<Filter>
                label="Show"
                value={filter}
                onChange={setFilter}
                options={[
                  { value: "all", label: `All ${board.prs.length}` },
                  { value: "trouble", label: `Didn't hold up ${trouble}` },
                  { value: "open", label: "Not merged" },
                ]}
              />
            }
          >
            {prs.length === 0 ? (
              <Empty icon={Bot} title={filter === "trouble" ? "Every merged pull request held up" : "Nothing here"} />
            ) : (
              <PrTable prs={prs.slice(0, 200)} />
            )}
            {prs.length > 200 && <p className="cell-sub agents-note">Showing the newest 200 of {prs.length}.</p>}
          </Section>
          {board.not_measured.length > 0 && (
            <Section title="Not measured">
              <ul className="agents-gaps">
                {board.not_measured.map((n) => (
                  <li key={n}>{n}</li>
                ))}
              </ul>
              {board.skipped_repos.length > 0 && (
                <p className="cell-sub">Not public, so not read: {board.skipped_repos.join(", ")}.</p>
              )}
            </Section>
          )}
        </>
      )}
    </div>
  );
}

function GroupTable({ groups, settleDays }: { groups: AgentGroup[]; settleDays: number }) {
  const sorted = [...groups].sort((a, b) => b.merged - a.merged || a.agent.localeCompare(b.agent));
  return (
    <div className="table-wrap">
      <table className="table agents-table">
        <thead>
          <tr>
            <th>Agent</th>
            <th className="num">Merged</th>
            <th className="num">Held up</th>
            <th className="num hide-sm" title={`Merged ${settleDays}+ days ago`}>
              Settled
            </th>
            <th className="num hide-sm">Reverted</th>
            <th className="num hide-sm">Fixed later</th>
            <th className="num hide-md">Green first try</th>
            <th className="num hide-md">Open to merge</th>
            <th className="num hide-md">CI per merge</th>
          </tr>
        </thead>
        <tbody>
          {sorted.map((g) => (
            <tr key={`${g.agent}/${g.model ?? ""}`}>
              <td>
                <span className="strong">{agentName(g.agent)}</span>
                <div className="cell-sub">{g.model || (g.agent === "human" ? "No agent markers" : "Model not named")}</div>
              </td>
              <td className="num">
                {g.merged}
                <div className="cell-sub">of {g.prs}</div>
              </td>
              <td className="num">
                <span className="strong">{pct(g.held_up_rate)}</span>
                <div className="cell-sub">{g.merged < FEW ? "Too few to rank" : `${g.held_up} PRs`}</div>
              </td>
              <td className="num hide-sm">
                {pct(g.held_up_rate_settled)}
                <div className="cell-sub">of {g.settled}</div>
              </td>
              <td className="num hide-sm">{g.reverted}</td>
              <td className="num hide-sm">{g.fixed_up}</td>
              <td className="num hide-md">{pct(g.green_first_try_rate)}</td>
              <td className="num hide-md">{fmtHours(g.median_hours_to_merge)}</td>
              <td className="num hide-md">{g.ci_minutes_per_merged == null ? "–" : `${g.ci_minutes_per_merged} min`}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function PrTable({ prs }: { prs: AgentPr[] }) {
  return (
    <div className="table-wrap">
      <table className="table agents-prs">
        <thead>
          <tr>
            <th>Pull request</th>
            <th>Result</th>
            <th className="hide-sm">Agent</th>
            <th className="num hide-md">Checks</th>
            <th className="num hide-md">Size</th>
          </tr>
        </thead>
        <tbody>
          {prs.map((p) => {
            const r = prResult(p);
            const name = `${p.repo.split("/").pop()} #${p.number}`;
            return (
              <tr key={`${p.repo}#${p.number}`}>
                <td className="agents-pr-title">
                  {p.url ? (
                    <a href={p.url} target="_blank" rel="noreferrer noopener" className="link-btn strong" title="Open on GitHub">
                      {p.title}
                    </a>
                  ) : (
                    <span className="strong">{p.title}</span>
                  )}
                  <div className="cell-sub">
                    {name} · {timeAgo(p.created_at)}
                  </div>
                </td>
                <td>
                  <Badge tone={r.tone}>{r.label}</Badge>
                  <div className="cell-sub">
                    {p.reverted_by
                      ? `by ${p.reverted_by.slice(0, 7)}`
                      : p.fixups.length
                        ? `by ${p.fixups.map((n) => `#${n}`).join(", ")}`
                        : p.state === "merged"
                          ? p.settled
                            ? `merged in ${fmtHours(p.hours_to_merge)}`
                            : `merged in ${fmtHours(p.hours_to_merge)}, not settled`
                          : ""}
                  </div>
                </td>
                <td className="hide-sm">
                  {agentName(p.agent)}
                  <div className="cell-sub">{p.model || "–"}</div>
                </td>
                <td className="num hide-md">
                  {p.ci === "none" ? "No CI" : p.ci_red_runs === 0 ? "Green first try" : `${p.ci_red_runs} red ${p.ci_red_runs === 1 ? "run" : "runs"}`}
                  <div className="cell-sub">{p.ci_minutes} min</div>
                </td>
                <td className="num hide-md">
                  {p.additions == null ? "–" : `+${p.additions} −${p.deletions ?? 0}`}
                  <div className="cell-sub">
                    {p.changed_files == null ? "–" : `${p.changed_files} ${p.changed_files === 1 ? "file" : "files"}`}
                  </div>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
