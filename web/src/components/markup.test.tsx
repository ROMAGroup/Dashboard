import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Changes } from "../pages/Regulations";
import { Split } from "../pages/SourceControl";
import { Dot, MenuItem } from "./ui";

describe("markup", () => {
  it("keeps a menu item's dot and words on one line, above the hint", () => {
    // .menu-item-text stacks its children, so the label must be one child.
    const html = renderToStaticMarkup(
      <MenuItem hint="You're in this team" onSelect={() => undefined}>
        <Dot color="tide" /> Engine
      </MenuItem>,
    );
    expect(html).toMatch(/<span class="menu-item-text"><span><span class="dot"[^>]*><\/span> Engine<\/span><span class="menu-item-hint">/);
  });
  it.each(["Versions", "Operating systems"])("lines up every %s heading with its cells", (title) => {
    const html = renderToStaticMarkup(<Split title={title} rows={[{ name: "0.4.0", instances: 3, servers: 1 }]} label={(v) => v} />);
    const right = (tag: string) => [...html.matchAll(new RegExp(`<${tag}(?: class="([^"]*)")?>`, "g"))].map((m) => /\bnum\b/.test(m[1] ?? ""));
    expect(right("td")).toHaveLength(3);
    expect(right("th")).toEqual(right("td"));
  });
  it("shows a changed bold word as bold, removed then added", () => {
    const html = renderToStaticMarkup(<Changes before="at most **45 hours**." after="at most **40 hours**." />);
    expect(html).toBe(
      '<p class="diff"><span>at most </span><del><strong>45</strong></del><ins><strong>40</strong></ins><span><strong> hours</strong></span><span>.</span></p>',
    );
  });
});
