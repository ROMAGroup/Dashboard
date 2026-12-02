import { useState } from "react";
import { Plus, Target } from "lucide-react";
import { useQuery } from "../api";
import { useApp } from "../context";
import type { Entry } from "../types";
import { EntryRow } from "../components/EntryRow";
import { Segmented } from "../components/inputs";
import { PageHeader, Section } from "../components/Page";
import { Button, Empty, Skeleton } from "../components/ui";

const GROUPS: { status: string[]; title: string }[] = [
  { status: ["off_track", "at_risk"], title: "Needs attention" },
  { status: ["on_track"], title: "On track" },
  { status: ["not_started"], title: "Not started" },
  { status: ["done"], title: "Done" },
];

export function Goals() {
  const { withLens, openNew, can, lens } = useApp();
  const [show, setShow] = useState<"active" | "all">("active");
  const { data, loading } = useQuery<Entry[]>(withLens("/entries?kind=goal&sort=date"));
  const goals = data ?? [];
  const ids = new Set(goals.map((g) => g.id));
  // Children are listed under their parent when the parent is in view.
  const top = goals.filter((g) => !g.parent_id || !ids.has(g.parent_id));
  const kids = (id: number) => goals.filter((g) => g.parent_id === id);

  const render = (g: Entry, depth = 0): React.ReactNode => (
    <div key={g.id} className="goal-tree" style={{ ["--depth" as string]: depth }}>
      <EntryRow e={g} showKind={false} />
      {kids(g.id).map((k) => render(k, depth + 1))}
    </div>
  );

  return (
    <div className="page narrow">
      <PageHeader
        title="Goals"
        lead="What the studio is working towards. Key results move the progress bar."
        actions={
          <>
            <Segmented
              label="Show"
              value={show}
              onChange={setShow}
              options={[
                { value: "active", label: "Active" },
                { value: "all", label: "Include done" },
              ]}
            />
            {can("entries.create") && (
              <Button variant="primary" icon={Plus} onClick={() => openNew("goal", lens ? { team_id: String(lens) } : {})}>
                New goal
              </Button>
            )}
          </>
        }
      />
      {loading && !data ? (
        <Skeleton rows={6} />
      ) : goals.length === 0 ? (
        <Empty icon={Target} title="No goals yet" action={can("entries.create") && <Button size="sm" onClick={() => openNew("goal")}>Set the first goal</Button>}>
          A good goal says what done looks like and has two to five key results.
        </Empty>
      ) : (
        GROUPS.filter((g) => show === "all" || !g.status.includes("done")).map((grp) => {
          const items = top.filter((g) => grp.status.includes(g.status));
          if (!items.length) return null;
          return (
            <Section key={grp.title} title={`${grp.title} · ${items.length}`}>
              <div className="rows">{items.map((g) => render(g))}</div>
            </Section>
          );
        })
      )}
    </div>
  );
}
