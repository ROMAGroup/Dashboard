import { Link, useNavigate, useParams } from "react-router-dom";
import { Info, Plus, Settings2 } from "lucide-react";
import { useQuery } from "../api";
import { useApp } from "../context";
import { fmt } from "../lib/dates";
import type { Entry, FieldDef, InfoType } from "../types";
import { fmtNum } from "../components/EntryPanel";
import { PageHeader } from "../components/Page";
import { Button, Empty, LeftOut, Skeleton } from "../components/ui";

function cell(f: FieldDef, v: unknown, userName: (id: number) => string): React.ReactNode {
  if (v === undefined || v === null || v === "") return <span className="muted">–</span>;
  switch (f.type) {
    case "checkbox":
      return v ? "Yes" : "No";
    case "person":
      return userName(Number(v));
    case "date":
      return fmt.short(new Date(`${v}T00:00`));
    case "number":
      return <span className="num">{fmtNum(Number(v))}</span>;
    case "url":
      return /^(https?:|mailto:)/i.test(String(v)) ? (
        <a href={String(v)} target="_blank" rel="noopener noreferrer" onClick={(e) => e.stopPropagation()}>
          {String(v).replace(/^https?:\/\//, "").slice(0, 32)}
        </a>
      ) : (
        String(v)
      );
    case "longtext":
      return <span className="truncate-2">{String(v)}</span>;
    default:
      return String(v);
  }
}

export function InfoPage() {
  const { typeId } = useParams();
  const navigate = useNavigate();
  const { withLens, openNew, openEntry, can, userName, lens } = useApp();
  const types = useQuery<InfoType[]>("/info-types");
  const list = types.data ?? [];
  const current = list.find((t) => String(t.id) === typeId) ?? list[0];
  const { data, loading, leftOut } = useQuery<Entry[]>(current ? withLens(`/entries?kind=info&info_type=${current.id}&sort=title`) : null);

  if (types.loading && !types.data) return <div className="page"><Skeleton rows={6} /></div>;

  if (list.length === 0)
    return (
      <div className="page narrow">
        <PageHeader title="Info" lead="Structured info the studio keeps: tools and licences, contacts, references. Each kind of info has its own fields." />
        <Empty
          icon={Info}
          title="No info types yet"
          action={can("info_types.manage") ? <Button size="sm" onClick={() => navigate("/settings/info-types")}>Create an info type</Button> : undefined}
        >
          {can("info_types.manage") ? "Decide what you want to keep track of, and which fields each one has." : "Someone who manages info types can set them up in Settings."}
        </Empty>
      </div>
    );

  const cols = current.fields.slice(0, 5);
  return (
    <div className="page">
      <PageHeader
        title="Info"
        lead={current.description || "Structured info the studio keeps."}
        actions={
          <>
            {can("info_types.manage") && (
              <Button variant="ghost" icon={Settings2} onClick={() => navigate(`/settings/info-types?edit=${current.id}`)}>
                Edit fields
              </Button>
            )}
            {can("entries.create") && (
              <Button variant="primary" icon={Plus} onClick={() => openNew("info", { info_type: String(current.id), ...(lens ? { team_id: String(lens) } : {}) })}>
                Add to {current.name}
              </Button>
            )}
          </>
        }
      />
      <nav className="tabs" aria-label="Info types">
        {list.map((t) => (
          <Link key={t.id} to={`/info/${t.id}`} className={`tab ${t.id === current.id ? "is-on" : ""}`} aria-current={t.id === current.id ? "page" : undefined}>
            {t.name}
            <span className="count">{t.entry_count}</span>
          </Link>
        ))}
      </nav>
      <LeftOut when={leftOut} />
      {loading && !data ? (
        <Skeleton rows={5} />
      ) : (data ?? []).length === 0 ? (
        <Empty icon={Info} title={`Nothing in ${current.name} yet`} />
      ) : (
        <div className="table-wrap">
          <table className="table info-table">
            <thead>
              <tr>
                <th>Name</th>
                {cols.map((f) => (
                  <th key={f.key} className={f.type === "number" ? "num" : ""}>
                    {f.label}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {(data ?? []).map((e) => (
                <tr key={e.id} className="is-clickable" onClick={() => openEntry(e.id)}>
                  <td>
                    <button className="link-btn strong" onClick={(ev) => { ev.stopPropagation(); openEntry(e.id); }}>
                      {e.title}
                    </button>
                  </td>
                  {cols.map((f) => (
                    <td key={f.key} className={f.type === "number" ? "num" : ""}>
                      {cell(f, e.data.values?.[f.key], userName)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
