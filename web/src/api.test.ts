import { afterEach, expect, it, vi } from "vitest";
import { api, isCutShort } from "./api";
import { entryToInput } from "./components/EntryForm";
import type { Entry } from "./types";

afterEach(() => vi.unstubAllGlobals());

it("knows which lists the server cut short", async () => {
  const answer = (headers: Record<string, string>) => vi.stubGlobal("fetch", async () => new Response("[1]", { headers }));
  answer({ "x-roma-left-out": "1" });
  expect(isCutShort(await api.get("/entries"))).toBe(true);
  answer({});
  expect(isCutShort(await api.get("/entries"))).toBe(false);
  expect(isCutShort(null)).toBe(false);
});

it("tells the server when it saves only the start of a text", () => {
  const entry = { body: "The start", body_cut: true, updated_at: "x" } as Entry;
  expect(entryToInput(entry)).toMatchObject({ body: "The start", body_cut: true });
});
