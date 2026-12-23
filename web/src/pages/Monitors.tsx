import { useState, type FormEvent } from "react";
import { CircleGauge, Plus } from "lucide-react";
import { api, useMutation, useQuery } from "../api";
import { useApp } from "../context";
import { timeAgo } from "../lib/dates";
import type { Entry } from "../types";
import { Delta, fmtNum } from "../components/EntryPanel";
import { PageHeader } from "../components/Page";
import { Button, Empty, LeftOut, Skeleton, StatusBadge, toast, TrendChart } from "../components/ui";

export function Monitors() {
  const { withLens, openNew, can, lens } = useApp();
  const { data, loading, leftOut } = useQuery<Entry[]>(withLens("/entries?kind=monitor&sort=title"));
  const items = data ?? [];
  return (
    <div className="page">
      <PageHeader
        title="Monitors"
        lead="Numbers the studio watches. Log a reading whenever you check one."
        actions={
          can("entries.create") && (
            <Button variant="primary" icon={Plus} onClick={() => openNew("monitor", lens ? { team_id: String(lens) } : {})}>
              New monitor
            </Button>
          )
        }
      />
      <LeftOut when={leftOut} />
      {loading && !data ? (
        <Skeleton rows={5} />
      ) : items.length === 0 ? (
        <Empty icon={CircleGauge} title="Nothing monitored yet" action={can("entries.create") && <Button size="sm" onClick={() => openNew("monitor")}>Add a monitor</Button>}>
          Community size, wishlists, build size, frame time: anything you check more than once.
        </Empty>
      ) : (
        <table className="table monitors-table">
          <thead>
            <tr>
              <th>Monitor</th>
              <th className="num">Latest</th>
              <th className="hide-sm">Trend</th>
              <th className="hide-sm">Status</th>
              {can("readings.log") && <th>Log a reading</th>}
            </tr>
          </thead>
          <tbody>
            {items.map((m) => (
              <MonitorRow key={m.id} m={m} canLog={can("readings.log")} />
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

function MonitorRow({ m, canLog }: { m: Entry; canLog: boolean }) {
  const { openEntry } = useApp();
  const [value, setValue] = useState("");
  const { run, busy, error } = useMutation();
  const last = m.readings[m.readings.length - 1];
  const prev = m.readings[m.readings.length - 2];
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const n = Number(value);
    if (!value.trim() || !Number.isFinite(n)) return;
    if (await run(() => api.post(`/entries/${m.id}/readings`, { value: n }))) {
      setValue("");
      toast(`Logged ${fmtNum(n)}${m.data.unit ? ` ${m.data.unit}` : ""}`);
    }
  };
  return (
    <tr className={m.status === "warn" ? "is-warn" : ""}>
      <td>
        <button className="link-btn strong" onClick={() => openEntry(m.id)}>
          {m.title}
        </button>
        <div className="cell-sub">
          {m.data.target != null && <>Target {fmtNum(m.data.target)} · </>}
          {last ? `logged ${timeAgo(last.at)}` : "no readings yet"}
        </div>
      </td>
      <td className="num">
        <span className="strong">{last ? fmtNum(last.value) : "–"}</span>
        {m.data.unit && <span className="unit"> {m.data.unit}</span>}
        {last && prev && (
          <div className="cell-sub">
            <Delta now={last.value} before={prev.value} />
          </div>
        )}
      </td>
      <td className="hide-sm">
        <TrendChart readings={m.readings} target={m.data.target} warnAbove={m.data.warn_above} warnBelow={m.data.warn_below} width={140} height={34} label={`${m.title} trend`} />
      </td>
      <td className="hide-sm">
        <StatusBadge status={m.status} />
      </td>
      {canLog && (
        <td>
          <form className="inline-log" onSubmit={submit}>
            <input inputMode="decimal" aria-label={`New reading for ${m.title}`} placeholder={m.data.unit || "Value"} value={value} onChange={(e) => setValue(e.target.value)} />
            <Button size="sm" type="submit" busy={busy} disabled={!value.trim()}>
              Log
            </Button>
          </form>
          {error && <p className="field-error">{error}</p>}
        </td>
      )}
    </tr>
  );
}
