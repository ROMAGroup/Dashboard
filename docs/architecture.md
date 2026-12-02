# Architecture

```
browser ──HTTPS──> reverse proxy ──> dashboard-server (axum)
                                      ├─ /api/*        JSON API (cookie session + CSRF header)
                                      ├─ /feed/*.ics   per-user calendar feed
                                      ├─ /*            web/dist (React app)
                                      ├─ SQLite (one file, WAL, FTS5 search)
                                      └─ background Google Calendar sync
```

## Why this stack
- **Rust server** (axum, tokio, rusqlite): the Handbook default, and the part
  that guards private data. One static binary, no runtime to patch.
- **SQLite**: a studio of this size never needs a database server. One file to
  back up. FTS5 gives fast full-text search.
- **React + TypeScript + Vite** for the UI: the most mature tooling for a
  polished, accessible web app. Rust UI frameworks (Leptos, Dioxus) are viable
  but slower to build good UI with today, and the UI skills target this stack.
- No CSS framework: hand-written CSS on design tokens keeps the bundle small
  and the CSP strict.

## Data model
One `entries` table holds every kind (note, meeting, event, goal, milestone,
monitor, info) with shared columns (title, body, dates, status, team,
visibility, tags, pin) and a `data` JSON column whose allowed keys are checked
per kind on the server. Supporting tables: `readings` (monitor values),
`comments`, `activity` (append-only history), `teams`, `team_members`,
`roles`, `info_types` (admin-defined fields), `invites` (also used for password reset
links), `sessions`, `google_sync`.

## Access rules
- Roles are named sets of permissions (`auth::PERMISSIONS`: add entries, edit
  any entry, archive, see every team's private entries, delete for good,
  comment, log readings, manage teams, people and roles, info types, Google,
  export). Admin (always everything), Member and Viewer are built in; people
  with "manage people and roles" add more in Settings > Roles. Code checks
  permissions, never role names. Nobody can grant a permission they lack.
- Visibility: `studio` (everyone) or `team` (that team's members and admins).
  `auth::visibility_sql` is the single filter used by every read path.
- Team views ("lenses"): entries assigned to the team, plus entries tagged with
  any tag the team follows. A lens filters; it never grants access.

## Writes and history
Each write runs in one SQLite transaction with its `activity` row. Edits send
`expected_updated_at`; a stale edit gets 409 so two people can't silently
overwrite each other. Archive hides; purge (admin) deletes and redacts the
title in history.

## Frontend
- `api.ts`: fetch wrapper (adds the CSRF header), a small shared query cache,
  `invalidate()` after every write.
- `context.tsx`: current user, teams, the lens, and opening entries. The open
  entry lives in the URL (`?e=42`, `?new=goal`), so links and Back work.
- One `EntryPanel` drawer shows, edits and creates every kind.
- `Palette` (Ctrl/Cmd K) searches and runs commands.
