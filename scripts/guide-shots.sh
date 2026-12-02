#!/usr/bin/env bash
# Rebuild the usage guide's screenshots (web/public/guide/) from fake demo
# data. Builds the app, starts a throwaway demo server, takes the pictures,
# stops the server. Usage: scripts/guide-shots.sh [shot-name ...]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"
port="${GUIDE_PORT:-18080}"
trap 'kill "${server_pid:-0}" 2>/dev/null || true; rm -rf "$tmp"' EXIT

(cd "$root/web" && npm run build >/dev/null)
(cd "$root/server" && cargo build -q)
bin="$root/server/target/debug/dashboard-server"

export DASHBOARD_DATABASE="$tmp/demo.sqlite3" DASHBOARD_COOKIE_SECURE=false \
       DASHBOARD_PUBLIC_ORIGIN="http://localhost:$port" DASHBOARD_BIND="127.0.0.1:$port" \
       DASHBOARD_WEB_DIR="$root/web/dist" DASHBOARD_TRUST_PROXY=false RUST_LOG=warn
password="$("$bin" seed-demo | awk '$1 == "admin" { print $3 }')"
"$bin" >"$tmp/server.log" 2>&1 &
server_pid=$!
for _ in $(seq 50); do curl -sf "http://localhost:$port/" >/dev/null && break; sleep 0.2; done

cd "$root/web"
GUIDE_URL="http://localhost:$port" GUIDE_EMAIL=avery@studio.example GUIDE_PASSWORD="$password" \
  node scripts/guide-shots.mjs "$@"
