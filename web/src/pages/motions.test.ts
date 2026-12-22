import { describe, expect, it } from "vitest";
import type { Body } from "../types";
import { placesFor } from "./Motions";

const body = (id: number, parent_id: number | null) => ({ id, name: `B${id}`, parent_id }) as Body;
/** 1 > 2 > 3, 1 > 4, and 5 on its own. */
const bodies = [body(1, null), body(2, 1), body(3, 2), body(4, 1), body(5, null)];
const under = (by: number, target: number) => placesFor(by, target, bodies).under.map((b) => b.id);

describe("where a motion may move a body", () => {
  it("lets a top body put itself or a lower one anywhere else", () => {
    expect(under(1, 1)).toEqual([5]);
    expect(placesFor(1, 1, bodies).top).toBe(false);
    expect(under(1, 3)).toEqual([1, 4, 5]);
    expect(placesFor(1, 3, bodies).top).toBe(true);
  });
  it("keeps a lower body's moves under the bodies above it", () => {
    expect(under(2, 3)).toEqual([1, 4]);
    expect(under(2, 2)).toEqual([4]);
    expect(placesFor(2, 2, bodies).top).toBe(false);
    expect(under(3, 3)).toEqual([]);
  });
});
