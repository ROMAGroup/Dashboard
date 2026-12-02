# Design system

Tokens live in `web/src/styles/tokens.css`; components in `app.css`. Change
tokens there, not inline values in components.

## Character
Warm, quiet, precise. A tool that feels made by the studio, not a SaaS
template. Brand shows in details: the ember accent, warm neutrals, careful
type, not in decoration.

## Colour
- OKLCH throughout. Neutrals are slightly warm (hue ~60), so the accent sits in
  the same family.
- **One accent, ember** (`--accent`), for primary actions, the current page,
  today, focus rings and progress. Never for decoration.
- Status colours only mean status: `--good`, `--warn`, `--bad`, each with a
  `-soft` background. Don't use them for anything else.
- Kind hues (note sand, meeting tide, event iris, goal moss, milestone ember,
  monitor rose, info slate) appear only on kind icons and calendar chips.
- Team colours come from the same seven hues (`TEAM_COLORS`).
- Light and dark are both first class. Every token has a dark value; test both.

## Type
- Geist Variable, self-hosted (the CSP blocks font CDNs).
- Fixed rem scale for product UI: 12, 13, 14, 15 (body), 18, 22, 28.
- Weights: 400 body, 500 controls and labels, 600 headings and key numbers.
- Numbers that line up use `.num` (tabular figures).

## Space and shape
- 4px grid (`--s-*`). Radii 6, 8, 12. Cards and lists use 12.
- Lists are bordered groups of rows (`.rows`), not floating cards.
- Shadows are subtle; the drawer, menus and palette are the only raised layers.

## Layout
- Sidebar (248px) + content. Pages max out at 1240px; reading pages at 820px.
- Entries open in a right-hand drawer (560px), never a new page or a modal.
- Under 860px: sidebar becomes a drawer, two-column layouts stack, the calendar
  shows dots and lists the selected day below.
- Container queries keep rows readable in narrow columns.

## Motion
Short and functional: 140 to 240ms with `--ease`. Drawers slide, menus pop,
toasts rise. Everything respects `prefers-reduced-motion`.

## Components
Button (primary, secondary, ghost, danger; md, sm), IconButton (always has a
label), Badge (tone), Segmented, TagInput, PeoplePicker, Menu, ConfirmButton
(two-step inline confirm instead of modals), Empty (says what to do next),
Skeleton, Toast. Reuse these before adding new ones.

## Accessibility floor
Visible focus on everything, 4.5:1 text contrast, labels on every control,
keyboard paths for the palette (Ctrl/Cmd K, /), new entry (N), menus (arrows,
Esc) and the drawer (Esc).
