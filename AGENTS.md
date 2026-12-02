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
# server (Rust, stable)
cd server
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test

# web (Node 20+)
cd web
npm ci
npm run check   # TypeScript, strict
npm test        # vitest
npm run build   # writes web/dist
```
Run it locally with fake data:
```sh
cd server
export DASHBOARD_DATABASE=/tmp/roma-demo.sqlite3 DASHBOARD_COOKIE_SECURE=false \
       DASHBOARD_PUBLIC_ORIGIN=http://localhost:8080 DASHBOARD_WEB_DIR=../web/dist
cargo run -- seed-demo   # prints fake logins, once
cargo run                # http://localhost:8080
```
For frontend work, run `npm run dev` in `web/` too (Vite on :5173 proxies the
API) and set `DASHBOARD_PUBLIC_ORIGIN=http://localhost:5173` on the server.

## Layout
| Path | What goes there |
|------|-----------------|
| `server/src/` | axum server: auth, roles, entries, teams, history, ICS feed, Google sync. |
| `server/migrations/` | SQL migrations, applied in order on start. Never edit a shipped one; add a new file. |
| `server/tests/` | API integration tests, including a fake Google server. |
| `web/src/` | React + TypeScript app. `pages/` per screen, `components/` shared, `styles/` tokens then base then app. |
| `PRODUCT.md`, `DESIGN.md` | Who the app is for and how it looks. Read before any UI change. |
| `docs/` | Architecture, deployment, Google Calendar setup. |
| `.claude/skills/` | Two vendored UI skills. See "UI work" below. |

## Repo-specific rules
- **No real data, ever.** No real names, emails, calendar contents, hostnames or
  keys in code, tests, fixtures, screenshots or docs. Use `studio.example` and
  the fake people in `server/src/seed.rs`. The repo is public.
- **Config comes from environment variables** (`.env.example` lists them).
  Never add a default credential, a default secret key or a committed `.env`.
- **Every API change keeps the access rules.** Entries are `studio` or `team`
  visibility; only `auth::visibility_sql` and `auth::can_view` decide who sees
  what. New queries go through them. Add an API test for any new rule.
- **History is append-only.** Write through `activity::log`; never update or
  delete activity rows except the purge redaction that already exists.
- **The CSP stays strict** (`script-src 'self'`, no inline scripts or styles in
  HTML). Do not loosen it to make a library work; pick another library.
- **Stack choice:** Rust server per the Handbook; TypeScript + React for the UI,
  because the browser is the platform and its UI tooling is far ahead of Rust's.
  Recorded in the PR that created this repo; belongs in About/decisions.md.

## UI work: how the two skills fit together
Two third-party design skills are vendored, markdown only, in
`.claude/skills/` (what was removed and why: each folder's `VENDORED.md`).
They overlap and partly disagree, so use them in this order and scope:

1. **Read `PRODUCT.md` and `DESIGN.md` first.** They are this project's own
   rules and win over anything either skill says. If a skill suggests something
   that contradicts them (a new font, a new accent colour, a hero section),
   don't do it; if you think the project rule is wrong, say so in the PR.
2. **`impeccable` owns every app screen** (overview, timeline, calendar, lists,
   panels, settings, team pages). These are its **Operate** mode: scanability,
   consistency and familiar patterns beat expression.
   - Its launcher is not vendored, so it takes the "Launcher unavailable" path
     in its `SKILL.md`: read PRODUCT.md and DESIGN.md directly, then the
     reference file for the task (`reference/operate.md`, `layout.md`,
     `typeset.md`, `polish.md`, `audit.md`, `harden.md` are the usual ones).
   - Read `reference/craft-floor.md` immediately before editing any UI code.
   - Commands that need the launcher (`live`, `generate`, `hooks`, `doctor`,
     `foundations`, `pin`, `shot`) are unavailable. Don't try them.
3. **`design-taste-frontend` (taste-skill) is narrow here.** It is written for
   marketing websites and would push the app toward hero sections, photos and
   shader effects, which are wrong for a tool people use daily. Use it only:
   - for the sign-in, first-run setup and invite screens, the one place the
     app makes a first impression, still inside DESIGN.md's tokens; and
   - to review UI copy with `references/copy-tells.md` (AI-sounding phrasing)
     and `references/copy-voice.md`.
   Ignore its section libraries, photo, scene, effect and gate guidance here.
   It fits the Website repo far better than this one.
4. **Check it in a real browser before you call UI work done.** Build, run the
   server with `seed-demo` data, and take Playwright screenshots at 1440x900
   and an iPhone-sized viewport, light and dark. Look at them. Check the
   browser console is free of CSP errors.

Keeping the skills: update them only by re-copying markdown from upstream as
each `VENDORED.md` describes, and re-read the diff for new hooks, scripts or
anything that runs code. Never add `scripts/`, `hooks` or `settings.json` from
either upstream.

## Before you open a PR
- Both build-and-test blocks above pass; paste their last lines in the PR.
- `docs/` and this file are updated if you changed how things work.
- Changes to auth, roles, visibility, CSRF, cookies or the CSP are called out
  in the PR description under "Security".
