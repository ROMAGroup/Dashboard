#!/bin/bash
# temporary: old and new way, side by side
set -u
new="$PWD"; old="$RUNNER_TEMP/old"
git worktree add -q "$old" origin/main; (cd "$old/web" && npm ci --silent)
export CARGO_TARGET_DIR="$new/server/target" GUIDE_DOCKER=1
sed -i 's#bin="$root/server/target/debug#bin="$CARGO_TARGET_DIR/debug#' "$old/scripts/guide-shots.sh" "$new/scripts/guide-shots.sh"
go() { local s=$(date +%s) r=0; (cd "$1" && GUIDE_OUT="$RUNNER_TEMP/$2" scripts/guide-shots.sh > "$RUNNER_TEMP/$2.log" 2>&1) || r=$?; echo "=== $2: exit $r after $(( $(date +%s) - s )) s, $(find "$RUNNER_TEMP/$2" -name '*.png' | wc -l) pictures"; return $r; }
export GUIDE_BROWSERS="chromium firefox webkit"
(cd "$new/server" && cargo build -q)
go "$old" old1; go "$old" old2
R="1a 1b 2a 2b 2c 2d 2e 2f 2g 2h"
for i in $R; do export GUIDE_LANES=${i%?}; go "$new" "new$i" || tail -20 "$RUNNER_TEMP/new$i.log"; done; unset GUIDE_LANES
cat > "$new/web/scripts/cmp.mjs" <<'J'
import { readFileSync, readdirSync } from "node:fs";
import { looksSame } from "./same-picture.mjs";
import { inflateSync } from "node:zlib";
const T = process.env.RUNNER_TEMP, base = `${T}/old1`;
const list = (d) => readdirSync(d, { recursive: true }).filter((f) => f.endsWith(".png")).sort();
for (const d of process.argv.slice(2)) {
  const [a, b] = [list(base), list(`${T}/${d}`)];
  const pairs = a.filter((f) => b.includes(f)).map((f) => [f, readFileSync(`${base}/${f}`), readFileSync(`${T}/${d}/${f}`)]);
  console.log(`${d}: names ${JSON.stringify(a) === JSON.stringify(b) ? "equal" : "DIFFER"}, ${pairs.filter(([, x, y]) => x.equals(y)).length} byte for byte, look different: ${pairs.filter(([, x, y]) => !looksSame(x, y)).map(([f]) => f).join(" ") || "none"}`);
}
J
(cd "$new/web" && node scripts/cmp.mjs old2 $(printf 'new%s ' $R) | tr ' ' '\n' | paste -sd' ' | fold -s -w 200; sed -i 's#/old1`#/new1a`#' scripts/cmp.mjs; echo "=== against new1a"; node scripts/cmp.mjs $(printf 'new%s ' $R) | fold -s -w 200)
export GUIDE_BROWSERS="chromium firefox"
plant() {
  local what="$1" cmd="$2"
  for t in "$old" "$new"; do
    [ "$t" = "$new" ] && export GUIDE_LANES=2 || unset GUIDE_LANES
    n="planted-$what-$( [ "$t" = "$new" ] && echo new || echo old )"
    (cd "$t/web" && eval "$cmd" && git diff --stat | tail -1); go "$t" "$n"; grep -A6 -E "Problems|Error" "$RUNNER_TEMP/$n.log" | sort | uniq -c | head -9
    (cd "$t/web" && git checkout -q src)
  done
}
echo "=== planted bugs, chromium and firefox"
plant logged "sed -i 's/^export function Governance() {/&\n  console.error(\"planted\");/' src/pages/Governance.tsx"
plant phone-crash "sed -i 's/^export function Overview(.*{\$/&\n  if (window.innerWidth < 500) setTimeout(() => { throw new Error(\"planted crash\"); });/' src/pages/Overview.tsx"
plant wide "printf 'table { min-width: 1300px; }\n' >> src/styles/app.css"
plant gone "sed -i 's/className=\"lens-btn\"/className=\"other-btn\"/' src/components/Shell.tsx"
exit 0
