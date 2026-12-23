// Thin client for the dashboard API, plus a tiny cache so views share data
// and refresh together after any change.

import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message);
  }
}

// Lists the server cut short: there is more than it sends at once.
const cutShort = new WeakSet<object>();
export const isCutShort = (data: unknown) => typeof data === "object" && data !== null && cutShort.has(data);

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  if (method !== "GET") headers["x-roma-request"] = "1";
  if (body !== undefined) headers["content-type"] = "application/json";
  let res: Response;
  try {
    res = await fetch(`/api${path}`, {
      method,
      headers,
      credentials: "same-origin",
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new ApiError(0, "Can't reach the server. Check your connection and try again.");
  }
  const text = await res.text();
  const data = text ? safeJson(text) : null;
  if (!res.ok) {
    if (res.status === 401 && !path.startsWith("/auth/") && !path.startsWith("/setup")) {
      window.dispatchEvent(new Event("roma:signed-out"));
    }
    const err = data && typeof data === "object" && "error" in data ? String((data as { error: unknown }).error) : "";
    const msg = err || `Request failed (${res.status}).`;
    throw new ApiError(res.status, msg);
  }
  if (data && typeof data === "object" && res.headers.has("x-roma-left-out")) cutShort.add(data);
  return data as T;
}

function safeJson(t: string): unknown {
  try {
    return JSON.parse(t);
  } catch {
    return null;
  }
}

export const api = {
  get: <T>(path: string) => request<T>("GET", path),
  post: <T>(path: string, body: unknown = {}) => request<T>("POST", path, body),
  put: <T>(path: string, body: unknown) => request<T>("PUT", path, body),
  del: <T>(path: string) => request<T>("DELETE", path),
};

// ---------- shared query cache ----------

interface Slot {
  data?: unknown;
  error?: ApiError;
  loading: boolean;
  promise?: Promise<void>;
  version: number;
}

const cache = new Map<string, Slot>();
const listeners = new Set<() => void>();
let generation = 0;
// Bumped by clearCache so mounted queries fetch again (after sign-in or sign-out).
let epoch = 0;

function notify() {
  generation++;
  listeners.forEach((l) => l());
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => listeners.delete(l);
}

function load(path: string) {
  const slot = cache.get(path) ?? { loading: true, version: 0 };
  slot.loading = true;
  cache.set(path, slot);
  const p = api
    .get<unknown>(path)
    .then((data) => {
      slot.data = data;
      slot.error = undefined;
    })
    .catch((e: ApiError) => {
      slot.error = e;
    })
    .finally(() => {
      slot.loading = false;
      slot.promise = undefined;
      slot.version++;
      notify();
    });
  slot.promise = p;
}

/** Everything changed: refetch whatever is on screen. Call after any write. */
export function invalidate() {
  for (const [path, slot] of cache) {
    if (!slot.promise) load(path);
  }
  notify();
}

export function useQuery<T>(path: string | null): {
  data: T | undefined;
  error: ApiError | undefined;
  loading: boolean;
  /** The list goes on, and the server left the rest out. Say so: `LeftOut`. */
  leftOut: boolean;
  reload: () => void;
} {
  useSyncExternalStore(subscribe, () => generation);
  const currentEpoch = epoch;
  useEffect(() => {
    if (path && !cache.has(path)) {
      load(path);
      notify();
    }
  }, [path, currentEpoch]);
  const reload = useCallback(() => {
    if (path) load(path);
    notify();
  }, [path]);
  const slot = path ? cache.get(path) : undefined;
  return {
    data: slot?.data as T | undefined,
    leftOut: isCutShort(slot?.data),
    error: slot?.error,
    loading: path ? (slot?.loading ?? true) : false,
    reload,
  };
}

/**
 * Wraps a write: tracks busy state and error, refreshes everything after.
 * `run(fn, true)` is for one-press changes: when someone else got there first
 * it also loads their version, so that the next press works. A form leaves it
 * out, and keeps what was typed.
 */
export function useMutation() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(async <T,>(fn: () => Promise<T>, reloadOnClash = false): Promise<T | undefined> => {
    setBusy(true);
    setError(null);
    try {
      const r = await fn();
      invalidate();
      return r;
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Something went wrong.");
      if (reloadOnClash && e instanceof ApiError && e.status === 409) invalidate();
      return undefined;
    } finally {
      setBusy(false);
    }
  }, []);
  return { run, busy, error, setError };
}

export function clearCache() {
  cache.clear();
  epoch++;
  notify();
}
