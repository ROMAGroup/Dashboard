import { useSearchParams } from "react-router-dom";
import { Search as SearchIcon } from "lucide-react";
import { useQuery } from "../api";
import type { Entry } from "../types";
import { EntryRow } from "../components/EntryRow";
import { PageHeader } from "../components/Page";
import { Empty, LeftOut, Skeleton } from "../components/ui";

export function Search() {
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const tag = params.get("tag") ?? "";
  const qs = new URLSearchParams();
  if (q) qs.set("q", q);
  if (tag) qs.set("tag", tag);
  const { data, loading, leftOut } = useQuery<Entry[]>(q || tag ? `/entries?${qs}&limit=200` : null);
  return (
    <div className="page narrow">
      <PageHeader title={tag ? `#${tag}` : "Search"} lead={tag ? "Everything with this tag." : undefined} />
      {!tag && (
        <input
          type="search"
          className="toolbar-search wide"
          aria-label="Search"
          placeholder="Search titles and text"
          defaultValue={q}
          autoFocus
          onKeyDown={(e) => {
            if (e.key === "Enter")
              setParams((p) => {
                p.set("q", (e.target as HTMLInputElement).value);
                return p;
              });
          }}
        />
      )}
      <LeftOut when={leftOut} />
      {loading && (q || tag) && !data ? (
        <Skeleton rows={5} />
      ) : (data ?? []).length === 0 ? (
        q || tag ? <Empty icon={SearchIcon} title="Nothing found" /> : null
      ) : (
        <div className="rows">
          {(data ?? []).map((e) => (
            <EntryRow key={e.id} e={e} />
          ))}
        </div>
      )}
    </div>
  );
}
