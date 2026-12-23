import {
  forwardRef,
  useEffect,
  useId,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type ReactNode,
} from "react";
import { Loader2, type LucideIcon } from "lucide-react";
import { STATUS, type Tone } from "../lib/kinds";
import type { Reading } from "../types";

type BtnVariant = "primary" | "secondary" | "ghost" | "danger";

interface BtnProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: BtnVariant;
  size?: "sm" | "md";
  icon?: LucideIcon;
  busy?: boolean;
}

export const Button = forwardRef<HTMLButtonElement, BtnProps>(function Button(
  { variant = "secondary", size = "md", icon: Icon, busy, children, className = "", disabled, ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      className={`btn btn-${variant} btn-${size} ${className}`}
      disabled={disabled || busy}
      aria-busy={busy || undefined}
      {...rest}
    >
      {busy ? <Loader2 className="spin" size={16} aria-hidden /> : Icon ? <Icon size={16} aria-hidden /> : null}
      {children}
    </button>
  );
});

export function IconButton({
  icon: Icon,
  label,
  className = "",
  ...rest
}: { icon: LucideIcon; label: string } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button className={`icon-btn ${className}`} aria-label={label} title={label} {...rest}>
      <Icon size={18} aria-hidden />
    </button>
  );
}

/** Above a list the server cut short (`leftOut` of its query). */
export function LeftOut({ when }: { when: boolean }) {
  return when ? <p className="form-note" role="status">This isn't everything: there is more than fits here. Narrow it down with a filter, a search or a team.</p> : null;
}

export function Field({
  label,
  hint,
  error,
  children,
  className = "",
}: {
  label: string;
  hint?: ReactNode;
  error?: string | null;
  children: (id: string) => ReactNode;
  className?: string;
}) {
  const id = useId();
  return (
    <div className={`field ${className}`}>
      <label htmlFor={id}>{label}</label>
      {children(id)}
      {hint && !error && <p className="hint">{hint}</p>}
      {error && (
        <p className="field-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

export function Badge({ tone = "neutral", children }: { tone?: Tone; children: ReactNode }) {
  return <span className={`badge tone-${tone}`}>{children}</span>;
}

export function StatusBadge({ status }: { status: string }) {
  const s = STATUS[status];
  if (!s) return null;
  return <Badge tone={s.tone}>{s.label}</Badge>;
}

export function Dot({ color }: { color: string }) {
  return <span className="dot" style={{ background: `var(--${color})` }} aria-hidden />;
}

export function Avatar({ name, size = 24 }: { name: string | null | undefined; size?: number }) {
  const initials = (name ?? "?")
    .split(/\s+/)
    .map((p) => p[0])
    .slice(0, 2)
    .join("")
    .toUpperCase();
  // Stable hue per name so people are recognisable across the app.
  let h = 0;
  for (const c of name ?? "") h = (h * 31 + c.charCodeAt(0)) % 360;
  return (
    <span
      className="avatar"
      style={{ width: size, height: size, fontSize: size * 0.42, ["--h" as string]: h }}
      aria-hidden
    >
      {initials}
    </span>
  );
}

export function Progress({ value, tone = "accent", label }: { value: number; tone?: Tone; label: string }) {
  const v = Math.max(0, Math.min(100, value));
  return (
    <div className={`progress tone-${tone}`} role="progressbar" aria-valuenow={v} aria-valuemin={0} aria-valuemax={100} aria-label={label}>
      <span style={{ width: `${v}%` }} />
    </div>
  );
}

/** A real chart of a monitor's readings, with target and warning lines. */
export function TrendChart({
  readings,
  target,
  warnAbove,
  warnBelow,
  height = 40,
  width = 160,
  label,
}: {
  readings: Reading[];
  target?: number | null;
  warnAbove?: number | null;
  warnBelow?: number | null;
  height?: number;
  width?: number;
  label: string;
}) {
  if (readings.length < 2) return <div className="trend-empty" style={{ width, height }}>Not enough readings yet</div>;
  const vals = readings.map((r) => r.value);
  const refs = [target, warnAbove, warnBelow].filter((x): x is number => typeof x === "number");
  const min = Math.min(...vals, ...refs);
  const max = Math.max(...vals, ...refs);
  const span = max - min || 1;
  const pad = 3;
  const x = (i: number) => pad + (i / (vals.length - 1)) * (width - pad * 2);
  const y = (v: number) => pad + (1 - (v - min) / span) * (height - pad * 2);
  const path = vals.map((v, i) => `${i ? "L" : "M"}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
  const last = vals[vals.length - 1];
  const warn = (typeof warnAbove === "number" && last > warnAbove) || (typeof warnBelow === "number" && last < warnBelow);
  return (
    <svg className={`trend ${warn ? "is-warn" : ""}`} width={width} height={height} viewBox={`0 0 ${width} ${height}`} role="img" aria-label={label}>
      {typeof target === "number" && <line className="trend-target" x1={0} x2={width} y1={y(target)} y2={y(target)} />}
      {typeof warnAbove === "number" && <line className="trend-warn" x1={0} x2={width} y1={y(warnAbove)} y2={y(warnAbove)} />}
      {typeof warnBelow === "number" && <line className="trend-warn" x1={0} x2={width} y1={y(warnBelow)} y2={y(warnBelow)} />}
      <path className="trend-line" d={path} />
      <circle className="trend-dot" cx={x(vals.length - 1)} cy={y(last)} r={3} />
    </svg>
  );
}

export function Empty({
  icon: Icon,
  title,
  children,
  action,
}: {
  icon: LucideIcon;
  title: string;
  children?: ReactNode;
  action?: ReactNode;
}) {
  return (
    <div className="empty">
      <Icon size={22} aria-hidden />
      <p className="empty-title">{title}</p>
      {children && <p className="empty-body">{children}</p>}
      {action}
    </div>
  );
}

export function Skeleton({ rows = 3 }: { rows?: number }) {
  return (
    <div className="skeleton" aria-busy="true" aria-label="Loading">
      {Array.from({ length: rows }, (_, i) => (
        <span key={i} style={{ width: `${90 - ((i * 23) % 40)}%` }} />
      ))}
    </div>
  );
}

export function ErrorNote({ children }: { children: ReactNode }) {
  if (!children) return null;
  return (
    <p className="error-note" role="alert">
      {children}
    </p>
  );
}

/** Two-step inline confirm, so destructive actions never need a modal. */
export function ConfirmButton({
  label,
  confirm,
  onConfirm,
  icon,
  variant = "ghost",
  busy,
  size = "sm",
}: {
  label: string;
  confirm: string;
  onConfirm: () => void;
  icon?: LucideIcon;
  variant?: BtnVariant;
  busy?: boolean;
  size?: "sm" | "md";
}) {
  const [asking, setAsking] = useState(false);
  const yes = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (asking) yes.current?.focus();
  }, [asking]);
  if (!asking)
    return (
      <Button variant={variant} size={size} icon={icon} onClick={() => setAsking(true)} busy={busy}>
        {label}
      </Button>
    );
  return (
    <span className="confirm" role="group" aria-label={confirm}>
      <span className="confirm-q">{confirm}</span>
      <Button
        ref={yes}
        variant="danger"
        size="sm"
        onClick={() => {
          setAsking(false);
          onConfirm();
        }}
      >
        Yes
      </Button>
      <Button variant="ghost" size="sm" onClick={() => setAsking(false)}>
        No
      </Button>
    </span>
  );
}

/** A small popover menu that closes on outside click and Escape. */
export function Menu({
  trigger,
  children,
  align = "start",
  side = "below",
}: {
  trigger: (props: { open: boolean; toggle: () => void; id: string }) => ReactNode;
  children: (close: () => void) => ReactNode;
  align?: "start" | "end" | "center";
  /** "above" for triggers at the bottom of the screen, like the phone tab bar. */
  side?: "below" | "above";
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const id = useId();
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    // Focus the first item for keyboard users.
    requestAnimationFrame(() => ref.current?.querySelector<HTMLElement>(".menu [role=menuitem]")?.focus());
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (!open || !["ArrowDown", "ArrowUp"].includes(e.key)) return;
    e.preventDefault();
    const items = Array.from(ref.current?.querySelectorAll<HTMLElement>(".menu [role=menuitem]") ?? []);
    const i = items.indexOf(document.activeElement as HTMLElement);
    const next = e.key === "ArrowDown" ? (i + 1) % items.length : (i - 1 + items.length) % items.length;
    items[next]?.focus();
  };
  return (
    <div className="menu-wrap" ref={ref} onKeyDown={onKeyDown}>
      {trigger({ open, toggle: () => setOpen((o) => !o), id })}
      {open && (
        <div className={`menu align-${align} side-${side}`} role="menu" id={id}>
          {children(() => setOpen(false))}
        </div>
      )}
    </div>
  );
}

export function MenuItem({
  icon: Icon,
  children,
  onSelect,
  hint,
}: {
  icon?: LucideIcon;
  children: ReactNode;
  onSelect: () => void;
  hint?: string;
}) {
  return (
    <button role="menuitem" className="menu-item" onClick={onSelect}>
      {Icon && <Icon size={16} aria-hidden />}
      <span className="menu-item-text">
        <span>{children}</span>
        {hint && <span className="menu-item-hint">{hint}</span>}
      </span>
    </button>
  );
}

// ---------- toasts ----------

type ToastMsg = { id: number; text: string; tone: "good" | "bad" };
let toastId = 0;
const toastListeners = new Set<(t: ToastMsg) => void>();

export function toast(text: string, tone: "good" | "bad" = "good") {
  const t = { id: ++toastId, text, tone };
  toastListeners.forEach((l) => l(t));
}

export function Toasts() {
  const [items, setItems] = useState<ToastMsg[]>([]);
  useEffect(() => {
    const l = (t: ToastMsg) => {
      setItems((xs) => [...xs, t]);
      setTimeout(() => setItems((xs) => xs.filter((x) => x.id !== t.id)), 3200);
    };
    toastListeners.add(l);
    return () => {
      toastListeners.delete(l);
    };
  }, []);
  return (
    <div className="toasts" role="status" aria-live="polite">
      {items.map((t) => (
        <div key={t.id} className={`toast tone-${t.tone}`}>
          {t.text}
        </div>
      ))}
    </div>
  );
}
