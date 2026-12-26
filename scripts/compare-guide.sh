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
go "$old" old1
export GUIDE_LANES=1; go "$new" new1a
for l in 2 3; do export GUIDE_LANES=$l; for i in a b c d; do go "$new" "new$l$i"; done; done; unset GUIDE_LANES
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
(cd "$new/web" && node scripts/cmp.mjs new1a new2a new2b new2c new2d new3a new3b new3c new3d; sed -i 's#/old1`#/new1a`#' scripts/cmp.mjs; echo "=== against new1a"; node scripts/cmp.mjs new2a new2b new2c new2d new3a new3b new3c new3d)
export GUIDE_BROWSERS=firefox
plant() {
  local what="$1" cmd="$2"
  for t in "$old" "$new"; do
    [ "$t" = "$new" ] && export GUIDE_LANES=3 || unset GUIDE_LANES
    n="planted-$what-$( [ "$t" = "$new" ] && echo new || echo old )"
    (cd "$t/web" && eval "$cmd" && git diff --stat | tail -1); go "$t" "$n"; grep -A6 -E "Problems|Error" "$RUNNER_TEMP/$n.log" | sort | uniq -c | head -9
    (cd "$t/web" && git checkout -q src)
  done
}
echo "=== planted bugs, firefox"
plant logged "sed -i 's/^export function Governance() {/&\n  console.error(\"planted\");/' src/pages/Governance.tsx"
plant phone-crash "sed -i 's/^export function Overview(.*{\$/&\n  if (window.innerWidth < 500) setTimeout(() => { throw new Error(\"planted crash\"); });/' src/pages/Overview.tsx"
plant wide "printf 'table { min-width: 1300px; }\n' >> src/styles/app.css"
plant gone "sed -i 's/className=\"lens-btn\"/className=\"other-btn\"/' src/components/Shell.tsx"
exit 0
