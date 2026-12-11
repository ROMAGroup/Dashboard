// Remembers, per person and per device, the newest change they've seen, so
// the overview can list what other people changed since then.

import type { Activity } from "../types";

const key = (userId: number) => `roma.seen.${userId}`;

export function readSeen(userId: number): number | null {
  try {
    const v = localStorage.getItem(key(userId));
    return v ? Number(v) : null;
  } catch {
    return null;
  }
}

export function saveSeen(userId: number, activityId: number) {
  try {
    localStorage.setItem(key(userId), String(activityId));
  } catch {
    /* private mode: the list just won't shrink */
  }
}

/** Changes by other people newer than `seen`. Nothing on a first visit. */
export function unseen(items: Activity[], seen: number | null, me: number): Activity[] {
  if (seen === null) return [];
  return items.filter((a) => a.id > seen && a.actor_id !== me);
}
