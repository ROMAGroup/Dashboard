import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { type GoalNode, goalTree } from "./Goals";

const goal = (id: number, parent_id: number | null = null, status = "on_track") => ({ id, parent_id, status }) as Entry;
/** 1(2 3) for goal 1 with 2 and 3 under it. */
const text = (nodes: GoalNode[]): string => nodes.map((n) => n.goal.id + (n.kids.length ? `(${text(n.kids)})` : "")).join(" ");
const tree = (goals: Entry[], withDone = false) => text(goalTree(goals, withDone));

describe("where a goal is listed", () => {
  it("puts it under its parent, in the order given", () => {
    expect(tree([goal(3, 1), goal(1), goal(2), goal(4, 3), goal(5, 1)])).toBe("1(3(4) 5) 2");
  });
  it("keeps it when its parent is filtered out or done", () => {
    expect(tree([goal(2, 99), goal(3)])).toBe("2 3");
    const done = [goal(1, null, "done"), goal(2, 1, "off_track"), goal(3, 1, "done"), goal(4, 3), goal(5, 4)];
    expect(tree(done)).toBe("2 4(5)");
    expect(tree(done, true)).toBe("1(2 3(4(5)))");
  });
  it("goes by who is above whom, not by who comes first", () => {
    expect(tree([goal(3, 2), goal(2, 99)])).toBe("2(3)");
    expect(tree([goal(5, 4), goal(4, 1), goal(1, null, "done")])).toBe("4(5)");
  });
  it("shows a done goal under one that isn't", () => {
    expect(tree([goal(1), goal(2, 1, "done")])).toBe("1(2)");
  });
  it("lists each once when they go round in circles", () => {
    expect(tree([goal(1, 2), goal(2, 1), goal(3, 2), goal(4)])).toBe("1(2(3)) 4");
    expect(tree([goal(1, 1)])).toBe("1");
    expect(tree([goal(1, 2, "done"), goal(2, 1)])).toBe("2");
  });
});
