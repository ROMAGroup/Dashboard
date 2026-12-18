# Dashboard

ROMA's internal studio app. People add notes, meetings, events, goals,
milestones, things to monitor and structured info; everyone sees it combined in
an overview, timeline, calendar and history, and each team, role or project
gets a filtered view of what is relevant to it. The repo is public. It holds the
app and its server code only: the live server, its data, config and secrets run
elsewhere and never enter the repo.

Org context: https://github.com/ROMAGroup/About/blob/main/AGENTS.md
How to work: https://github.com/ROMAGroup/DevelopmentHandbook/blob/main/AGENTS.md
Cross-repo rules: https://github.com/ROMAGroup/About/blob/main/working-across-repos.md

This file is the single source of truth for agent instructions here.
`CLAUDE.md` and `GEMINI.md` only import it.

## Build and test
```sh
# Each block runs from the repo root.
# server (Rust, stable)
cd server
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test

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
`server/`, `crates/health-report/` or `.github/` changed, and the web job when
nothing under `web/` or `.github/` changed; `main` always runs everything. Slow
jobs fail the run: handbook
[speed.md](https://github.com/ROMAGroup/DevelopmentHandbook/blob/main/standards/speed.md).

For frontend work, run `npm run dev` in `web/` too (Vite on :5173 proxies the
API) and set `DASHBOARD_PUBLIC_ORIGIN=http://localhost:5173` on the server.

## Layout
| Path | What goes there |
|------|-----------------|
| `server/src/` | axum server: auth, roles, positions, bodies, motions and regulations, entries, teams, history, ICS feed, Google sync. |
| `server/migrations/` | SQL migrations, applied in order on start. Never edit a shipped one; add a new file. |
| `server/src/agents.rs` | Agent scoreboard: OIDC upload from AgentEvals, validation, `/api/agents`. See `docs/agent-scoreboard.md`. |
| `server/src/health/` | Software health: policy, pure engine, badges, OIDC, store, `/v1` routes. See `docs/software-health.md`. |
| `server/src/sourcecontrol/` | SourceControl analysis: snapshot ingest, pure judging engine, product roll-up. See `docs/sourcecontrol.md`. |
| `crates/` | `health-report` (report and SourceControl snapshot formats, validation, sanitizing) and `dashboard-report` (CI uploader CLI; `dashboard-report sc` sends SourceControl snapshots). |
| `report-action/` | The GitHub Action that builds and runs `dashboard-report`. |
| `server/tests/` | API integration tests, including a fake Google server. |
| `web/src/` | React + TypeScript app. `pages/` per screen, `components/` shared, `styles/` tokens then base then app. |
| `web/src/guide/`, `web/public/guide/` | The usage guide shown under Help, and its pictures. See "Usage guide" below. |
| `scripts/guide-shots.sh` | Retakes the guide's pictures from demo data. |
| `scripts/no-python.sh` | CI's Python ban; `no-python-test.sh` tests it. |
| `PRODUCT.md`, `DESIGN.md` | Who the app is for and how it looks. Read before any UI change. |
| `docs/` | Architecture, deployment, Google Calendar setup, software health. |
| `.claude/skills/impeccable/` | Vendored UI skill. See "UI work" below. |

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
  they don't hold.
- **Health reports stay summaries.** Never store full logs or environment
  variables; new report fields go through `health-report`'s `sanitize` and
  `validate`, with limits. The engine stays pure (no SQL, HTTP or SVG). Health
  project reads go through `Viewer` + `can_view`; private projects 404.
- **History is append-only.** Write through `activity::log`; never update or
  delete activity rows except the purge redaction that already exists.
- **The installed app never stores studio data.** `web/public/sw.js` only
  caches the app's own files; `/api`, `/feed` and `/v1` always go to the
  network, so nothing private stays on a phone. Keep it that way. Icons come
  from `web/public/icons/app-icon.svg` via `node scripts/make-icons.mjs`.
- **The CSP stays strict** (`script-src 'self'`, no inline scripts or styles in
  HTML). Do not loosen it to make a library work; pick another library.
- **No Python** (studio lead, 2026-12-18): no Python source, notebooks,
  packaging files or scripts, and no Python in workflows or tooling. CI's
  `no-python` job (`scripts/no-python.sh`) fails on the files; nothing
  checks workflow steps yet, so don't add them.
- **Stack choice:** Rust server per the Handbook; TypeScript + React for the UI,
  because the browser is the platform and its UI tooling is far ahead of Rust's.
  Recorded in the PR that created this repo; belongs in About/decisions.md.

## Usage guide: keep it current, every time
The guide people read in the app (**Help**) is Markdown in `web/src/guide/`
(`<n>-<slug>.md`, read in order) with pictures in `web/public/guide/`. It is
part of the product, not optional docs.

- **Any change to what people see or do updates the guide in the same PR.**
  New page, button, setting, wording or workflow: edit the chapter that covers
  it (or add one), then retake pictures with `scripts/guide-shots.sh`
  (`scripts/guide-shots.sh <shot-name>` for one). New pictures go in the
  `SHOTS` list in `web/scripts/guide-shots.mjs`.
- **Write for someone on their first day.** Plain words, short sentences, no
  code terms (say "the panel on the right", not "drawer"; "who can see it",
  not "visibility"). Basics first, admin and technical things last. Show a
  picture for anything that's easier seen than described.
- **Enforced:** `npm test` checks every picture exists, is taken by the
  script and is used; CI's `guide` job fails a PR that changes
  `web/src/pages`, `web/src/components` or `App.tsx` without touching the
  guide (label `guide not needed` only when nothing visible changed). After a
  merge to main, the "Guide screenshots" workflow retakes every picture and
  opens a PR with them.

## UI work: use the impeccable skill
`impeccable` is vendored, markdown only, in `.claude/skills/impeccable/`
(what was removed and why: its `VENDORED.md`). Use it for every UI change, in
this order:

1. **Read `PRODUCT.md` and `DESIGN.md` first.** They are this project's own
   rules and win over anything the skill says. If it suggests something that
   contradicts them (a new font, a new accent colour, a decorative flourish),
   don't do it; if you think the project rule is wrong, say so in the PR.
2. **Work in its Operate mode.** Every screen here is a tool people use daily:
   scanability, consistency and familiar patterns beat expression.
3. **Its launcher is not vendored**, so take the "Launcher unavailable" path in
   its `SKILL.md`: read PRODUCT.md and DESIGN.md directly, then the reference
   file for the task (`reference/operate.md`, `layout.md`, `typeset.md`,
   `polish.md`, `audit.md`, `harden.md` are the usual ones). Commands that need
   the launcher (`live`, `generate`, `hooks`, `doctor`, `foundations`, `pin`,
   `shot`) are unavailable. Don't try them.
4. **Read `reference/craft-floor.md` immediately before editing UI code.**
5. **Check it in a real browser before you call UI work done.** Build, run the
   server with `seed-demo` data, and take Playwright screenshots at 1440x900
   and an iPhone-sized viewport, light and dark. Look at them. Check the
   browser console is free of CSP errors.

Keeping the skill: update it only by re-copying markdown from upstream as
`VENDORED.md` describes, and re-read the diff for new hooks, scripts or
anything that runs code. Never add its `scripts/`, hooks or `settings.json`.
Don't add other design skills without asking the studio lead; taste-skill was tried and
removed because it targets marketing sites, not app UI.

## Merging pull requests
Always **Squash and merge**: never a merge commit or a rebase merge, so `main`
stays one commit per PR and nothing committed by mistake on a branch reaches
its history. Before merging:
1. Review the branch's full diff and what has landed on `main` since it
   branched.
2. Resolve conflicts or problems first (merge `main` into the branch, fix,
   re-run the checks); CI must be green on the final head.
3. Squash and merge, then delete the branch.
The agent that opened the PR merges it itself once CI is green: no asking
the studio lead, no human review (About's AGENTS.md).

## Before you open a PR
- Both build-and-test blocks above pass; paste their last lines in the PR.
- The usage guide covers your change (see "Usage guide").
- `docs/` and this file are updated if you changed how things work.
- Changes to auth, roles, visibility, CSRF, cookies or the CSP are called out
  in the PR description under "Security".
