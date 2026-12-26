#!/bin/bash
# temporary: old and new way, side by side
set -u
new="$PWD"; old="$RUNNER_TEMP/old"
git worktree add -q "$old" origin/main; (cd "$old/web" && npm ci --silent)
export CARGO_TARGET_DIR="$new/server/target" GUIDE_DOCKER=1
sed -i 's#bin="$root/server/target/debug#bin="$CARGO_TARGET_DIR/debug#' "$old/scripts/guide-shots.sh" "$new/scripts/guide-shots.sh"
go() { local s=$(date +%s); (cd "$1" && GUIDE_OUT="$RUNNER_TEMP/$2" scripts/guide-shots.sh > "$RUNNER_TEMP/$2.log" 2>&1); echo "=== $2: exit $? after $(( $(date +%s) - s )) s, $(find "$RUNNER_TEMP/$2" -name '*.png' | wc -l) pictures"; }
export GUIDE_BROWSERS="chromium firefox webkit"
(cd "$new/server" && cargo build -q)
go "$old" old1; go "$old" old2
for l in 1 2 3 4; do export GUIDE_LANES=$l; for i in a b c; do go "$new" "new$l$i"; done; done; unset GUIDE_LANES
cat > "$new/web/scripts/cmp.mjs" <<'J'
import { readFileSync, readdirSync } from "node:fs";
import { looksSame } from "./same-picture.mjs";
const T = process.env.RUNNER_TEMP, base = `${T}/old1`;
const list = (d) => readdirSync(d, { recursive: true }).filter((f) => f.endsWith(".png")).sort();
for (const d of process.argv.slice(2)) {
  const [a, b] = [list(base), list(`${T}/${d}`)];
  const pairs = a.filter((f) => b.includes(f)).map((f) => [f, readFileSync(`${base}/${f}`), readFileSync(`${T}/${d}/${f}`)]);
  console.log(`${d}: names ${JSON.stringify(a) === JSON.stringify(b) ? "equal" : "DIFFER"}, ${pairs.filter(([, x, y]) => x.equals(y)).length} byte for byte, look different: ${pairs.filter(([, x, y]) => !looksSame(x, y)).map(([f]) => f).join(" ") || "none"}`);
}
J
(cd "$new/web" && node scripts/cmp.mjs old2 new1a new1b new1c new2a new2b new2c new3a new3b new3c new4a new4b new4c)
echo "=== planted bugs, chromium"
export GUIDE_BROWSERS=chromium
plant() {
  local what="$1" cmd="$2"
  for t in "$old" "$new"; do
    [ "$t" = "$new" ] && export GUIDE_LANES=3 || unset GUIDE_LANES
    (cd "$t/web" && eval "$cmd" && git diff --stat | tail -1)
    go "$t" "planted-$what-$( [ "$t" = "$new" ] && echo new || echo old )"
    grep -A6 -E "Problems|Error" "$RUNNER_TEMP/planted-$what-$( [ "$t" = "$new" ] && echo new || echo old ).log" | head -8
    (cd "$t/web" && git checkout -q src)
  done
}
plant logged "sed -i 's/^export function Governance() {/&\n  console.error(\"planted\");/' src/pages/Governance.tsx"
plant phone-crash "sed -i 's/^export function Overview(.*{\$/&\n  if (window.innerWidth < 500) setTimeout(() => { throw new Error(\"planted crash\"); });/' src/pages/Overview.tsx"
plant wide "printf 'table { min-width: 1300px; }\n' >> src/styles/app.css"
plant gone "sed -i 's/className=\"lens-btn\"/className=\"other-btn\"/' src/components/Shell.tsx"
exit 0
