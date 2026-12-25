# Architecture

```
browser ──HTTPS──> reverse proxy ──> dashboard-server (axum)
                                      ├─ /api/*        JSON API (cookie session + CSRF header)
                                      ├─ /feed/*.ics   per-user calendar feed
                                      ├─ /v1/*         software health API + CI ingest
                                      ├─ /{kind}/*.svg health badges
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

The number of an entry, a team or an info type is given once: links, open pages,
calendar apps and history rows outlive what they point at. SQLite alone would
give the newest one's number again after it is deleted, so inserts take theirs
from `db::NEXT_ENTRY`, `NEXT_TEAM` or `NEXT_INFO_TYPE`, which also count what the
history names. Whatever deletes an entry or a team for good has to log its number.
A restore starts new entries and teams 10,000 further on, because the copy
doesn't know what was made after it.
Comments, readings, invites and projects are in no such history and take theirs
from the clock (`db::next_by_clock`). Teams made before this can have a deleted
one's number, so members see a team's private history only from after the team
was made (`routes/activity.rs`); who sees every team's entries sees all of it.

## Software health
A module inside the same server (`server/src/health/`), not a separate service:
`policy` (per-project rules), `engine` (pure: commits in, status out; knows
nothing about HTTP or SVG), `badge` (deterministic SVG from a status),
`oidc` (GitHub token verification), `store` (SQL), `routes`. The report format
lives in `crates/health-report`, shared with the `crates/dashboard-report`
uploader that `report-action/` builds. Tables: `projects`, `project_tokens`,
`commits`, `runs` (immutable; one per provider run, attempt and check),
`run_suites`, `run_benchmarks`, `flaky_tests`, `health_events`,
`branch_state`, `oidc_replay`. Status is recomputed from stored runs on each
report, so changing a policy re-judges history. No Redis or Postgres: SQLite
handles a studio's CI volume comfortably. Details: docs/software-health.md.

## Org model
People (`users`), teams (`teams`, `team_members`), roles and permissions,
and software-health projects follow ROMA's
[org model](https://github.com/ROMAGroup/About/blob/main/org-model.md).
Its closed sets (visibility, team kind, lead or member) are enums in
`server/src/model.rs`; the database and JSON keep the same lowercase strings,
so no migration was needed. Activity rows have an extra `admin` level that is
not a record visibility and stays text.

## Access rules
- Roles are named sets of permissions (`auth::PERMISSIONS`: add entries, edit
  any entry, archive, see every team's private entries, delete for good,
  comment, log readings, manage teams, people and roles, info types, Google,
  export). Admin (always everything), Member and Viewer are built in; people
  with "manage people and roles" add more in Settings > Roles. Code checks
  permissions, never role names. Nobody can grant a permission their own
  role lacks (`CurrentUser::can_pass_on`; `/api/auth/me` sends the list as
  `role_permissions`).
- Positions (`positions`, `position_terms`) are seats held for a term. A
  person's permissions are their role's plus those of every position they
  hold now (`auth::load_user`); a term counts while `ended_at` is empty and
  `ends_at` is empty or still ahead, so a set term ends by itself with no
  job. A seat's powers can be used but not passed on, or they would outlive
  the term. So creating or filling a position needs every permission it
  grants from the person's role, and so does saving one, for the
  permissions it is saved with. Emptying, archiving or changing one needs
  the permissions it grants already, by role or seat (`ensure_holds`):
  taking permissions away from a position hands nothing on. (The app is
  stricter: it shows Edit only when the role has them all.) For roles
  (create, change, delete, give, take) only the person's role counts.
  Terms are never deleted; deactivating an account ends its terms. Who
  holds what is studio-wide, and so is its history.
- Members of a body can vote anyone into its seats, so directly deciding
  who votes there or how votes count needs a role with every permission
  its seats grant, archived seats included (`positions::ensure_can_seat`).
  That covers appointing to it, ending someone else's term on it, moving a
  held seat on or off, deactivating a member, changing its quorum, yes
  shares or days to vote. Appointing the studio lead, who has the casting
  vote on any body they join, or moving that seat to another body, needs it
  for every body (`ensure_can_choose_lead`). A motion fills or
  empties a seat only while the seat is still on the body that voted. A
  reset link opens the account, so it needs the same for each body the
  target sits on, and the target's role and seats
  (`users::ensure_can_enter`, checked when the link is made and again when
  it is used, against its maker's role then). An invite is checked again the
  same way, and either link ends when its maker is deactivated or may no
  longer manage people (`account::usable_invite`). Anyone may step down from
  their own seat. Nobody can be locked out by this: the last active admin
  can't be demoted or deactivated, and Admin's role has everything.
- Bodies and motions (`bodies`, `motions`, `votes`; `routes/motions.rs`).
  A position with a `body_id` is a seat on that body; its current holders
  are the members. Opening a motion copies the body's quorum, threshold and
  members onto it, so later rule or seat changes never touch an open vote.
  `motions::decide` is the pure rule (quorum counts abstentions; 50 means
  more yes than no; removals need at least 67; a simple-majority tie goes
  the way of the studio lead's own vote). `motions::settle` runs before
  every motion read and write and closes motions whose window ended or
  that everyone has voted on, applying seat changes in the same
  transaction, so there is no background job. Drafts are the proposer's
  alone; `visibility = 'body'` motions are seen only by the proposer and
  members, and history names them only as "A members-only motion". A body's
  founding members are appointed directly; after its first motion opens,
  its seats change only by motion (stepping down is always allowed).
- Regulations (`regulations`, `regulation_versions`;
  `routes/regulations.rs`) are the studio's numbered rules (R-1, R-2...),
  readable by everyone signed in. There is no write endpoint: an adopt,
  amend or repeal motion carries the full new text (`reg_title`, `reg_text`)
  and the version it was written against (`reg_base_version`), needs at
  least two thirds, is always studio-wide, and `regulations::apply` adds the
  version or marks the rule repealed in the transaction that records the
  result. An amendment whose base is no longer current fails rather than
  overwrite a newer version. Numbers are never reused; versions are never
  changed or deleted. The page shows word-level changes between versions
  (`web/src/lib/diff.ts`).
- Bodies can sit under one other body (`bodies.parent_id`, no loops, at
  most 10 deep). A higher body can change a lower one's regulations, so
  once a body has opened a motion, the chain above it changes only by
  motion: `motions::ensure_direct_move` refuses a direct move of it or of
  any body above it, in or out. A `move` motion does it instead
  (`target_body_id`, `new_parent_id`; null is the top). While one is
  open, its destination and the bodies above that can't be moved
  directly either; their own motions still can, as they could after it.
  `motions::check_move`, run when it is proposed and again when it takes
  effect, lets a body move itself or a body below it, but not out from
  under a body above the one voting. It needs the higher of the body's
  two thresholds, because a move can let another body amend its
  regulations. Each body's founding members are still appointed
  directly, so whoever fills a higher body that hasn't voted gets a say
  over a lower one that has. Each body sets `reg_threshold_pct`, its own rule for
  regulation motions (default 67). A regulation's `body_id` is the body
  that adopted it; it binds that body and every body below.
  `motions::at_or_above` decides who may amend or repeal: the owning body
  or one above it, checked when the motion is proposed and again when it
  takes effect.
- Visibility: `studio` (everyone) or `team` (that team's members and admins).
  Health projects can also be `public` (readable without signing in).
  `auth::visibility_sql` is the single filter used by every read path.
- Team views ("lenses"): entries assigned to the team, plus entries tagged with
  any tag the team follows. A lens filters; it never grants access.

## Signing in under attack
`auth::LoginLimiter` counts an attempt before its password is checked and
takes it back only when the password was right, so many at once get no extra
tries. The counts live in memory and cover 15 minutes:

| Counted per | Most |
|---|---|
| account and network (an IPv4 address or an IPv6 /64) | 8 |
| network, over all accounts | 20 |
| account and IPv6 /48, which one customer may have to themselves | 24 |
| IPv6 /48, over all accounts | 60 |
| account, from everywhere | 100 |

Signing in by any way (setup, an invite, a reset link, a password) makes the
browser and its network known to that account (`known_places`, hashes only).
A known browser carries a random cookie, stays known for 180 days and has a
count of its own: 8, and no other limit. A known network, for 14 days, skips
the last three rows. So strangers can't lock someone out where they signed in
before, also after a restart. **They can keep a new browser on a new network
out**, for as long as they keep 100 tries per 15 minutes coming from at least
five customers' networks. Changing or resetting the password, signing out
everywhere and deactivating the account forget every place.

`passwords::PasswordWork` hashes at most four at a time (half the cores) off
the database connection. 32 may wait, for five seconds at most; past that the
answer is 503 with `Retry-After`. Known places have a second 32, so strangers
can't fill the queue for them. An attempt told to come back doesn't count for
the account, only for the network it came from.

## Connections, requests and stopping
`serve::run` accepts connections itself, on hyper, because `axum::serve` sets
no limits. At most 512 at once, and 100 from one network when no proxy is
trusted; more are closed at once. A request's head must arrive in 15 seconds,
which is also how long an idle connection stays. Behind a trusted proxy both
are 150 seconds, so the proxy is the one to close connections it keeps. A
client that takes nothing of its answer for 30 seconds is cut off. The system
buffers 128 KB of an answer, so someone reading less than about 7 KB a second
can look like that too.

Behind a proxy all connections are the proxy's, so `serve::share` limits
requests: 448 at once, 100 from one network, and 503 with `Retry-After` past
that. A request holds its place until its answer is read. Its body has 15
seconds to arrive, and the whole request 30 to be answered. `/api/health` and
`/api/ready` are answered whatever else is going on. For both limits an IPv6
/48 is one network.

Ctrl-C and SIGTERM (on Windows also closing the window and shutting down) stop
new connections, give running requests 20 seconds, tell the background work to
stop, and move the write-ahead log into the database file. A second signal
ends the program at once.

## Reaching the database
`db.read` runs on a connection that can't write (`query_only`), inside one
transaction, so everything it reads is from one moment. `db.call` runs on the
one connection that writes; its transactions take the write lock when they
start. Each has a queue: past 256 waiting, or five seconds in it, the answer is
503 with `Retry-After`. When a client hangs up, what it had queued never runs
and a read that is running stops. Past 16 MB the write-ahead log is emptied
after a write, which waits up to a second for a moment when nobody reads; one
long read, such as an export, puts that off, and the log says so. A new handler
that only reads uses `read`; the tests' in-memory database refuses writes there
too.

Whoever isn't signed in (`health::public::Strangers`) gets 240 requests a
minute per network (an IPv4 address or an IPv6 /48) for public projects, badges
and calendar feeds. Past that a made-up token or session isn't even looked up; one that was right before is.
For projects and badges strangers use one connection at a time, and share one
copy of the project list and of each project's verdict; a calendar feed is its
owner's, so it waits for nobody. A copy is dropped as soon as anything is
written (`db.version`), so a project made private is gone with the next
request, and after five seconds in any case.

Lists send the first 2,000 characters of each text and `body_cut`, and stop at
their limit or 4 MB with the header `x-roma-left-out`, which the web app shows
(`LeftOut`). An entry's parts say `children_left_out`, and a calendar feed puts
an event on today. Opening an entry sends all of its text; saving only the
start of a longer one is refused, marked or not. An export is written while it
is sent, on a connection of its own, one at a time.

## Copies and migrations
`backup.rs` copies with SQLite's own backup, in one step, so a copy is from
one moment; it is written under another name first and read back in full.
What a killed copy left is cleared by the next. A database that is a link stays
one: everything that belongs to it is beside the real file.
Before a migration, `Db::open` puts a copy in `backups/` beside the database.
`schema_migrations` keeps each migration's checksum, and the app refuses a
database that is newer than it or was made by a changed migration. Shipped
migrations are pinned in `tests/backup.rs`. The files are the app's alone
(0600, a new folder 0700).

## Sending to Google
What waits is read from the entries themselves: those whose `google_version`
isn't their `version`, a counter that a trigger raises on every change.
`google_queue.rs` holds what failed (`google_failures`): each item has its own
tries and a doubling wait with some chance in it, so a bad one holds up
nothing. Only one that Google keeps calling wrong is parked, and never one that
has to leave Google. Trouble with Google itself (signed out, a limit used up,
no answer) stops the sync, blames no item, and makes the schedule wait. A
refusal that may mean one event or the whole calendar stops it too, and only
that event waits, so the next sync begins with another. An event's id is ours and written down
before it is sent. Asking for a sync while one waits to start joins it.

## Watching the server
`watch.rs`: `/api/health` is liveness and touches nothing; `/api/ready` reads
three tables and writes one row through the same queues as everyone, keeps
its answer five seconds and says nothing but yes or no. Counters live in
memory and go to people with `server.status`. Background work reports errors
with `Watch::worker_failed`, never `let _ =`.

## Writes and history
Each write runs in one SQLite transaction with its `activity` row (`db.write`,
or a transaction inside `db.call`; `tests/atomic.rs` tries every route). Edits send
`expected_version`, the `version` the form was opened with; a stale edit gets
409 so two people can't silently overwrite each other. Entries, teams, roles,
people, info types, positions, bodies and projects have one, and triggers
raise it, so a change by any other way in counts too. A new column people can
edit goes in its table's trigger. A request without it is saved as it is, for
scripts; `expected_updated_at` still works for tabs opened before, and a
trigger keeps an entry's `updated_at` from ever repeating or going back.
Archive hides; purge (admin) deletes and redacts the
title in history. Sign-ins, wrong passwords (one row per account every five
minutes, `access_log.rs`), full exports, feed links and signing out everywhere
are `access.*` rows, marked `admin`; `/api/activity` leaves them out unless
asked (`access=true`). They hold no address, token or anything typed. A wrong
password has no actor: `about_id` says whose account it was for, and filtering
by that person finds it. History rows marked `admin` (accounts, invites,
settings, projects) show only to people with "manage people and roles"; seeing
every team's entries does not include them.

## Frontend
- `api.ts`: fetch wrapper (adds the CSRF header), a small shared query cache,
  `invalidate()` after every write.
- `context.tsx`: current user, teams, the lens, and opening entries. The open
  entry lives in the URL (`?e=42`, `?new=goal`), so links and Back work.
- One `EntryPanel` drawer shows, edits and creates every kind.
- `Palette` (Ctrl/Cmd K) searches and runs commands.

## Speed at studio scale
Measured on three years of made-up studio data (10,000 entries, 20
monitors with a reading every three hours: 175,000 readings, 150,000
history rows), release build, Linux cloud container:
- Every list that shows monitors fetched their latest readings with a
  window over all readings: 107 ms per request, growing with age. Each
  monitor's newest readings are now one indexed lookup: under 1 ms for 20
  monitors. The overview went from about 130 ms per API call to about 13 ms.
- One connection writes and two to four only read (see below), so a slow
  read no longer delays a write or the reads beside it. Keep queries indexed
  all the same: past four slow ones, everybody waits.
- A team's history used one `team_id = ? OR entry_id IN (followed tags)`
  query. SQLite answered it by walking the whole table newest first, so a
  team with little history read every row: 10-12 ms at 150,000 rows. The
  two halves are now separate queries merged by id. The team half walks
  the `activity(team_id, id)` index and the tag half walks
  `activity(entry_id)`, each stopping at the page size: 0.12 ms. The cost
  moved to teams that follow tags on entries with a long history. The tag
  half sorts all of those entries' rows: 1.9 ms (was 0.3 ms) for a tag on
  2,000 entries with 30,000 history rows. A busy team went from 0.07 to
  0.19 ms.
- The plain index alone was not enough. It worked only once `ANALYZE` had
  run, which the server never does. Without it, a busy team's history went
  from 0.09 ms to 27 ms. Queries that need an index to stay fast should not
  depend on the planner's statistics.
