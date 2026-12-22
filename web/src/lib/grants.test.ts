import { describe, expect, it } from "vitest";
import type { Me, Permission, PositionDef, Term, User } from "../types";
import { bodyPassable, membershipsPassable, positionActions, seatsPassable } from "./grants";

const powers: Permission[] = ["people.manage", "governance.manage", "governance.appoint"];
/** A member whose powers over people and positions come from a seat. */
const jun = { permissions: ["entries.create", ...powers], role_permissions: ["entries.create"] } as Me;
/** Someone whose role has them. */
const lead = { permissions: jun.permissions, role_permissions: jun.permissions } as Me;

const pos = (key: string, body_id: number | null, permissions: Permission[], o: Partial<PositionDef> = {}) =>
  ({ key, name: key, body_id, permissions, archived: false, holders: [], ...o }) as unknown as PositionDef;
const held = { holders: [{ id: 1, user_id: 2 } as Term] };

const deputy = pos("deputy", null, ["governance.manage"]);
const helper = pos("helper", null, ["entries.create"]);
const member = pos("council-member", 1, []);
const clubber = pos("clubber", 2, ["entries.create"]);
/** Body 1's chair gives more than Jun's role, archived though it is; body 2's seats don't. */
const positions = [deputy, helper, member, clubber, pos("council-chair", 1, ["governance.manage"], { archived: true })];
const user = (...keys: string[]) => ({ id: 2, positions: keys.map((key) => ({ key, name: key })) }) as User;

describe("what a person may decide about a body", () => {
  it("needs a role with everything its seats give", () => {
    expect(bodyPassable(jun, 1, positions)).toBe(false);
    expect(bodyPassable(jun, 2, positions)).toBe(true);
    expect(bodyPassable(jun, null, positions)).toBe(true);
    expect(bodyPassable(lead, 1, positions)).toBe(true);
  });
});

describe("whose account a person may open or deactivate", () => {
  it("goes by the seats held and by the bodies they are on", () => {
    expect(seatsPassable(jun, user(), positions)).toBe(true);
    expect(seatsPassable(jun, user("helper", "clubber"), positions)).toBe(true);
    expect(seatsPassable(jun, user("helper", "deputy"), positions)).toBe(false);
    expect(seatsPassable(jun, user("council-member"), positions)).toBe(false);
    expect(seatsPassable(lead, user("deputy", "council-member"), positions)).toBe(true);
  });
  it("lets a powerful seat off a body be emptied by deactivating", () => {
    expect(membershipsPassable(jun, user("deputy"), positions)).toBe(true);
    expect(membershipsPassable(jun, user("council-member"), positions)).toBe(false);
  });
  it("offers nothing until the positions have loaded", () => {
    expect(seatsPassable(lead, user(), undefined)).toBe(false);
    expect(membershipsPassable(lead, user(), undefined)).toBe(false);
  });
});

describe("what a person may do with a position", () => {
  const may = (me: Me, p: PositionDef) => positionActions(me, p, positions);
  it("is to use a seat's powers on one that gives them, not to edit or fill it", () => {
    expect(may(jun, deputy)).toEqual({ edit: false, archive: true, restore: false, appoint: false, end: true });
    expect(may(jun, helper)).toEqual({ edit: true, archive: true, restore: false, appoint: true, end: true });
  });
  it("leaves a body's seats to someone whose role has what they give", () => {
    expect(may(jun, member)).toMatchObject({ edit: true, appoint: false, end: false });
    expect(may(jun, clubber)).toMatchObject({ edit: true, appoint: true, end: true });
    expect(may(lead, member)).toMatchObject({ edit: true, appoint: true, end: true });
  });
  it("leaves choosing the studio lead to a role that could fill every body", () => {
    const studioLead = pos("studio-lead", null, []);
    expect(may(jun, studioLead)).toMatchObject({ edit: true, appoint: false, end: true });
    expect(may(lead, studioLead).appoint).toBe(true);
    expect(positionActions(jun, studioLead, [studioLead, clubber]).appoint).toBe(true);
  });
  it("needs the permission to act, and every permission it gives", () => {
    const none = { edit: false, archive: false, restore: false, appoint: false, end: false };
    expect(may({ permissions: ["entries.create"], role_permissions: ["entries.create"] } as Me, helper)).toEqual(none);
    expect(may(jun, pos("x", null, ["entries.delete"]))).toEqual(none);
  });
  it("is only to restore an archived one, and to archive one nobody holds", () => {
    expect(may(lead, pos("old", null, [], { archived: true }))).toEqual({ edit: false, archive: false, restore: true, appoint: false, end: false });
    expect(may(lead, pos("busy", null, [], held))).toMatchObject({ archive: false, edit: true });
  });
});
