import { crc32, deflateSync } from "node:zlib";
import { describe, expect, it } from "vitest";
import { looksSame } from "./same-picture.mjs";

const chunk = (kind, body) => {
  const out = Buffer.alloc(body.length + 12);
  out.writeUInt32BE(body.length, 0);
  out.write(kind, 4, "latin1");
  body.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, body.length + 8)), body.length + 8);
  return out;
};

/** An RGB picture; each line may use another of PNG's five filters. */
function png(rows, filters = rows.map(() => 0)) {
  const line = rows[0].length;
  const head = Buffer.alloc(13);
  head.writeUInt32BE(line / 3, 0);
  head.writeUInt32BE(rows.length, 4);
  head.set([8, 2, 0, 0, 0], 8);
  const at = (y, x) => (y < 0 || x < 0 ? 0 : rows[y][x]);
  const paeth = (a, b, c) => [a, b, c].reduce((best, v) => (Math.abs(a + b - c - v) < Math.abs(a + b - c - best) ? v : best));
  const raw = rows.flatMap((row, y) => [
    filters[y],
    ...row.map((v, x) => {
      const [l, u, c] = [at(y, x - 3), at(y - 1, x), at(y - 1, x - 3)];
      return (v - [0, l, u, (l + u) >> 1, paeth(l, u, c)][filters[y]]) & 255;
    }),
  ]);
  return Buffer.concat([Buffer.from("\x89PNG\r\n\x1a\n", "latin1"), chunk("IHDR", head), chunk("IDAT", deflateSync(Buffer.from(raw))), chunk("IEND", Buffer.alloc(0))]);
}

const rows = Array.from({ length: 5 }, (_, y) => Array.from({ length: 12 }, (_, x) => (x * 37 + y * 91) % 251));
const with1 = (by) => rows.map((r, y) => r.map((v, x) => (y === 4 && x === 11 ? v + by : v)));

describe("looksSame", () => {
  it("reads every way a PNG stores a line", () => {
    for (const f of [0, 1, 2, 3, 4]) expect(looksSame(png(rows), png(rows, rows.map(() => f))), `filter ${f}`).toBe(true);
  });
  it("breaks a tie between neighbours the way PNG says", () => {
    const upOrCorner = [[10, 10, 10, 0, 0, 0], [15, 15, 15, 7, 7, 7]];
    const leftOrCorner = [[60, 60, 60, 70, 70, 70], [40, 40, 40, 7, 7, 7]];
    for (const tie of [upOrCorner, leftOrCorner]) expect(looksSame(png(tie), png(tie, [0, 4])), `${tie}`).toBe(true);
  });
  it("overlooks a small step in either direction, and no more, in the last pixel too", () => {
    for (const by of [1, -1, 8, -8]) expect(looksSame(png(rows), png(with1(by))), `${by}`).toBe(true);
    for (const by of [9, -9, 40]) expect(looksSame(png(rows), png(with1(by))), `${by}`).toBe(false);
  });
  it("calls a small step in many pixels new: a changed background", () => {
    const tinted = (n) => png(Array.from({ length: 20 }, (_, y) => Array.from({ length: 60 }, (_, x) => (y * 20 + Math.floor(x / 3) < n ? 101 : 100))));
    expect(looksSame(tinted(0), tinted(100))).toBe(true);
    expect(looksSame(tinted(0), tinted(101))).toBe(false);
  });
  it("calls another size new, also with as many bytes", () => {
    const flat = (w, h) => png(Array.from({ length: h }, () => Array(w * 3).fill(9)));
    expect(looksSame(flat(4, 2), flat(2, 4))).toBe(false);
    expect(looksSame(flat(4, 2), flat(4, 3))).toBe(false);
    expect(looksSame(flat(4, 2), flat(5, 2))).toBe(false);
  });
  it("takes the new picture when the old one can't be read", () => {
    const noStart = png(rows);
    noStart[0] = 0;
    expect(looksSame(noStart, png(rows))).toBe(false);
    expect(looksSame(png(rows).subarray(0, -12), png(rows))).toBe(false);
    expect(looksSame(Buffer.from("not a picture"), png(rows))).toBe(false);
    expect(looksSame(png(rows).subarray(0, 60), png(rows))).toBe(false);
  });
});
