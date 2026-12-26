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
export GUIDE_BROWSERS=firefox GUIDE_DEBUG=1
GUIDE_LANES=1 go "$new" new1; GUIDE_LANES=3 go "$new" new3
cat > "$new/web/scripts/cmp.mjs" <<'J'
import { readFileSync, readdirSync } from "node:fs";
import { looksSame } from "./same-picture.mjs";
import { inflateSync } from "node:zlib";
const T = process.env.RUNNER_TEMP, base = `${T}/old1`;
const list = (d) => readdirSync(d, { recursive: true }).filter((f) => f.endsWith(".png")).sort();
for (const d of process.argv.slice(2)) {
  const [a, b] = [list(base), list(`${T}/${d}`)];
  const pairs = a.filter((f) => b.includes(f)).map((f) => [f, readFileSync(`${base}/${f}`), readFileSync(`${T}/${d}/${f}`)]);
  console.log(`${d}: ${pairs.filter(([, x, y]) => x.equals(y)).length} byte for byte, look different: ${pairs.filter(([, x, y]) => !looksSame(x, y)).map(([f]) => f).join(" ") || "none"}`);
}
J
(cd "$new/web" && node scripts/cmp.mjs new1 new3)
for n in 1 3; do grep STATE "$RUNNER_TEMP/new$n.log" | sort > "$RUNNER_TEMP/s$n"; done
diff "$RUNNER_TEMP/s1" "$RUNNER_TEMP/s3"
exit 0
