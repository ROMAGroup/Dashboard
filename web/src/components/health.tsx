import { useState } from "react";
import { AlertTriangle, Check, CircleSlash, Clock, Copy, Info, X, type LucideIcon } from "lucide-react";
import type { CheckState, HealthDay, HealthReason, HealthStatus, TestCounts } from "../types";
import type { Tone } from "../lib/kinds";
import { Badge, toast } from "./ui";

export const HEALTH: Record<HealthStatus, { label: string; tone: Tone; icon: LucideIcon; meaning: string }> = {
  passing: { label: "Passing", tone: "good", icon: Check, meaning: "Every required check passed." },
  failing: { label: "Failing", tone: "bad", icon: X, meaning: "A required check failed or is missing." },
  unstable: { label: "Unstable", tone: "warn", icon: AlertTriangle, meaning: "Works, but something is flaky, optional checks fail, or a soft rule broke." },
  stale: { label: "Stale", tone: "muted", icon: Clock, meaning: "No recent results; the last ones may not reflect the code now." },
  pending: { label: "Pending", tone: "neutral", icon: Clock, meaning: "Waiting for checks to report on the newest commit." },
  unknown: { label: "No data", tone: "muted", icon: CircleSlash, meaning: "No reports yet." },
};

const CHECK: Record<CheckState, { label: string; tone: Tone }> = {
  passing: { label: "Passed", tone: "good" },
  unstable: { label: "Unstable", tone: "warn" },
  failing: { label: "Failed", tone: "bad" },
  pending: { label: "Waiting", tone: "neutral" },
  missing: { label: "Missing", tone: "bad" },
};

export function HealthBadge({ status, under }: { status: HealthStatus; under?: HealthStatus }) {
  const s = HEALTH[status];
  const Icon = s.icon;
  return (
    <span className="health-badge" title={s.meaning}>
      <Badge tone={s.tone}>
        <Icon size={12} aria-hidden strokeWidth={2.5} />
        {s.label}
      </Badge>
      {under && under !== status && <span className="health-under">last result {HEALTH[under].label.toLowerCase()}</span>}
    </span>
  );
}

export function CheckBadge({ state }: { state: CheckState }) {
  const s = CHECK[state];
  return <Badge tone={s.tone}>{s.label}</Badge>;
}

/** One cell per day, coloured by the worst status that day. */
export function DayStrip({ days, label }: { days: HealthDay[]; label: string }) {
  const bad = days.filter((d) => d.status === "failing").length;
  return (
    <div className="day-strip" role="img" aria-label={`${label}: ${bad} of ${days.length} days had a failure`}>
      {days.map((d) => (
        <span key={d.date} className={`day-cell is-${d.status}`} title={`${d.date}: ${HEALTH[d.status].label.toLowerCase()}`} />
      ))}
    </div>
  );
}

export function sha7(sha: string | null | undefined) {
  return (sha ?? "").slice(0, 7);
}

export function fmtDuration(ms: number | null | undefined): string {
  if (ms == null) return "–";
  const s = Math.round(ms / 1000);
  if (s >= 3600) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
  if (s >= 60) return `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
  return `${s}s`;
}

export function fmtPct(v: number | null | undefined): string {
  if (v == null) return "–";
  return `${Math.round(v * 10) / 10}%`;
}

export function TestsCell({ t }: { t: TestCounts }) {
  if (!t.total) return <span className="muted">–</span>;
  return (
    <span className="num">
      {t.passed}
      <span className="muted">/{t.total}</span>
      {t.failed > 0 && <span className="text-bad"> · {t.failed} failed</span>}
      {t.flaky > 0 && <span className="text-warn"> · {t.flaky} flaky</span>}
    </span>
  );
}

const REASON_ICON: Record<HealthReason["effect"], LucideIcon> = { fail: X, unstable: AlertTriangle, info: Info };

export function Reasons({ reasons, limit }: { reasons: HealthReason[]; limit?: number }) {
  const list = limit ? reasons.slice(0, limit) : reasons;
  if (!list.length) return null;
  return (
    <ul className="reasons">
      {list.map((r, i) => {
        const Icon = REASON_ICON[r.effect];
        return (
          <li key={i} className={`reason is-${r.effect}`}>
            <Icon size={14} aria-hidden strokeWidth={2.25} />
            <span>{r.message}</span>
          </li>
        );
      })}
    </ul>
  );
}

export function CopyField({ value, label }: { value: string; label: string }) {
  const [done, setDone] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setDone(true);
      setTimeout(() => setDone(false), 1500);
    } catch {
      toast("Couldn't copy. Select the text and copy it instead.", "bad");
    }
  };
  return (
    <div className="copy-field">
      <code aria-label={label}>{value}</code>
      <button type="button" className="icon-btn" onClick={copy} aria-label={`Copy ${label}`} title="Copy">
        {done ? <Check size={15} aria-hidden /> : <Copy size={15} aria-hidden />}
      </button>
    </div>
  );
}

/** Line chart of numbers over commits, oldest first. */
export function MiniTrend({ values, label, width = 160, height = 34, lowerIsBetter = true }: { values: number[]; label: string; width?: number; height?: number; lowerIsBetter?: boolean }) {
  if (values.length < 2) return <div className="trend-empty">Not enough runs yet</div>;
  const min = Math.min(...values);
  const max = Math.max(...values);
  const span = max - min || 1;
  const pad = 3;
  const x = (i: number) => pad + (i / (values.length - 1)) * (width - pad * 2);
  const y = (v: number) => pad + (1 - (v - min) / span) * (height - pad * 2);
  const path = values.map((v, i) => `${i ? "L" : "M"}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
  const last = values[values.length - 1];
  const first = values[0];
  const worse = lowerIsBetter ? last > first * 1.1 : last < first * 0.9;
  return (
    <svg className={`trend ${worse ? "is-warn" : ""}`} width={width} height={height} viewBox={`0 0 ${width} ${height}`} role="img" aria-label={label}>
      <path className="trend-line" d={path} />
      <circle className="trend-dot" cx={x(values.length - 1)} cy={y(last)} r={3} />
    </svg>
  );
}
