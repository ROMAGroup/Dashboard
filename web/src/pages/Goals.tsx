import { useState } from "react";
import { Plus, Target } from "lucide-react";
import { useQuery } from "../api";
import { useApp } from "../context";
import type { Entry } from "../types";
import { EntryRow } from "../components/EntryRow";
import { Segmented } from "../components/inputs";
import { PageHeader, Section } from "../components/Page";
import { Button, Empty, LeftOut, Skeleton } from "../components/ui";

const GROUPS: { status: string[]; title: string }[] = [
  { status: ["off_track", "at_risk"], title: "Needs attention" },
  { status: ["on_track"], title: "On track" },
  { status: ["not_started"], title: "Not started" },
  { status: ["done"], title: "Done" },
];

export type GoalNode = { goal: Entry; kids: GoalNode[] };

/** Goals as they are listed: under their parent, or on their own when the
 *  parent isn't shown (a filter, or a done goal that is left out). Every goal
 *  has one place, also when two are each other's parent. */
export function goalTree(goals: Entry[], withDone: boolean): GoalNode[] {
  const order = new Map(goals.map((g, i) => [g.id, i]));
  const placed = new Set<number>();
  const kids = (id: number) => goals.filter((g) => g.parent_id === id && !placed.has(g.id));
  const roots: GoalNode[] = [];
  const place = (goal: Entry): GoalNode => {
    placed.add(goal.id);
    return { goal, kids: kids(goal.id).map(place) };
  };
  const start = (goal: Entry) => {
    if (placed.has(goal.id)) return;
    if (withDone || goal.status !== "done") {
      roots.push(place(goal));
      return;
    }
    placed.add(goal.id);
    kids(goal.id).forEach(start);
  };
  goals.filter((g) => !g.parent_id || !order.has(g.parent_id)).forEach(start);
  goals.forEach(start); // what is left goes round in circles
  return roots.sort((a, b) => order.get(a.goal.id)! - order.get(b.goal.id)!);
}

export function Goals() {
  const { withLens, openNew, can, lens } = useApp();
  const [show, setShow] = useState<"active" | "all">("active");
  const { data, loading, leftOut } = useQuery<Entry[]>(withLens("/entries?kind=goal&sort=date"));
  const goals = data ?? [];
  const top = goalTree(goals, show === "all");

  const render = (n: GoalNode, depth = 0): React.ReactNode => (
    <div key={n.goal.id} className="goal-tree" style={{ ["--depth" as string]: depth }}>
      <EntryRow e={n.goal} showKind={false} />
      {n.kids.map((k) => render(k, depth + 1))}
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
      <LeftOut when={leftOut} />
      {loading && !data ? (
        <Skeleton rows={6} />
      ) : goals.length === 0 ? (
        <Empty icon={Target} title="No goals yet" action={can("entries.create") && <Button size="sm" onClick={() => openNew("goal")}>Set the first goal</Button>}>
          A good goal says what done looks like and has two to five key results.
        </Empty>
      ) : (
        GROUPS.filter((g) => show === "all" || !g.status.includes("done")).map((grp) => {
          const items = top.filter((n) => grp.status.includes(n.goal.status));
          if (!items.length) return null;
          return (
            <Section key={grp.title} title={`${grp.title} · ${items.length}`}>
              <div className="rows">{items.map((n) => render(n))}</div>
            </Section>
          );
        })
      )}
    </div>
  );
}
