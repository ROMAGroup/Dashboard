import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from "react";
import { useSearchParams } from "react-router-dom";
import { useQuery } from "./api";
import type { Kind, Me, Meta, Permission, Team, User } from "./types";

interface Ctx {
  me: Me;
  /** True if the signed-in person's role grants this permission. */
  can: (p: Permission) => boolean;
  meta: Meta;
  users: User[];
  teams: Team[];
  userName: (id: number | null | undefined) => string;
  team: (id: number | null | undefined) => Team | undefined;
  /** The team lens: when set, views show what's relevant to that team. */
  lens: number | null;
  setLens: (id: number | null) => void;
  /** Adds `team=` to an API path when a lens is active. */
  withLens: (path: string) => string;
  openEntry: (id: number) => void;
  openNew: (kind: Kind, preset?: Record<string, string>) => void;
  closePanel: () => void;
}

const AppCtx = createContext<Ctx | null>(null);

const LENS_KEY = "roma.lens";

function readLens(): number | null {
  try {
    const v = localStorage.getItem(LENS_KEY);
    return v ? Number(v) : null;
  } catch {
    return null;
  }
}

export function AppProvider({ me, meta, children }: { me: Me; meta: Meta; children: ReactNode }) {
  const users = useQuery<User[]>("/users").data ?? [];
  const teams = useQuery<Team[]>("/teams").data ?? [];
  const [lens, setLensState] = useState<number | null>(readLens);
  const [, setParams] = useSearchParams();

  const setLens = useCallback((id: number | null) => {
    setLensState(id);
    try {
      if (id) localStorage.setItem(LENS_KEY, String(id));
      else localStorage.removeItem(LENS_KEY);
    } catch {
      /* private mode: lens just won't persist */
    }
  }, []);

  // Drop a lens pointing at a team that no longer exists.
  const activeLens = lens && teams.length && !teams.some((t) => t.id === lens) ? null : lens;

  const value = useMemo<Ctx>(
    () => ({
      me,
      can: (p) => me.permissions.includes(p),
      meta,
      users,
      teams,
      userName: (id) => users.find((u) => u.id === id)?.name ?? "Someone",
      team: (id) => teams.find((t) => t.id === id),
      lens: activeLens,
      setLens,
      withLens: (path) => (activeLens ? `${path}${path.includes("?") ? "&" : "?"}team=${activeLens}` : path),
      openEntry: (id) =>
        setParams((p) => {
          p.delete("new");
          p.set("e", String(id));
          return p;
        }),
      openNew: (kind, preset = {}) =>
        setParams((p) => {
          p.delete("e");
          p.set("new", kind);
          for (const [k, v] of Object.entries(preset)) p.set(k, v);
          return p;
        }),
      closePanel: () =>
        setParams((p) => {
          for (const k of ["e", "new", "date", "info_type", "parent", "team_id"]) p.delete(k);
          return p;
        }),
    }),
    [me, meta, users, teams, activeLens, setLens, setParams],
  );
  return <AppCtx.Provider value={value}>{children}</AppCtx.Provider>;
}

export function useApp(): Ctx {
  const c = useContext(AppCtx);
  if (!c) throw new Error("useApp outside AppProvider");
  return c;
}
