# Vendored: taste-skill (design-taste-frontend)

- Upstream: https://github.com/leonxlnx/taste-skill
- Commit: `952435f63acece7d2fcb4b4d3c1786c1c43603e0` (tasteskill 2.5.1)
- Author: Leonxlnx. License: MIT, copied here as `LICENSE`.

## What was copied
`SKILL.md` and `references/` from upstream `skills/taste-skill/`. Markdown only.

## Changes made to upstream files
1. Removed the `hooks:` block from the `SKILL.md` frontmatter. It registered a
   Stop hook that runs `node scripts/gate.mjs` (and looks for that script under
   `$HOME` and plugin folders too), which would execute code from outside this
   repo whenever the skill is active.
2. Prepended a "ROMA Dashboard scope" sentence to the `description` so agents
   do not auto-load it for app screens. The upstream description follows it
   unchanged.

## What was left out, and why
| Upstream path | Why it is not here |
|---|---|
| `scripts/*.mjs` | Node scripts the skill runs: some fetch photos and icons from the network (Wikimedia, picsum, GitHub), others drive a headless browser. |
| `assets/` (38 MB) | Starter pages, shaders, 3D scenes and components for marketing sites. Wrong product for an internal app, and far too large. |
| `library/`, `install.sh`, `examples/` | Palette and type data the scripts read, a symlink installer, example images. |

## What this means in practice
Steps that call `<skill>/scripts/...` or copy from `<skill>/assets/...` are
unavailable. In this repo the skill is used only as reading material, in the
narrow way `AGENTS.md` describes.

## Updating
Re-copy `SKILL.md` and `references/` from a newer upstream commit, redo the two
changes above, re-read the diff for new hooks or scripts, and update the commit.
