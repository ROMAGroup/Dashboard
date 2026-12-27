# Dashboard

ROMA's internal studio app. People add notes, meetings, events, goals,
milestones, things to monitor and structured info; everyone sees it combined in
an overview, timeline, calendar and history, and each team, role or project
gets a filtered view of what is relevant to it. The repo is public. It holds the
app and its server code only: the live server, its data, config and secrets run
elsewhere and never enter the repo.

How ROMA works: read
https://github.com/ROMAGroup/DevelopmentHandbook/blob/main/AGENTS.md first. It is
enough to start, and says when to open more. This file adds to it.
Only this file holds agent instructions here; `CLAUDE.md` and `GEMINI.md`
import it.

## Build and test
```sh
# Each block runs from the repo root.
# server (Rust: the version in rust-toolchain.toml)
cd server
cargo fmt --check && cargo clippy --all-targets -- -D warnings && ../scripts/test.sh
# (cargo test, with several test programs at once)

# shared crates: report format and the dashboard-report uploader
for c in crates/health-report crates/dashboard-report; do
  (cd $c && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test)
done

# web (Node 20+)
cd web
npm ci
npm run check   # TypeScript, strict
npm test        # vitest
npm run build   # writes web/dist
npm audit --audit-level=high   # CI fails on high-severity advisories
```
Run it locally with fake data:
```sh
cd server
export DASHBOARD_DATABASE=/tmp/roma-demo.sqlite3 DASHBOARD_COOKIE_SECURE=false \
       DASHBOARD_PUBLIC_ORIGIN=http://localhost:8080 DASHBOARD_WEB_DIR=../web/dist
cargo run -- seed-demo   # prints fake logins, once
cargo run                # http://localhost:8080
```
CI runs the same commands. On a PR it skips the server job when nothing under
`server/`, `crates/health-report/` or `.github/` changed, nor
`rust-toolchain.toml` or `scripts/test.sh`, and the web job when
nothing under `web/`, `scripts/` or `.github/`, nor the demo data in
`server/src/sourcecontrol/seed.rs`, changed; `main` always runs everything.
Slow jobs fail the run: handbook
[speed.md](https://github.com/ROMAGroup/DevelopmentHandbook/blob/main/standards/speed.md).

For frontend work, run `npm run dev` in `web/` too (Vite on :5173 proxies the
API) and set `DASHBOARD_PUBLIC_ORIGIN=http://localhost:5173` on the server.

## Layout
| Path | What to know |
|------|--------------|
| `server/` | axum and SQLite. `server/migrations/`: applied in order on start; never edit a shipped one, add a new file. |
| `web/` | React and TypeScript: `pages/`, `components/`, `styles/` (tokens, then base, then app). |
| `web/src/guide/`, `web/public/guide/` | The in-app guide and its pictures ("Usage guide" below). |
| `crates/`, `report-action/` | The health report format, its CI uploader, and the Action that runs it. |
| `docs/` | [Architecture](docs/architecture.md), [software health](docs/software-health.md), [agent scoreboard](docs/agent-scoreboard.md), [SourceControl](docs/sourcecontrol.md), Google and deploys: the design of the part you change. |
| `PRODUCT.md`, `DESIGN.md` | Who the app is for and how it looks. Read before a UI change. |

## Repo-specific rules
- **No real data, ever.** No real names, emails, calendar contents, hostnames or
  keys in code, tests, fixtures, screenshots or docs. Use `studio.example` and
  the fake people in `server/src/seed.rs`. The repo is public.
- **Config comes from environment variables** (`.env.example` lists them).
  Never add a default credential, a default secret key or a committed `.env`.
- **Every API change keeps the access rules.** Entries are `studio` or `team`
  visibility; only `auth::visibility_sql` and `auth::can_view` decide who sees
  what. New queries go through them. Add an API test for any new rule.
- **Permissions, not role names.** Check `user.can("…")` / `can("…")`, never a
  role key. New abilities get a new key in `auth::PERMISSIONS` (and the
  `Permission` type in `web/src/types.ts`), and nobody may grant a permission
  their role doesn't have: check grants with `can_pass_on`, not `can`.
- **Health reports stay summaries.** Never store full logs or environment
  variables; new report fields go through `health-report`'s `sanitize` and
  `validate`, with limits. The engine stays pure (no SQL, HTTP or SVG). Health
  project reads go through `Viewer` + `can_view`; private projects 404.
- **History is append-only.** Write through `activity::log`; never update or
  delete activity rows except the purge redaction that already exists.
- **The installed app never stores studio data.** `web/public/sw.js` only
  caches the app's own files; `/api`, `/feed`, `/v1` and badges always go to
  the network, so nothing private stays on a phone. Keep it that way. Icons come
  from `web/public/icons/app-icon.svg` via `node scripts/make-icons.mjs`.
- **The CSP stays strict** (`script-src 'self'`, no inline scripts or styles in
  HTML). Do not loosen it to make a library work; pick another library.
- **No Python** (studio lead, 2026-12-18): no Python source, notebooks,
  packaging files or scripts, and no Python in workflows or tooling. CI's
  `no-python` job (`scripts/no-python.sh`) fails on the files; nothing
  checks workflow steps yet, so don't add them.

## Usage guide
The guide people read under **Help** is Markdown in `web/src/guide/`, read in
order. Any change to what people see or do updates it in the same PR: edit the
chapter that covers it and retake its pictures with `scripts/guide-shots.sh
[<shot-name>]` (new ones go in `SHOTS` in `web/scripts/guide-shots.mjs`).
Write for someone on their first day: plain words, no code terms ("the panel on
the right", not "drawer"), basics first, a picture where it shows more.
CI checks the pictures and fails a PR that changes pages or components without
the guide; the label `guide not needed` is for when nothing visible changed.
The script takes them at a fixed date (its `now`) on Linux, so a picture that
changed means the app or the demo data did; pictures taken on another system
show that day's date, so don't commit those.
After a merge a workflow retakes every picture and, if any changed, pushes
`bot/guide-screenshots`. Actions may not open pull requests here, so open that
one yourself, then review and merge it like any other.

## UI work
`PRODUCT.md` and `DESIGN.md` win over any skill. The vendored
`.claude/skills/impeccable/` is used as instructions, in its Operate mode:
start from its `SKILL.md` and `reference/operate.md`, and use
`reference/craft-floor.md` while editing UI code. Its launcher isn't vendored,
so skip the commands that need it (listed in its `VENDORED.md`).

Look at the result before calling it done: run the server on `seed-demo` data
and take Playwright screenshots at 1440x900 and phone size, light and dark,
with no CSP errors in the console.

Update the skill only by copying its Markdown as its `VENDORED.md` says, and
read the diff for anything that runs code. Never add its `scripts/`, hooks or
`settings.json`. Another design skill needs the studio lead's yes.

## In the PR
Call out changes to auth, roles, visibility, CSRF, cookies or the CSP under
"Security".
