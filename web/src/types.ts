export type Kind = "note" | "info" | "meeting" | "event" | "goal" | "monitor" | "milestone";
export type Permission =
  | "entries.create"
  | "entries.edit"
  | "entries.archive"
  | "entries.view_all"
  | "entries.delete"
  | "comments.add"
  | "readings.log"
  | "teams.manage"
  | "people.manage"
  | "info_types.manage"
  | "integrations.manage"
  | "data.export";

export interface RoleDef {
  key: string;
  name: string;
  description: string;
  permissions: Permission[];
  builtin: boolean;
  locked: boolean;
  user_count: number;
}

export interface PermissionDef {
  key: Permission;
  label: string;
  description: string;
}

export interface Membership {
  team_id: number;
  role: "lead" | "member";
}

export interface Me {
  id: number;
  email: string;
  name: string;
  title: string;
  /** Role key; see RoleDef. */
  role: string;
  role_name: string;
  permissions: Permission[];
  teams: Membership[];
}

export interface User {
  id: number;
  name: string;
  email: string;
  title: string;
  role: string;
  disabled: boolean;
  last_login_at: string | null;
  created_at: string;
}

export interface Team {
  id: number;
  name: string;
  kind: "team" | "role" | "project";
  description: string;
  color: string;
  followed_tags: string[];
  members: { user_id: number; role: "lead" | "member" }[];
}

export interface ChecklistItem {
  text: string;
  done: boolean;
  owner?: number | null;
}

export interface Reading {
  id: number;
  value: number;
  note: string;
  at: string;
}

export interface Entry {
  id: number;
  kind: Kind;
  title: string;
  body: string;
  date_start: string | null;
  date_end: string | null;
  all_day: boolean;
  status: string;
  progress: number | null;
  pinned: boolean;
  visibility: "studio" | "team";
  team_id: number | null;
  info_type_id: number | null;
  parent_id: number | null;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  data: Record<string, any>;
  tags: string[];
  source: "dashboard" | "google";
  synced_to_google: boolean;
  created_by: number | null;
  created_by_name: string | null;
  created_at: string;
  updated_by_name: string | null;
  updated_at: string;
  archived_at: string | null;
  readings: Reading[];
  comment_count: number;
  can_edit: boolean;
}

export interface Comment {
  id: number;
  body: string;
  created_at: string;
  user_id: number | null;
  user_name: string | null;
  can_delete: boolean;
}

export interface Activity {
  id: number;
  at: string;
  actor_id: number | null;
  actor_name: string | null;
  action: string;
  entry_id: number | null;
  entry_kind: string | null;
  entry_title: string;
  team_id: number | null;
  detail: string;
}

export interface EntryDetail {
  entry: Entry;
  comments: Comment[];
  children: Entry[];
  history: Activity[];
}

export type FieldType = "text" | "longtext" | "number" | "date" | "url" | "select" | "checkbox" | "person";

export interface FieldDef {
  key: string;
  label: string;
  type: FieldType;
  options: string[];
  required: boolean;
}

export interface InfoType {
  id: number;
  name: string;
  description: string;
  fields: FieldDef[];
  entry_count: number;
}

export interface Meta {
  studio_name: string;
  version: string;
  google_configured: boolean;
  needs_setup: boolean;
}

export interface GoogleStatus {
  configured: boolean;
  connected: boolean;
  calendar_id?: string;
  last_sync_at?: string | null;
  account_email?: string;
  last_error?: string | null;
  connected_at?: string;
}
