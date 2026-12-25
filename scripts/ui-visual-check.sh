#!/usr/bin/env bash
# ui-visual-check.sh - reusable headless visual-check harness for the OpenMayl
# frontend. One command captures a fixed screenshot matrix against the
# current working tree using the dev server's mock-mail mode; future fix
# rounds re-run this instead of ad-hoc scripts.
#
# Usage:  bash scripts/ui-visual-check.sh [output-dir]
#         (default output: a fresh directory under $TMPDIR)
#
# Matrix: viewports 1440x900 + 390x844  x  themes dark/light  x  screens
#         inbox (thread selected), calendar, settings > Appearance, login.
#         16 PNGs + manifest.json in the output dir. One PASS/FAIL line per
#         shot (FAIL = wrong route, missing marker or file < 10KB). Exit 1 if any FAIL.
#
# How it works (no app changes needed):
# - Dev server: `react-router dev` on dedicated port 1431 --strictPort,
#   so it never collides with the usual Tauri dev port (1420).
# - Mock mail is unconditional in browser runs:
#   providers/query-provider.tsx calls registerMockMailServer() at module
#   load; guard routes only need the app's localStorage profile key seeded
#   (lib/local-session.ts), which the capture driver does itself.
# - Theme: next-themes class strategy + mock default colorTheme 'system',
#   so CDP prefers-color-scheme emulation sets dark/light.
# - Browser: system Chrome headless driven over CDP by a dependency-free
#   Node helper (scripts/visual-check/capture.mjs) - the repo has no
#   Playwright/Puppeteer. Dedicated profile dir next to the output dir.
#
# Limitations (cannot be captured headlessly):
# - Native macOS vibrancy / frosted sidebar material, title bar, traffic
#   lights, and Tauri window chrome: browser runs get the solid
#   html.browser-fallback stand-ins instead (globals.css).
# - The /login screen is hard-coded dark (#0F0F0F in login-client.tsx);
#   its light-theme shot is expected to look the same as dark.
# - Retina rendering is only exercised with EMAYL_VISUAL_SCALE=2.
#
# Env overrides: EMAYL_VISUAL_PORT (1431), EMAYL_VISUAL_CDP_PORT (19431),
# EMAYL_VISUAL_SCALE (1), CHROME_BIN (auto-detected).

set -u

OUT_DIR="${1:-$(mktemp -d "${TMPDIR:-/tmp}/emayl-visual.XXXXXX")}"
PORT="${EMAYL_VISUAL_PORT:-1431}"
CDP_PORT="${EMAYL_VISUAL_CDP_PORT:-19431}"
BASE="http://127.0.0.1:${PORT}"

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
CLIENT_DIR="$REPO_ROOT/apps/client"
PROFILE_DIR=""
SERVER_PID=""

die() { echo "ui-visual-check: $*" >&2; exit 2; }

cleanup() {
  trap - EXIT INT TERM
  if [ -n "$SERVER_PID" ]; then
    kill "$SERVER_PID" 2>/dev/null
    sleep 1
    # Belt and braces: the port was verified free before we started, so
    # anything still listening on it is our dev server's child process.
    local leftover
    leftover="$(lsof -tiTCP:"$PORT" -sTCP:LISTEN 2>/dev/null || true)"
    [ -n "$leftover" ] && kill $leftover 2>/dev/null
    wait "$SERVER_PID" 2>/dev/null
  fi
  # Chrome is killed by capture.mjs itself; this only fires if the driver
  # died before its cleanup ran. Scoped to our dedicated profile dir.
  if [ -n "$PROFILE_DIR" ]; then
    pkill -f "user-data-dir=$PROFILE_DIR" 2>/dev/null
    rm -rf "$PROFILE_DIR"
  fi
}

# Refuse to wipe anything that is not clearly this harness's own output dir.
case "$OUT_DIR" in
  ""|"/") die "refusing unsafe output dir: '$OUT_DIR'" ;;
esac
[ "$OUT_DIR" = "$REPO_ROOT" ] && die "output dir must not be the repo root"
[ -x "$CLIENT_DIR/node_modules/.bin/react-router" ] || die "react-router binary not found under $CLIENT_DIR (run pnpm install first)"

trap cleanup EXIT INT TERM

# Preflight: never hijack/kill a server we did not start (e.g. the
# concurrent fix agent's own dev server on another port).
if lsof -tiTCP:"$PORT" -sTCP:LISTEN >/dev/null 2>&1; then
  die "port $PORT is already in use; stop that process or set EMAYL_VISUAL_PORT"
fi
if lsof -tiTCP:"$CDP_PORT" -sTCP:LISTEN >/dev/null 2>&1; then
  die "CDP port $CDP_PORT is already in use; stop that process or set EMAYL_VISUAL_CDP_PORT"
fi

mkdir -p "$OUT_DIR" || die "cannot create output directory"
PROFILE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/emayl-chrome.XXXXXX")" || die "cannot create browser profile"
SERVER_LOG="$OUT_DIR/dev-server.log"

echo "ui-visual-check: starting dev server on $BASE (log: $SERVER_LOG)"
(cd "$CLIENT_DIR" && exec ./node_modules/.bin/react-router dev \
  --port "$PORT" --strictPort --host 127.0.0.1) >"$SERVER_LOG" 2>&1 &
SERVER_PID=$!

# Wait for the SPA shell (client-side redirects happen in the browser).
ready=""
for _ in $(seq 1 90); do
  if ! kill -0 "$SERVER_PID" 2>/dev/null; then
    echo "ui-visual-check: dev server exited early; last log lines:" >&2
    tail -n 30 "$SERVER_LOG" >&2
    exit 1
  fi
  if curl -fsS --max-time 3 -o /dev/null "$BASE/" 2>/dev/null; then
    ready=1
    break
  fi
  sleep 1
done
[ -n "$ready" ] || { echo "ui-visual-check: dev server not ready after 90s; log tail:" >&2; tail -n 30 "$SERVER_LOG" >&2; exit 1; }

echo "ui-visual-check: capturing matrix into $OUT_DIR"
node "$SCRIPT_DIR/visual-check/capture.mjs" \
  --base "$BASE" \
  --out "$OUT_DIR" \
  --cdp-port "$CDP_PORT" \
  --profile "$PROFILE_DIR"
STATUS=$?

echo "ui-visual-check: done (exit $STATUS); output: $OUT_DIR"
exit "$STATUS"
