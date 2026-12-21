import { describe, expect, it } from "vitest";

// Every guide picture is a real screenshot: a PNG whose header decodes, at
// least 320x100 pixels and over 4 KB. An empty, truncated or placeholder
// file showed as a broken image while every other test passed (Dashboard
// #54's review). A swapped picture is still for a person to spot.
const files = import.meta.glob("../../public/guide/*.png", {
  query: "?inline",
  import: "default",
  eager: true,
}) as Record<string, string>;

const pictures = Object.entries(files).map(([path, dataUrl]) => {
  const raw = atob(dataUrl.slice(dataUrl.indexOf(",") + 1));
  return [path.split("/").pop()!, Uint8Array.from(raw, (c) => c.charCodeAt(0))] as const;
});

const PNG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const be32 = (b: Uint8Array, at: number) => ((b[at] << 24) | (b[at + 1] << 16) | (b[at + 2] << 8) | b[at + 3]) >>> 0;

describe("usage guide pictures", () => {
  it("has pictures to check", () => {
    expect(pictures.length).toBeGreaterThan(0);
  });

  it.each(pictures)("%s is a real screenshot", (name, b) => {
    expect([...b.subarray(0, 8)], `${name} is not a PNG`).toEqual(PNG);
    expect(String.fromCharCode(...b.subarray(12, 16)), `${name} has no PNG header chunk`).toBe("IHDR");
    expect(be32(b, 16), `${name} is too narrow`).toBeGreaterThanOrEqual(320);
    expect(be32(b, 20), `${name} is too short`).toBeGreaterThanOrEqual(100);
    expect(b.length, `${name} is only ${b.length} bytes`).toBeGreaterThan(4096);
  });
});
