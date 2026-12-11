import { describe, expect, it } from "vitest";
import { unseen } from "./seen";
import type { Activity } from "../types";

const a = (id: number, actor_id: number | null): Activity => ({
  id,
  at: "2026-01-01T00:00:00Z",
  actor_id,
  actor_name: actor_id ? `P${actor_id}` : null,
  action: "entry.update",
  entry_id: 1,
  entry_kind: "note",
  entry_title: "Note",
  team_id: null,
  detail: "",
});

describe("unseen", () => {
  it("shows nothing on a first visit", () => {
    expect(unseen([a(3, 2)], null, 1)).toEqual([]);
  });
  it("lists newer changes by other people, including sync", () => {
    const items = [a(5, 2), a(4, 1), a(3, null), a(2, 2)];
    expect(unseen(items, 2, 1).map((x) => x.id)).toEqual([5, 3]);
  });
});
