// Command palette: search everything, jump anywhere, create anything.

import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { ArrowRight, Plus, Search } from "lucide-react";
import { api } from "../api";
import { useApp } from "../context";
import { CREATE_ORDER, KINDS } from "../lib/kinds";
import { whenLabel } from "../lib/dates";
import type { Entry } from "../types";
import { KindIcon } from "./EntryRow";
import { Dot } from "./ui";

interface Item {
  key: string;
  label: string;
  hint?: string;
  icon: React.ReactNode;
  run: () => void;
}

const PAGES = [
  ["Overview", "/"],
  ["Timeline", "/timeline"],
  ["Calendar", "/calendar"],
  ["Notes", "/notes"],
  ["Meetings", "/meetings"],
  ["Goals", "/goals"],
  ["Monitors", "/monitors"],
  ["Info", "/info"],
  ["History", "/history"],
  ["Teams", "/teams"],
  ["Settings", "/settings"],
] as const;

export function Palette({ onClose }: { onClose: () => void }) {
  const { openEntry, openNew, teams, setLens, me } = useApp();
  const navigate = useNavigate();
  const [q, setQ] = useState("");
  const [results, setResults] = useState<Entry[]>([]);
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);

  useEffect(() => input.current?.focus(), []);

  useEffect(() => {
    if (!q.trim()) {
      setResults([]);
      return;
    }
    const t = setTimeout(() => {
      api
        .get<Entry[]>(`/entries?q=${encodeURIComponent(q)}&limit=8`)
        .then(setResults)
        .catch(() => setResults([]));
    }, 120);
    return () => clearTimeout(t);
  }, [q]);

  const items = useMemo<Item[]>(() => {
    const ql = q.trim().toLowerCase();
    const match = (s: string) => !ql || s.toLowerCase().includes(ql);
    const out: Item[] = results.map((e) => ({
      key: `e${e.id}`,
      label: e.title,
      hint: [KINDS[e.kind].label, whenLabel(e)].filter(Boolean).join(" · "),
      icon: <KindIcon kind={e.kind} />,
      run: () => openEntry(e.id),
    }));
    if (me.role !== "viewer")
      for (const k of CREATE_ORDER)
        if (match(`new ${KINDS[k].label}`) || (ql.startsWith("new") && match(KINDS[k].label)))
          out.push({ key: `n${k}`, label: `New ${KINDS[k].label.toLowerCase()}`, icon: <Plus size={16} />, run: () => openNew(k, ql && !ql.startsWith("new") ? {} : {}) });
    for (const [label, to] of PAGES)
      if (match(label)) out.push({ key: `p${to}`, label: `Go to ${label}`, icon: <ArrowRight size={16} />, run: () => navigate(to) });
    for (const t of teams)
      if (match(t.name)) out.push({ key: `t${t.id}`, label: `View as ${t.name}`, hint: "Team lens", icon: <Dot color={t.color} />, run: () => setLens(t.id) });
    if (ql && results.length === 0)
      out.push({ key: "search", label: `Search for "${q.trim()}"`, icon: <Search size={16} />, run: () => navigate(`/search?q=${encodeURIComponent(q.trim())}`) });
    return out.slice(0, 14);
  }, [q, results, teams, openEntry, openNew, navigate, setLens, me.role]);

  useEffect(() => setActive(0), [items.length, q]);
  useEffect(() => {
    listRef.current?.querySelector(`[data-i="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const choose = (i: number) => {
    const it = items[i];
    if (!it) return;
    onClose();
    it.run();
  };

  return (
    <div className="palette-wrap" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="palette" role="dialog" aria-modal="true" aria-label="Search and commands">
        <div className="palette-input">
          <Search size={18} aria-hidden />
          <input
            ref={input}
            value={q}
            placeholder="Search notes, meetings, goals… or type a command"
            role="combobox"
            aria-expanded="true"
            aria-controls="palette-list"
            aria-activedescendant={items[active] ? `pi-${items[active].key}` : undefined}
            onChange={(e) => setQ(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setActive((a) => Math.min(a + 1, items.length - 1));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setActive((a) => Math.max(a - 1, 0));
              } else if (e.key === "Enter") {
                e.preventDefault();
                choose(active);
              } else if (e.key === "Escape") {
                onClose();
              }
            }}
          />
          <kbd>Esc</kbd>
        </div>
        <ul className="palette-list" id="palette-list" role="listbox" ref={listRef}>
          {items.map((it, i) => (
            <li
              key={it.key}
              id={`pi-${it.key}`}
              data-i={i}
              role="option"
              aria-selected={i === active}
              className={i === active ? "is-active" : ""}
              onMouseMove={() => setActive(i)}
              onClick={() => choose(i)}
            >
              <span className="palette-icon">{it.icon}</span>
              <span className="truncate">{it.label}</span>
              {it.hint && <span className="palette-hint">{it.hint}</span>}
            </li>
          ))}
          {items.length === 0 && <li className="palette-empty">Nothing matches.</li>}
        </ul>
      </div>
    </div>
  );
}
