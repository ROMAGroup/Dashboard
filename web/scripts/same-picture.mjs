// Do two PNG pictures look the same? The browser draws the edge of a rounded
// corner or a letter a little lighter or darker from run to run, so comparing
// files would call a picture new when nothing changed.

import { inflateSync } from "node:zlib";

// Seen on CI: at most 45 pixels of a million, off by at most 6 of 255. Both
// limits matter: a new background colour is a small step, but everywhere.
const STEPS = 8;
const PIXELS = 100;

/** A picture's size and raw bytes. Knows what Playwright writes: 8-bit RGB or RGBA, not interlaced. */
function pixels(png) {
  const whole = png.toString("latin1", 0, 8) === "\x89PNG\r\n\x1a\n" && png.toString("latin1", png.length - 8, png.length - 4) === "IEND";
  if (!whole) throw new Error("not a whole PNG");
  let width = 0, height = 0, channels = 0;
  const parts = [];
  for (let at = 8; at < png.length; at += 12 + png.readUInt32BE(at)) {
    const kind = png.toString("latin1", at + 4, at + 8);
    const body = png.subarray(at + 8, at + 8 + png.readUInt32BE(at));
    if (kind === "IDAT") parts.push(body);
    if (kind !== "IHDR") continue;
    [width, height] = [body.readUInt32BE(0), body.readUInt32BE(4)];
    channels = { 2: 3, 6: 4 }[body[9]] ?? 0;
    if (body[8] !== 8 || !channels || body[12] !== 0) throw new Error("a kind of PNG this can't read");
  }
  const raw = inflateSync(Buffer.concat(parts));
  const line = width * channels;
  const data = Buffer.alloc(line * height);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (line + 1)];
    for (let x = 0; x < line; x++) {
      const at = y * line + x;
      const left = x < channels ? 0 : data[at - channels];
      const up = y === 0 ? 0 : data[at - line];
      const corner = x < channels || y === 0 ? 0 : data[at - line - channels];
      let guess = [0, left, up, (left + up) >> 1][filter];
      if (filter === 4) {
        const [l, u, c] = [Math.abs(up - corner), Math.abs(left - corner), Math.abs(left + up - 2 * corner)];
        guess = l <= u && l <= c ? left : u <= c ? up : corner;
      }
      data[at] = raw[y * (line + 1) + 1 + x] + guess;
    }
  }
  return { width, height, channels, data };
}

/** True only when both can be read, have one size, and hardly differ. */
export function looksSame(before, after) {
  if (before.equals(after)) return true;
  try {
    const [a, b] = [pixels(before), pixels(after)];
    if (a.width !== b.width || a.height !== b.height || a.channels !== b.channels) return false;
    const off = new Set();
    for (let i = 0; i < a.data.length; i++) {
      const by = Math.abs(a.data[i] - b.data[i]);
      if (by > STEPS) return false;
      if (by) off.add(Math.floor(i / a.channels));
      if (off.size > PIXELS) return false;
    }
    return true;
  } catch {
    return false; // Unreadable: take the new picture.
  }
}
