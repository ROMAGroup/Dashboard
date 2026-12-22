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
  it("leaves out places where what comes along would nest too deep", () => {
    // 1 > ... > 8, and 11 > 12 on its own: 8 levels + 2 fit in 10, 9 don't.
    const line = (n: number) => Array.from({ length: n }, (_, i) => body(i + 1, i || null));
    const pair = [body(11, null), body(12, 11)];
    expect(placesFor(11, 11, [...line(8), ...pair]).under.at(-1)?.id).toBe(8);
    expect(placesFor(11, 11, [...line(9), ...pair]).under.at(-1)?.id).toBe(8);
    expect(placesFor(11, 12, [...line(9), ...pair]).under.at(-1)?.id).toBe(9);
  });
});
