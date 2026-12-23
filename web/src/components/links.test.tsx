// Text people type, and links from an entry, as they reach the page.
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Entry, InfoType } from "../types";
import { InfoPage } from "../pages/Info";
import { EntryPanel } from "./EntryPanel";
import { Markdown } from "./Markdown";

let entry: Partial<Entry> = {};
const type = { id: 1, name: "Vendor", description: "", entry_count: 1, fields: [{ key: "site", label: "Site", type: "url" }] } as unknown as InfoType;
vi.mock("../api", () => ({
  api: {},
  useMutation: () => ({ run: async () => null, busy: false, error: null }),
  useQuery: (path: string | null) => {
    const data = path === "/info-types" ? [type] : path?.startsWith("/entries?") ? [entry] : { entry, comments: [], children: [], history: [] };
    return { data, loading: false, error: null };
  },
}));
vi.mock("../context", () => ({
  useApp: () => ({ withLens: (p: string) => p, can: () => false, lens: null, team: () => null, userName: () => "Kit", closePanel: () => {}, openEntry: () => {}, openNew: () => {} }),
}));

const SAFE = "https://studio.example/a";
// Not only `javascript:`, which React drops from a link by itself.
const UNSAFE = ["javascript:alert(1)", "data:text/html,hi", "vbscript:x", "file:///etc/hosts"];
const hrefs = (html: string) => [...html.matchAll(/href="([^"]*)"/g)].map((m) => m[1]).filter((h) => h.includes(":"));

describe("typed text", () => {
  const render = (text: string) => renderToStaticMarkup(<Markdown>{text}</Markdown>);

  it("shows HTML as text or not at all, never as markup", () => {
    const html = render('Hi <img src=x onerror="alert(1)"> <b>there</b>\n\n<script>alert(1)</script>\n\n<iframe src="https://evil.example"></iframe>');
    expect(html).toContain("Hi");
    expect(html).not.toMatch(/<(img|b|script|iframe)\b/);
  });
  it("links to the web and mail only", () => {
    for (const url of UNSAFE) expect(hrefs(render(`[x](${url}) <${url}>`)), url).toEqual([]);
    expect(hrefs(render(`[x](${SAFE}) and kit@studio.example`))).toEqual([SAFE, "mailto:kit@studio.example"]);
  });
  it("opens links without handing the page over, and loads no picture", () => {
    expect(render(`[x](${SAFE})`)).toContain('rel="noopener noreferrer"');
    const html = render("![who reads this](https://evil.example/pixel.png)");
    expect(html).not.toContain("evil.example");
    expect(html).toContain("who reads this");
  });
});

describe("an entry's links", () => {
  beforeEach(() => {
    vi.stubGlobal("document", { activeElement: null });
    vi.stubGlobal("window", { location: { origin: "https://dash.studio.example", pathname: "/" } });
  });
  afterEach(() => void vi.unstubAllGlobals());

  const base = { id: 1, title: "x", body: "", status: "", tags: [], readings: [], team_id: null, info_type_id: 1, visibility: "studio", created_at: "2026-12-01T00:00:00Z", updated_at: "2026-12-01T00:00:00Z", date_start: "2026-12-01T10:00:00Z", date_end: null };
  const page = (at: string, el: React.ReactElement) => hrefs(renderToStaticMarkup(<MemoryRouter initialEntries={[at]}>{el}</MemoryRouter>));
  const shown: [string, (url: string) => Partial<Entry>, () => string[]][] = [
    ["a meeting's call", (url) => ({ kind: "meeting", data: { link: url } }), () => page("/?e=1", <EntryPanel />)],
    ["a number's source", (url) => ({ kind: "monitor", data: { source_url: url } }), () => page("/?e=1", <EntryPanel />)],
    ["an info card's field", (url) => ({ kind: "info", data: { values: { site: url } } }), () => page("/?e=1", <EntryPanel />)],
    ["the info table", (url) => ({ kind: "info", data: { values: { site: url } } }), () => page("/info/1", <InfoPage />)],
  ];
  it.each(shown)("%s is a link only when it goes to the web", (_, make, render) => {
    for (const url of UNSAFE) {
      entry = { ...base, ...make(url) } as Partial<Entry>;
      expect(render(), url).toEqual([]);
    }
    entry = { ...base, ...make(SAFE) } as Partial<Entry>;
    expect(render()).toEqual([SAFE]);
  });
});
