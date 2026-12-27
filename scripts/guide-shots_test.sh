#!/usr/bin/env bash
# Tests what scripts/guide-shots.sh does when a browser or a build fails, with
# stand-ins for the programs it starts. Usage: guide-shots_test.sh [guide-shots.sh]
set -uo pipefail
src="$(cd "$(dirname "${1:-$(dirname "$0")/guide-shots.sh}")" && pwd)"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
mkdir -p "$dir/bin" "$dir/repo/scripts" "$dir/repo/web" "$dir/repo/server/target/debug"
cp "$src/guide-shots.sh" "$dir/repo/scripts/"
put() { printf '#!/usr/bin/env bash\n%s\n' "$2" >"$1"; chmod +x "$1"; }
put "$dir/bin/npm" 'sleep 0.3; exit "${NPM:-0}"'
put "$dir/bin/cargo" 'exit "${CARGO:-0}"'
put "$dir/bin/rustc" 'exit 0'
put "$dir/bin/curl" 'echo "date: Wed, 16 Sep 2026 15:00:00 GMT"'
put "$dir/bin/node" 'b="$GUIDE_BROWSER"; [ "$b" = "${SLOW:-}" ] && sleep 1
[ "$b" = "${KILLED:-}" ] && kill -9 $$
case " ${BAD:-} " in *" $b "*) exit 1 ;; esac
mkdir -p "$GUIDE_OUT"; echo "$b" >"$GUIDE_OUT/done"'
put "$dir/repo/server/target/debug/dashboard-server" '[ "${1:-}" = seed-demo ] && echo "admin x pw" || sleep 5'
ok=0 failed=0
# ends <name> <0 or 1> <a line it says> <browsers that finish> [VAR=value ...]
ends() {
  local name="$1" want="$2" says="$3" done="$4" got=0; shift 4
  rm -rf "$dir/out"
  setsid -w env PATH="$dir/bin:$PATH" GUIDE_DOCKER= GUIDE_BROWSERS="chromium firefox webkit" GUIDE_OUT="$dir/out" "$@" \
    bash "$dir/repo/scripts/guide-shots.sh" >"$dir/said" 2>&1 </dev/null || got=1
  if [ "$got" = "$want" ] && grep -q -- "$says" <(cat "$dir/said"; echo .) && [ "$(cd "$dir/out" 2>/dev/null && echo $(ls))" = "$done" ]; then echo "test $name ... ok"; ok=$((ok + 1))
  else echo "test $name ... FAILED"; failed=$((failed + 1)); tail -3 "$dir/said" | sed 's/^/    /'; fi
}
all="chromium firefox webkit"
ends all_browsers 0 . "$all"
ends the_first_fails 1 '^Failed in: chromium$' "firefox webkit" BAD=chromium SLOW=webkit
ends the_middle_one_fails_last 1 '^Failed in: firefox$' "chromium webkit" BAD=firefox SLOW=firefox
ends two_fail 1 '^Failed in: chromium webkit$' firefox "BAD=chromium webkit"
ends one_is_killed 1 '^Failed in: webkit$' "chromium firefox" KILLED=webkit
ends the_web_build_fails 1 . "" NPM=1
ends the_server_build_fails 1 . "" CARGO=1
echo "test result: $([ $failed = 0 ] && echo ok || echo FAILED). $ok passed; $failed failed;"
exit $((failed > 0))
