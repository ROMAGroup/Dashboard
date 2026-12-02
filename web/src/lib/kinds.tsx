import {
  CalendarDays,
  CircleGauge,
  Flag,
  Info,
  NotebookPen,
  Target,
  Users,
  type LucideIcon,
} from "lucide-react";
import type { Kind } from "../types";

export interface KindMeta {
  label: string;
  plural: string;
  icon: LucideIcon;
  /** Short hint shown in the create menu. */
  hint: string;
}

export const KINDS: Record<Kind, KindMeta> = {
  note: { label: "Note", plural: "Notes", icon: NotebookPen, hint: "Decisions, ideas, things to remember" },
  meeting: { label: "Meeting", plural: "Meetings", icon: Users, hint: "Agenda before, outcomes after" },
  event: { label: "Event", plural: "Events", icon: CalendarDays, hint: "Jams, deadlines, days off" },
  goal: { label: "Goal", plural: "Goals", icon: Target, hint: "Key results update the progress" },
  milestone: { label: "Milestone", plural: "Milestones", icon: Flag, hint: "A point the project must reach" },
  monitor: { label: "Monitor", plural: "Monitors", icon: CircleGauge, hint: "A number to watch over time" },
  info: { label: "Info", plural: "Info", icon: Info, hint: "Structured info, shaped by its type" },
};

export const CREATE_ORDER: Kind[] = ["note", "meeting", "event", "goal", "milestone", "monitor", "info"];

export type Tone = "neutral" | "good" | "warn" | "bad" | "accent" | "muted";

export const STATUS: Record<string, { label: string; tone: Tone }> = {
  not_started: { label: "Not started", tone: "muted" },
  on_track: { label: "On track", tone: "good" },
  at_risk: { label: "At risk", tone: "warn" },
  off_track: { label: "Off track", tone: "bad" },
  done: { label: "Done", tone: "accent" },
  scheduled: { label: "Scheduled", tone: "neutral" },
  cancelled: { label: "Cancelled", tone: "muted" },
  planned: { label: "Planned", tone: "neutral" },
  missed: { label: "Missed", tone: "bad" },
  ok: { label: "In range", tone: "good" },
  warn: { label: "Out of range", tone: "warn" },
  no_data: { label: "No readings", tone: "muted" },
};

export const STATUSES_FOR: Partial<Record<Kind, string[]>> = {
  goal: ["not_started", "on_track", "at_risk", "off_track", "done"],
  meeting: ["scheduled", "cancelled"],
  event: ["scheduled", "cancelled"],
  milestone: ["planned", "done", "missed"],
};

export const TEAM_COLORS = ["ember", "moss", "tide", "iris", "sand", "rose", "slate"] as const;

export const TEAM_KIND_LABEL = { team: "Team", role: "Role", project: "Project" } as const;
