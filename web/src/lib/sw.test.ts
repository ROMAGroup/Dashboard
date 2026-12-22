import { describe, expect, it } from "vitest";
import source from "../../public/sw.js?raw";

const HERE = "https://dash.studio.example";

/** Runs the real service worker and says whether it takes a request over. What it leaves alone goes to the network and is never stored. */
function takes(path: string, init: { method?: string; mode?: string; origin?: string } = {}) {
  const listeners: Record<string, (event: unknown) => void> = {};
  const self = { location: { origin: HERE }, addEventListener: (name: string, f: (event: unknown) => void) => (listeners[name] = f) };
  const store = { match: async () => undefined, put: async () => {}, keys: async () => [] };
  const caches = { open: async () => store, match: async () => undefined };
  new Function("self", "caches", "fetch", source)(self, caches, async () => new Response("", { status: 500 }));
  let taken = false;
  const { method = "GET", mode = "cors", origin = HERE } = init;
  listeners.fetch({ request: { method, mode, url: origin + path }, respondWith: () => (taken = true) });
  return taken;
}

describe("service worker", () => {
  it("never stores what only some people may see", () => {
    for (const path of ["/api/entries", "/api/auth/me", "/feed/x.ics", "/v1/projects"]) expect(takes(path), path).toBe(false);
  });
  it("never stores a badge: a private project's shows how it's doing", () => {
    for (const kind of ["build", "tests", "coverage", "health", "status"]) expect(takes(`/${kind}/engine.svg?key=k`), kind).toBe(false);
  });
  it("leaves writes and other sites alone", () => {
    expect(takes("/", { method: "POST" })).toBe(false);
    expect(takes("/a.png", { origin: "https://elsewhere.example" })).toBe(false);
  });
  it("still stores the app itself", () => {
    expect(takes("/assets/index-1.js")).toBe(true);
    expect(takes("/favicon.svg")).toBe(true);
    expect(takes("/calendar", { mode: "navigate" })).toBe(true);
  });
});
