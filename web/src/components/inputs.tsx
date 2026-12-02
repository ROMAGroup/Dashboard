// Form controls shared by the entry editor and settings.

import { useId, useState, type KeyboardEvent } from "react";
import { Check, Plus, X } from "lucide-react";
import { useQuery } from "../api";
import { useApp } from "../context";
import type { ChecklistItem } from "../types";
import { Avatar, IconButton } from "./ui";

export function TagInput({ value, onChange, id }: { value: string[]; onChange: (v: string[]) => void; id?: string }) {
  const [draft, setDraft] = useState("");
  const all = useQuery<{ tag: string; count: number }[]>("/tags").data ?? [];
  const listId = useId();
  const add = (raw: string) => {
    const t = raw.trim().replace(/^#/, "").toLowerCase().replace(/\s+/g, "-");
    if (t && !value.includes(t)) onChange([...value, t]);
    setDraft("");
  };
  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter" || e.key === ",") {
      e.preventDefault();
      add(draft);
    } else if (e.key === "Backspace" && !draft && value.length) {
      onChange(value.slice(0, -1));
    }
  };
  return (
    <div className="tag-input">
      {value.map((t) => (
        <span key={t} className="tag-chip">
          #{t}
          <button type="button" aria-label={`Remove tag ${t}`} onClick={() => onChange(value.filter((x) => x !== t))}>
            <X size={12} aria-hidden />
          </button>
        </span>
      ))}
      <input
        id={id}
        list={listId}
        value={draft}
        placeholder={value.length ? "" : "Add tags, press Enter"}
        onChange={(e) => {
          const v = e.target.value;
          if (v.endsWith(",")) add(v.slice(0, -1));
          else setDraft(v);
        }}
        onKeyDown={onKey}
        onBlur={() => draft && add(draft)}
      />
      <datalist id={listId}>
        {all.filter((t) => !value.includes(t.tag)).map((t) => (
          <option key={t.tag} value={t.tag} />
        ))}
      </datalist>
    </div>
  );
}

export function PeoplePicker({ value, onChange, id }: { value: number[]; onChange: (v: number[]) => void; id?: string }) {
  const { users } = useApp();
  const active = users.filter((u) => !u.disabled);
  return (
    <div className="people-picker" id={id} role="group">
      {active.map((u) => {
        const on = value.includes(u.id);
        return (
          <button
            type="button"
            key={u.id}
            className={`person-toggle ${on ? "is-on" : ""}`}
            aria-pressed={on}
            onClick={() => onChange(on ? value.filter((x) => x !== u.id) : [...value, u.id])}
          >
            <Avatar name={u.name} size={20} />
            {u.name}
            {on && <Check size={14} aria-hidden />}
          </button>
        );
      })}
    </div>
  );
}

export function PersonSelect({ value, onChange, id, placeholder = "Nobody" }: { value: number | null; onChange: (v: number | null) => void; id?: string; placeholder?: string }) {
  const { users } = useApp();
  return (
    <select id={id} value={value ?? ""} onChange={(e) => onChange(e.target.value ? Number(e.target.value) : null)}>
      <option value="">{placeholder}</option>
      {users
        .filter((u) => !u.disabled || u.id === value)
        .map((u) => (
          <option key={u.id} value={u.id}>
            {u.name}
          </option>
        ))}
    </select>
  );
}

export function ChecklistEditor({
  items,
  onChange,
  placeholder,
  withOwner,
}: {
  items: ChecklistItem[];
  onChange: (v: ChecklistItem[]) => void;
  placeholder: string;
  withOwner?: boolean;
}) {
  const [draft, setDraft] = useState("");
  const add = () => {
    if (!draft.trim()) return;
    onChange([...items, { text: draft.trim(), done: false, owner: null }]);
    setDraft("");
  };
  return (
    <div className="checklist-editor">
      {items.map((it, i) => (
        <div key={i} className="checklist-row">
          <input
            type="checkbox"
            checked={it.done}
            aria-label={`Done: ${it.text}`}
            onChange={(e) => onChange(items.map((x, j) => (j === i ? { ...x, done: e.target.checked } : x)))}
          />
          <input
            className="checklist-text"
            value={it.text}
            aria-label="Item text"
            onChange={(e) => onChange(items.map((x, j) => (j === i ? { ...x, text: e.target.value } : x)))}
          />
          {withOwner && (
            <PersonSelect value={it.owner ?? null} placeholder="No owner" onChange={(o) => onChange(items.map((x, j) => (j === i ? { ...x, owner: o } : x)))} />
          )}
          <IconButton type="button" icon={X} label={`Remove ${it.text}`} onClick={() => onChange(items.filter((_, j) => j !== i))} />
        </div>
      ))}
      <div className="checklist-row checklist-add">
        <Plus size={16} aria-hidden />
        <input
          value={draft}
          placeholder={placeholder}
          aria-label={placeholder}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              add();
            }
          }}
          onBlur={add}
        />
      </div>
    </div>
  );
}

export function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
  label: string;
}) {
  return (
    <div className="segmented" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button
          type="button"
          key={o.value}
          role="radio"
          aria-checked={value === o.value}
          className={value === o.value ? "is-on" : ""}
          onClick={() => onChange(o.value)}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}
