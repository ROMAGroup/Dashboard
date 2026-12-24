# ROMA Dashboard

The studio's shared view of everything: what's coming up, how goals are going,
the numbers we watch, notes, meetings, info we keep, and the full history of
changes. Each team, role or project can switch to a view of only what's
relevant to it. Syncs with Google Calendar.

This repo holds the app's code. The running Dashboard, its data and its
configuration live on the studio's server, not here.

## What's in it
- **Overview**: the next two weeks, goals that need attention, monitors out of
  range, pinned items, recent activity.
- **Timeline** of milestones, meetings, events and goal deadlines, ahead or behind.
- **Calendar** month view, synced both ways with Google Calendar, plus a
  private ICS feed per person.
- **Notes** (Markdown), **meetings** (agenda, notes, action items with owners),
  **events**, **milestones**.
- **Goals** with key results that drive progress, sub-goals, owners and due dates.
- **Monitors**: numbers you check over time (community size, build size,
  frame time) with targets, warning ranges and trend charts.
- **Info**: structured records with fields an admin defines (tools and
  licences, contacts, reference games...).
- **Teams, roles and projects**: members and leads, followed tags, team-only
  entries, and a "view as" lens on every page.
- **Software health**: CI from every repository (GitHub Action with OIDC, or a
  CLI for other CI) judged against per-project policies: what's failing, since
  which commit, flaky tests, slowdowns, 30-day history, SVG badges and a JSON
  API for agents.
- **History**: every change, by whom and when, per entry and studio-wide.
- Comments, tags, pinning, archive and restore, full-text search, a command
  palette (Ctrl/Cmd K), keyboard shortcuts, light and dark themes, phone layout.
- Invite links; roles with permissions you choose (Admin, Member and Viewer built in, add your own); JSON export.

## Install it
Runs on one ordinary computer that stays online; everyone else uses a browser.
See [docs/install.md](docs/install.md).

## Run it locally (fake data)
Needs Node 20+ and Rust through rustup, which fetches the version in `rust-toolchain.toml`.
```sh
cd web && npm ci && npm run build && cd ..
cd server
export DASHBOARD_DATABASE=/tmp/roma-demo.sqlite3 DASHBOARD_COOKIE_SECURE=false \
       DASHBOARD_PUBLIC_ORIGIN=http://localhost:8080 DASHBOARD_WEB_DIR=../web/dist
cargo run -- seed-demo   # prints fake logins
cargo run
```
Open http://localhost:8080.

## Docs
- [Usage guide](web/src/guide/README.md): how to use it, with pictures (also in the app under Help)
- [docs/install.md](docs/install.md): installing it on a studio computer
- [docs/deploy.md](docs/deploy.md): the alternative, a Linux server
- [docs/google-calendar.md](docs/google-calendar.md): Google Calendar setup
- [docs/software-health.md](docs/software-health.md): CI reporting, policies, badges, API
- [docs/sourcecontrol.md](docs/sourcecontrol.md): analysing SourceControl: the product, each instance, each server
- [docs/architecture.md](docs/architecture.md): how it works and why
- [SECURITY.md](SECURITY.md): what protects it
- [PRODUCT.md](PRODUCT.md), [DESIGN.md](DESIGN.md): product and design rules
- [AGENTS.md](AGENTS.md): instructions for AI agents working here

## License
Apache-2.0, see [LICENSE](LICENSE). Third-party parts: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
