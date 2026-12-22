/** What `me` may hand on or decide directly. The server has the last word;
 *  these only keep the app from offering what it would refuse. */
import type { Me, Permission, PositionDef, User } from "../types";

/** Whether `me` may give this permission to a role, a position or a person.
 *  Only their role's count: a seat's powers can be used, not passed on. The
 *  server refuses the rest (`CurrentUser::can_pass_on`). */
export const canPassOn = (me: Me, p: Permission) => me.role_permissions.includes(p);

const positionPassable = (me: Me, p: PositionDef) => p.permissions.every((k) => canPassOn(me, k));

/** Whether `me` may directly decide who sits on a body or how its votes
 *  count. Its members can vote anyone into its seats, so that takes a role
 *  with everything those give, archived ones included (`ensure_can_seat`). */
export const bodyPassable = (me: Me, bodyId: number | null, positions: PositionDef[]) =>
  bodyId === null || positions.every((p) => p.body_id !== bodyId || positionPassable(me, p));

/** The person's seats, or undefined until the positions have loaded. */
const seatsOf = (u: User, positions: PositionDef[] | undefined) =>
  positions && u.positions.map((h) => positions.find((p) => p.key === h.key));

/** Whether `me` may take this person off every body they sit on, which
 *  deactivating the account does. */
export const membershipsPassable = (me: Me, u: User, positions: PositionDef[] | undefined) =>
  !!seatsOf(u, positions)?.every((p) => p && positions && bodyPassable(me, p.body_id, positions));

/** Whether `me` may open this person's account with a reset link: that hands
 *  over their seats, and their votes on the bodies they sit on. */
export const seatsPassable = (me: Me, u: User, positions: PositionDef[] | undefined) =>
  !!seatsOf(u, positions)?.every((p) => p && positionPassable(me, p)) && membershipsPassable(me, u, positions);

/** The studio lead's vote breaks ties on any body they sit on, so choosing
 *  one directly takes a role that could fill every body. */
const LEAD = "studio-lead";
const everyBodyPassable = (me: Me, positions: PositionDef[]) =>
  positions.every((p) => p.body_id === null || positionPassable(me, p));

/** What `me` may do with a position. Archiving or emptying one needs every
 *  permission it gives, by role or seat; saving or filling it hands them
 *  on, so there only the role's count. (The server also lets someone take
 *  away permissions they have by a seat; the form doesn't offer that.) */
export function positionActions(me: Me, p: PositionDef, positions: PositionDef[]) {
  const holds = (k: Permission) => me.permissions.includes(k);
  const within = p.permissions.every(holds);
  const manage = holds("governance.manage") && within;
  const seat = holds("governance.appoint") && within && !p.archived && bodyPassable(me, p.body_id, positions);
  return {
    edit: manage && !p.archived && positionPassable(me, p),
    archive: manage && !p.archived && p.holders.length === 0,
    restore: manage && p.archived,
    appoint: seat && positionPassable(me, p) && (p.key !== LEAD || everyBodyPassable(me, positions)),
    end: seat,
  };
}
