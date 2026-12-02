# Vendored: impeccable

- Upstream: https://github.com/pbakaus/impeccable
- Commit: `3ce3e6fb444f377094850e61f935ed34e3c6ba25` (skill version 4.13.0)
- Author: Paul Bakaus. License: Apache-2.0, copied here as `LICENSE`.
  Upstream third-party notice copied as `UPSTREAM-NOTICE.md`
  (`reference/ios.md` and `reference/android.md` derive from ehmo's MIT-licensed
  `platform-design-skills`).

## What was copied
`SKILL.md` and `reference/` from upstream `.claude/skills/impeccable/`, unchanged.
Markdown only.

## What was left out, and why
| Upstream path | Why it is not here |
|---|---|
| `scripts/impeccable`, `scripts/impeccable.cmd` | Launcher that downloads a prebuilt binary from GitHub Releases on first run and executes it. Checksummed, but it is still unreviewable native code running on every edit. |
| `scripts/live-browser*.js`, `scripts/modern-screenshot.umd.js` | ~600 KB of minified JavaScript injected into pages for the "live" mode. |
| `scripts/data/font-index.json` | 1 MB font catalogue only the launcher reads. |
| `.claude/settings.json` (hooks) | Runs the launcher on SessionStart, after every Edit/Write and on Stop. |
| `.claude/agents/impeccable-*.md` | Sub-agents for the full comp-led build workflow, which needs the launcher. |

## What this means in practice
Every `scripts/impeccable <verb>` command in `SKILL.md` and `reference/` will
fail. `SKILL.md` has a documented fallback ("Launcher unavailable"): read
`PRODUCT.md` and `DESIGN.md` at the repo root directly, load the command's
reference file, and read `reference/craft-floor.md` before any UI edit. Agents
in this repo use that path. Verify visually with the Playwright screenshot
script described in `AGENTS.md` instead of `impeccable shot`.

Commands that are purely the launcher (`live`, `generate`, `hooks`, `doctor`,
`foundations`, `pin`) are unavailable here.

## Updating
Re-copy `SKILL.md` and `reference/` from a newer upstream commit, re-read the
diff for new executable content, and update the commit above.
