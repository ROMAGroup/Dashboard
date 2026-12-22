import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Changes } from "../pages/Regulations";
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
  it("shows a changed bold word as bold, removed then added", () => {
    const html = renderToStaticMarkup(<Changes before="at most **45 hours**." after="at most **40 hours**." />);
    expect(html).toBe(
      '<p class="diff"><span>at most </span><del><strong>45</strong></del><ins><strong>40</strong></ins><span><strong> hours</strong></span><span>.</span></p>',
    );
  });
});
