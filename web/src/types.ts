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
  | "projects.manage"
  | "data.export"
  | "server.status"
  | "governance.manage"
  | "governance.appoint"
  | "governance.propose";

export interface RoleDef {
  key: string;
  name: string;
  description: string;
  permissions: Permission[];
  builtin: boolean;
  locked: boolean;
  user_count: number;
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
}

export interface PermissionDef {
  key: Permission;
  label: string;
  description: string;
}

/** A position someone holds now. */
export interface HeldPosition {
  key: string;
  name: string;
}

/** One person's time in a position. */
export interface Term {
  id: number;
  user_id: number;
  started_at: string;
  /** When it runs out by itself, if it does. */
  ends_at: string | null;
  /** When it ended; null while held. */
  ended_at: string | null;
  how: "appointed" | "motion";
  end_reason: string;
}

/** A named seat people hold for a term. */
export interface PositionDef {
  key: string;
  name: string;
  description: string;
  seats: number;
  permissions: Permission[];
  term_days: number | null;
  archived: boolean;
  /** The body whose members hold these seats, if any. */
  body_id: number | null;
  holders: Term[];
  past: Term[];
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
}

/** A board, council or committee: the people holding its seats vote on motions. */
export interface Body {
  id: number;
  name: string;
  kind: "board" | "council" | "committee";
  description: string;
  /** Share of members who must vote, abstaining included. */
  quorum_pct: number;
  /** 50 means more yes than no; higher is that share of yes and no votes. */
  threshold_pct: number;
  window_days: number;
  /** The body this one sits under; null at the top. */
  parent_id: number | null;
  /** It, or a body below it, has voted, so its place changes only by a motion. */
  parent_by_motion: boolean;
  /** Share of yes votes its regulation motions need (its own process). */
  reg_threshold_pct: number;
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
}

export type MotionKind = "general" | "appoint" | "remove" | "adopt" | "amend" | "repeal" | "move";
export type VoteChoice = "yes" | "no" | "abstain";

export interface Motion {
  id: number;
  body_id: number;
  title: string;
  text: string;
  kind: MotionKind;
  position_key: string | null;
  user_id: number | null;
  term_id: number | null;
  proposer_id: number;
  visibility: "studio" | "body";
  status: "draft" | "open" | "passed" | "failed" | "withdrawn";
  created_at: string;
  opened_at: string | null;
  closes_at: string | null;
  decided_at: string | null;
  quorum_pct: number | null;
  threshold_pct: number | null;
  /** Who could vote when it opened. */
  electorate: number[];
  yes: number;
  no: number;
  abstain: number;
  outcome: string;
  votes: { user_id: number; choice: VoteChoice; at: string }[];
  can_vote: boolean;
  /** What an adopt, amend or repeal motion changes. */
  regulation_id: number | null;
  reg_title: string | null;
  /** The full proposed text (Markdown). */
  reg_text: string | null;
  /** The version an amendment or repeal was written against. */
  reg_base_version: number | null;
  /** What a move motion changes: the body, and the one it goes under (null: a top body). */
  target_body_id: number | null;
  new_parent_id: number | null;
}

export interface RegulationVersion {
  version: number;
  title: string;
  /** Markdown. */
  text: string;
  motion_id: number;
  motion_title: string;
  effective_at: string;
}

/** One of the studio's numbered rules, shown as R-<number>. */
export interface Regulation {
  id: number;
  number: number;
  /** The body that made it. It binds that body and every body below it. */
  body_id: number | null;
  title: string;
  status: "in_force" | "repealed";
  adopted_at: string;
  repealed_at: string | null;
  repealed_by: number | null;
  /** Newest first. */
  versions: RegulationVersion[];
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
  /** The role's permissions plus those of every position held now. */
  permissions: Permission[];
  /** Only the role's: all this person can pass on to others. */
  role_permissions: Permission[];
  teams: Membership[];
  positions: HeldPosition[];
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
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
  positions: HeldPosition[];
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
}

export interface Team {
  id: number;
  name: string;
  kind: "team" | "role" | "project";
  description: string;
  color: string;
  followed_tags: string[];
  members: { user_id: number; role: "lead" | "member" }[];
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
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
  // Lists hold only the start of a long text; the entry itself has all of it.
  body_cut?: boolean;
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
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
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
  children_left_out?: boolean;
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
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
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
  next_try_at?: string | null;
  stuck?: StuckItem[];
}

/** Something Google didn't take. `title` is missing when you can't see the entry. */
export interface StuckItem {
  removal: boolean;
  entry_id: number | null;
  title: string | null;
  attempts: number;
  next_try_at: string;
  error: string;
  /** Tried often enough: it waits until someone fixes it or tries again. */
  parked: boolean;
}

/** One side of the database: what it did and how long people waited for it. */
export interface DbLane {
  done: number;
  refused: number;
  waiting: number;
  average_wait_ms: number;
  longest_wait_ms: number;
  longest_run_ms: number;
}

export interface ServerCounts {
  version: string;
  started_at: string;
  requests: number;
  refused_over_limit: number;
  refused_busy: number;
  errors: number;
  worker_errors: number;
  passwords_waiting: number;
  database: { write: DbLane; read: DbLane | null };
}

// ---------- software health ----------

export type HealthStatus = "passing" | "failing" | "unstable" | "stale" | "pending" | "unknown";
export type CheckState = "passing" | "unstable" | "failing" | "pending" | "missing";

export interface HealthReason {
  code: string;
  effect: "fail" | "unstable" | "info";
  check?: string;
  message: string;
}

export interface TestCounts {
  total: number;
  passed: number;
  failed: number;
  skipped: number;
  flaky: number;
}

export interface CheckEval {
  name: string;
  required: boolean;
  state: CheckState;
  run_id?: number;
  attempt?: number;
  conclusion?: string;
  from_commit?: string;
  introduced_by?: string;
  tests: TestCounts;
  coverage?: number;
  duration_ms?: number;
  flaky: boolean;
  reasons: HealthReason[];
}

export interface Evaluation {
  status: HealthStatus;
  conclusive_status?: HealthStatus;
  healthy: boolean | null;
  commit?: { sha: string; title: string; order_at: string };
  updated_at?: string;
  introduced_by?: string;
  build: HealthStatus;
  tests: TestCounts;
  coverage?: number;
  duration_ms?: number;
  reasons: HealthReason[];
  checks: CheckEval[];
}

export interface ProjectInfo {
  slug: string;
  name: string;
  description: string;
  repo: string;
  default_branch: string;
  branch: string;
  visibility: "public" | "studio" | "team";
  team_id: number | null;
  archived: boolean;
  url: string;
  api: string;
  badges: Record<"health" | "status" | "build" | "tests" | "coverage", string>;
}

export interface HealthDay {
  date: string;
  status: HealthStatus;
}

export interface Uptime {
  healthy_pct: number | null;
  days: HealthDay[];
}

export interface ProjectListItem extends ProjectInfo {
  status: Evaluation;
  uptime: Uptime;
}

export interface ProjectStatus extends Evaluation {
  project: ProjectInfo;
  branch: string;
}

export interface HistoryPoint {
  sha: string;
  title: string;
  order_at: string;
  first_seen: string;
  status: HealthStatus;
  tests: TestCounts;
  coverage?: number;
  duration_ms?: number;
}

export interface HealthEvent {
  id: number;
  at: string;
  kind: string;
  branch: string;
  commit: string | null;
  run_id: number | null;
  title: string;
  detail: Record<string, unknown>;
}

export interface ProjectHistory {
  branch: string;
  days: number;
  uptime: Uptime;
  commits: HistoryPoint[];
  events: HealthEvent[];
  suites: { name: string; group: string; runs: number; failed_runs: number; failures: number; last_failed_at: string | null; avg_duration_ms: number | null }[];
  reliability: { check: string; runs: number; succeeded: number; failed: number; success_pct: number }[];
  flaky: { check: string; test: string; first_seen_at: string; last_seen_at: string; times: number; fixed_at: string | null }[];
  trends: { check: string; points: { sha: string; at: string; duration_ms: number | null; tests: number; failed: number; coverage: number | null }[] }[];
  benchmarks: { name: string; points: { sha: string; at: string; value: number; unit: string; lower_is_better: boolean; check: string }[] }[];
}

export interface RunSummary {
  id: number;
  check: string;
  branch: string;
  attempt: number;
  conclusion: "success" | "failure" | "cancelled";
  provider: string;
  workflow: string;
  job: string;
  ci_run_id: string;
  url: string;
  runner: string;
  event: string;
  verified: boolean;
  auth: "oidc" | "token";
  actor: string;
  received_at: string;
  duration_ms: number | null;
  tests: TestCounts;
  coverage: number | null;
  warnings: number;
  errors: number;
  commit: string;
}

export interface CommitDetail extends Evaluation {
  project: ProjectInfo;
  branch: string;
  branches: string[];
  sha: string;
  title: string;
  author: string;
  first_seen_at: string;
  is_latest: boolean;
  newer_commit: string | null;
  runs: RunSummary[];
}

export interface SuiteReport {
  name: string;
  group?: string;
  tests: number;
  passed: number;
  failed: number;
  skipped: number;
  duration_ms?: number;
  failures?: { test: string; message?: string; file?: string; line?: number }[];
  flaky?: string[];
}

export interface RunDetail extends RunSummary {
  project: ProjectInfo;
  commit_title: string;
  suites: SuiteReport[] | null;
  benchmarks: { name: string; value: number; unit: string; lower_is_better: boolean; baseline: number | null }[];
  coverage_detail: { lines: number; branches?: number } | null;
  security: { tool: string; critical: number; high: number; medium: number; low: number }[] | null;
  diagnostics: { errors: number; warnings: number; samples?: string[] } | null;
  details_purged_at: string | null;
  tool: string | null;
}

export interface ProjectToken {
  id: number;
  name: string;
  scope: "ingest" | "read";
  created_at: string;
  last_used_at: string | null;
  revoked_at: string | null;
  created_by: string | null;
}

export interface ProjectSettings {
  project: ProjectInfo;
  description: string;
  repo_verified: boolean;
  policy: Record<string, unknown>;
  default_policy: Record<string, unknown>;
  badge_key: string | null;
  tokens: ProjectToken[];
  oidc_audience: string;
  ingest_url: string;
  /** Goes up with every edit. Send it back as `expected_version`. */
  version: number;
}

// Agent scoreboard (server/src/agents.rs, sent by AgentEvals)
export type AgentPrState = "merged" | "closed" | "open";
export type AgentCi = "success" | "failure" | "pending" | "none";

export interface AgentGroup {
  repo?: string;
  agent: string;
  model?: string;
  prs: number;
  merged: number;
  closed_unmerged: number;
  open: number;
  held_up: number;
  held_up_rate: number | null;
  settled: number;
  held_up_rate_settled: number | null;
  reverted: number;
  fixed_up: number;
  merged_not_green: number;
  merged_without_ci: number;
  green_first_try_rate: number | null;
  median_hours_to_merge: number | null;
  median_lines_changed: number | null;
  ci_minutes: number;
  ci_minutes_per_merged: number | null;
}

export interface AgentPr {
  repo: string;
  number: number;
  title: string;
  url: string;
  agent: string;
  model: string;
  task: string;
  state: AgentPrState;
  created_at: string;
  merged_at: string | null;
  hours_to_merge: number | null;
  commits: number;
  additions: number | null;
  deletions: number | null;
  changed_files: number | null;
  ci: AgentCi;
  ci_red_runs: number;
  ci_minutes: number;
  reverted_by: string;
  fixups: number[];
  held_up: boolean | null;
  settled: boolean;
}

export interface AgentScoreboard {
  schema: string;
  generated_at: string;
  org: string;
  window_days: number;
  repos: string[];
  skipped_repos: string[];
  settle_days: number;
  groups: AgentGroup[];
  by_repo: AgentGroup[];
  prs: AgentPr[];
  not_measured: string[];
}

export interface AgentScoresResponse {
  configured: boolean;
  received_at: string | null;
  source: string | null;
  scoreboard: AgentScoreboard | null;
}

// ---------- SourceControl analysis (docs/sourcecontrol.md) ----------

export type ScLevel = "ok" | "stale" | "warning" | "problem";
export type ScCheck = "ok" | "failed" | "not_run";

export interface ScFinding {
  level: ScLevel;
  code: string;
  text: string;
}

export interface ScRepo {
  name: string;
  branches: number;
  commits: number;
  objects: number;
  store_bytes: number;
  last_commit_at?: string;
  fsck: ScCheck;
  journal: ScCheck;
  leaks?: number;
  changed_files?: number;
  merging?: boolean;
  has_remote?: boolean;
  ahead?: number;
  behind?: number;
  locks?: number;
}

export interface ScService {
  uptime_seconds?: number;
  clients?: number;
  window_seconds?: number;
  requests?: number;
  errors?: number;
  p95_ms?: number;
  tls_expires_at?: string;
  last_backup_at?: string;
}

export interface ScNode {
  kind: "instance" | "server";
  id: string;
  name: string;
  /** Null for signed-out readers of a public project. */
  person: string | null;
  sc_version: string;
  os: string;
  first_seen_at: string;
  last_seen_at: string;
  generated_at: string;
  level: ScLevel;
  findings: ScFinding[];
  repos: ScRepo[];
  disk: { total_bytes: number; free_bytes: number } | null;
  service: ScService | null;
  not_measured: string[];
}

export interface ScCounts {
  total: number;
  active: number;
  ok: number;
  stale: number;
  warning: number;
  problem: number;
}

export interface ScSplit {
  name: string;
  instances: number;
  servers: number;
}

export interface ScProduct {
  latest_version: string | null;
  instances: ScCounts;
  servers: ScCounts;
  versions: ScSplit[];
  os: ScSplit[];
  issues: { code: string; nodes: number }[];
  on_latest_pct: number | null;
}

export interface ScSummary {
  project: { slug: string; name: string; repo: string };
  generated_at: string;
  ci: Evaluation;
  product: ScProduct;
  instances: ScNode[];
  servers: ScNode[];
  rules: Record<string, number>;
}

export interface ScHistoryPoint {
  received_at: string;
  sc_version: string;
  commits: number;
  store_bytes: number;
  changed_files: number;
  ahead: number | null;
  behind: number | null;
  disk_free_bytes: number | null;
}

export interface ScNodeDetail extends ScNode {
  latest_version: string | null;
  history: ScHistoryPoint[];
}
