import { useState } from "react";
import { ScrollText } from "lucide-react";
import { diffMarkdown } from "../lib/diffMarkdown";
import type { Body, Regulation, RegulationVersion } from "../types";
import { bodyAndBelow } from "./Motions";
import { Section } from "../components/Page";
import { Markdown } from "../components/Markdown";
import { Badge, Empty, Skeleton } from "../components/ui";

const dateFmt = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short", year: "numeric" });
const day = (iso: string) => dateFmt.format(new Date(iso));

/** Shows what changed between two texts, word by word, with bold as bold. */
export function Changes({ before, after }: { before: string; after: string }) {
  return (
    <p className="diff">
      {diffMarkdown(before, after).map((p, i) => {
        const text = p.strong ? <strong>{p.text}</strong> : p.text;
        if (p.kind === "added") return <ins key={i}>{text}</ins>;
        if (p.kind === "removed") return <del key={i}>{text}</del>;
        return <span key={i}>{text}</span>;
      })}
    </p>
  );
}

export function RegulationsSection({ regulations, bodies, loading }: { regulations: Regulation[]; bodies: Body[]; loading: boolean }) {
  const inForce = regulations.filter((r) => r.status === "in_force");
  const repealed = regulations.filter((r) => r.status === "repealed");
  return (
    <Section title="Regulations">
      {loading ? (
        <Skeleton rows={2} />
      ) : regulations.length === 0 ? (
        <Empty icon={ScrollText} title="No regulations yet">
          The studio's own rules. A body adopts one by passing a motion, and every later change is a motion too.
        </Empty>
      ) : (
        <>
          {inForce.length > 0 && (
            <ul className="role-list">
              {inForce.map((r) => (
                <RegulationItem key={r.id} r={r} bodies={bodies} />
              ))}
            </ul>
          )}
          {repealed.length > 0 && (
            <details className="past-terms decided">
              <summary>Repealed ({repealed.length})</summary>
              <ul className="role-list">
                {repealed.map((r) => (
                  <RegulationItem key={r.id} r={r} bodies={bodies} />
                ))}
              </ul>
            </details>
          )}
        </>
      )}
    </Section>
  );
}

function RegulationItem({ r, bodies }: { r: Regulation; bodies: Body[] }) {
  const maker = bodies.find((b) => b.id === r.body_id);
  const bound = maker ? bodyAndBelow(maker.id, bodies).filter((id) => id !== maker.id) : [];
  const [open, setOpen] = useState(false);
  const current = r.versions[0];
  return (
    <li className="role-item regulation">
      <div className="role-head">
        <span className="reg-number num">R-{r.number}</span>
        <strong>{r.title}</strong>
        {r.status === "repealed" && <Badge tone="muted">Repealed</Badge>}
        <span className="muted num">
          version {current?.version ?? 1} · since {day(current?.effective_at ?? r.adopted_at)}
        </span>
        <span className="grow" />
        <button className="link-btn" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          {open ? "Hide text" : "Read"}
        </button>
      </div>
      {maker && (
        <p className="role-perms">
          Made by {maker.name}. Binds {maker.name}
          {bound.length ? ` and ${bound.map((id) => bodies.find((b) => b.id === id)?.name).join(", ")}` : ""}.
        </p>
      )}
      {open && current && (
        <>
          <Markdown>{current.text}</Markdown>
          <p className="role-perms">
            {r.status === "repealed" && r.repealed_at ? `Repealed on ${day(r.repealed_at)}. ` : ""}
            In effect from {day(current.effective_at)}, by the motion "{current.motion_title}".
          </p>
          {r.versions.length > 1 && (
            <details className="past-terms">
              <summary>Earlier versions ({r.versions.length - 1})</summary>
              <ol className="versions">
                {r.versions.slice(0, -1).map((v, i) => (
                  <VersionChange key={v.version} v={v} prev={r.versions[i + 1]} />
                ))}
              </ol>
            </details>
          )}
        </>
      )}
    </li>
  );
}

function VersionChange({ v, prev }: { v: RegulationVersion; prev: RegulationVersion }) {
  return (
    <li>
      <p className="role-perms">
        Version {prev.version} to {v.version}, {day(v.effective_at)}, by "{v.motion_title}"
        {prev.title !== v.title && `; renamed from "${prev.title}"`}
      </p>
      <Changes before={prev.text} after={v.text} />
    </li>
  );
}
