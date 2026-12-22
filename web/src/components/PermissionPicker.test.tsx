import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { canPassOn } from "../lib/grants";
import type { Me, Permission } from "../types";
import { PermissionPicker, whyNot } from "./PermissionPicker";

/** A member who runs governance through a seat. */
const me = {
  permissions: ["entries.create", "governance.manage"],
  role_permissions: ["entries.create"],
} as Me;

const perms = (["entries.create", "governance.manage", "people.manage"] as Permission[]).map((key) => ({ key, label: key, description: "" }));

describe("what a person can pass on", () => {
  it("is what their role gives, not what a seat adds", () => {
    expect(canPassOn(me, "entries.create")).toBe(true);
    expect(canPassOn(me, "governance.manage")).toBe(false);
    expect(whyNot(me, "entries.create")).toBeUndefined();
    expect(whyNot(me, "governance.manage")).toContain("through a position");
    expect(whyNot(me, "people.manage")).toContain("don't have");
  });
  it("is all the picker lets them tick", () => {
    const html = renderToStaticMarkup(<PermissionPicker me={me} legend="Gives" perms={perms} chosen={[]} onChange={() => undefined} />);
    const boxes = [...html.matchAll(/<input type="checkbox"([^>]*)>/g)].map((m) => m[1].includes("disabled"));
    expect(boxes).toEqual([false, true, true]);
    expect(html).toContain("You can only give what your role allows");
  });
  it("needs no explaining to someone whose role has it all", () => {
    const lead = { ...me, role_permissions: me.permissions };
    const html = renderToStaticMarkup(<PermissionPicker me={lead} legend="Gives" perms={perms} chosen={[]} onChange={() => undefined} />);
    expect(html).not.toContain("You can only give");
  });
});
