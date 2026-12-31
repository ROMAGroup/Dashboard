#!/usr/bin/env bash
# Rebuild the usage guide's screenshots (web/public/guide/) from fake demo
# data. Builds the app, starts a throwaway demo server, takes the pictures,
# stops the server. Usage: scripts/guide-shots.sh [shot-name ...]
# On Linux the server and the browser both think it is $now (below), so a
# picture changes only when the app or the demo data does. Elsewhere they use
# today's date: fine to look at, but let the "Guide screenshots" workflow take
# the pictures that are committed.
# GUIDE_BROWSERS="chromium firefox webkit" GUIDE_OUT=<dir> only checks: it
# opens every page in each browser and puts the pictures in <dir>/<browser>/.
# With GUIDE_DOCKER=1 the browsers run in Playwright's own container image, so
# nothing is installed on this machine; it only works together with GUIDE_OUT.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"
port="${GUIDE_PORT:-18080}"
# Mid-month and midweek, so the calendar has something on both sides of today.
now="2026-09-16T15:00:00Z"
trap 'kill "${server_pid:-0}" 2>/dev/null || true; rm -rf "$tmp"' EXIT

(cd "$root/web" && npm run build >/dev/null) &
web_pid=$!
(cd "$root/server" && cargo build -q)
wait "$web_pid"
bin="$root/server/target/debug/dashboard-server"

export DASHBOARD_DATABASE="$tmp/demo.sqlite3" DASHBOARD_COOKIE_SECURE=false \
       DASHBOARD_PUBLIC_ORIGIN="http://localhost:$port" DASHBOARD_BIND="127.0.0.1:$port" \
       DASHBOARD_WEB_DIR="$root/web/dist" DASHBOARD_TRUST_PROXY=false RUST_LOG=warn
# The server answers with ages, statuses and closing dates worked out from its
# own clock, so the demo data's date alone isn't enough. fixed-clock.rs holds
# the clock from outside; the server has no setting for it.
clock=()
unset GUIDE_NOW
if [ "$(uname -s)" = Linux ]; then
  rustc --edition 2024 -O --crate-type cdylib -o "$tmp/fixed_clock.so" "$root/scripts/fixed-clock.rs"
  clock=(env "LD_PRELOAD=$tmp/fixed_clock.so" "FIXED_CLOCK=$(date -u -d "$now" +%s)")
  export GUIDE_NOW="${now:?needs a date}"
else
  echo "Not on Linux: these pictures show today's date. Don't commit them." >&2
fi
password="$(${clock[@]+"${clock[@]}"} "$bin" seed-demo | awk '$1 == "admin" { print $3 }')"
${clock[@]+"${clock[@]}"} "$bin" >"$tmp/server.log" 2>&1 &
server_pid=$!
for _ in $(seq 50); do curl -sf "http://localhost:$port/" >/dev/null && break; sleep 0.2; done
if [ "${#clock[@]}" -gt 0 ] && ! curl -sI "http://localhost:$port/" | grep -qi "^date: $(LC_ALL=C date -u -d "$now" '+%a, %d %b %Y %H:%M:%S GMT')"; then
  echo "The demo server didn't take the fixed date $now." >&2
  exit 1
fi

cd "$root/web"
export GUIDE_URL="http://localhost:$port" GUIDE_EMAIL=avery@studio.example GUIDE_PASSWORD="$password"
if [ -z "${GUIDE_BROWSERS:-}" ]; then
  node scripts/guide-shots.mjs "$@"
  exit
fi
: "${GUIDE_OUT:?set GUIDE_OUT to a folder for the pictures when GUIDE_BROWSERS is set}"
mkdir -p "$GUIDE_OUT"
shots() {
  if [ -z "${GUIDE_DOCKER:-}" ]; then
    node scripts/guide-shots.mjs "$@"
    return
  fi
  # The image's browsers only work with the Playwright version it is named
  # after, so take the version from the installed package.
  docker run --rm --init --ipc=host --network=host --user "$(id -u):$(id -g)" \
    -e HOME=/tmp -e GUIDE_URL -e GUIDE_EMAIL -e GUIDE_PASSWORD -e GUIDE_BROWSER -e GUIDE_OUT -e GUIDE_NOW \
    -v "$root/web:$root/web:ro" -v "$out:$out" -w "$root/web" \
    "mcr.microsoft.com/playwright:v$(node -p 'require("playwright/package.json").version')-noble" \
    node scripts/guide-shots.mjs "$@"
}
out="$(cd "$GUIDE_OUT" && pwd)"
# All browsers at once: they mostly wait for pages to come to rest. In one
# browser the pictures stay in order: with two windows, a few came out
# different from run to run.
failed=
running=()
for b in $GUIDE_BROWSERS; do
  GUIDE_BROWSER="$b" GUIDE_OUT="$out/$b" shots "$@" &
  running+=("$b:$!")
done
for r in "${running[@]}"; do
  wait "${r#*:}" || failed="$failed ${r%%:*}"
done
if [ -n "$failed" ]; then
  echo "Failed in:$failed" >&2
  exit 1
fi
