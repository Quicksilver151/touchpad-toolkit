#!/usr/bin/env bash
# Private-Xvfb HUD smoke test. Never touches the live display.
set -euo pipefail
cd "$(dirname "$0")/.."
DISPLAY_NUM="${HUD_XVFB_DISPLAY:-:98}"
Xvfb "$DISPLAY_NUM" -screen 0 1920x1080x24 -nolisten tcp >/tmp/tpt-hud-xvfb.log 2>&1 &
XVFB_PID=$!
cleanup() {
  kill "$XVFB_PID" 2>/dev/null || true
  wait "$XVFB_PID" 2>/dev/null || true
}
trap cleanup EXIT
for _ in $(seq 1 80); do
  if DISPLAY="$DISPLAY_NUM" xdpyinfo >/dev/null 2>&1; then break; fi
  sleep 0.1
done
if ! DISPLAY="$DISPLAY_NUM" xdpyinfo >/dev/null 2>&1; then
  echo "hud-xvfb: Xvfb failed to start on $DISPLAY_NUM" >&2
  cat /tmp/tpt-hud-xvfb.log >&2 || true
  exit 1
fi
export DISPLAY="$DISPLAY_NUM"
export LIBGL_ALWAYS_SOFTWARE=1
export TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1
cargo test --test hud_xvfb -- --ignored --nocapture --test-threads=1
# No leftover test windows from the test process should remain.
sleep 0.2
if xwininfo -root -tree | grep -q 'touchpad-toolkit-hud'; then
  echo "hud-xvfb: leftover HUD window" >&2
  exit 1
fi
echo "hud-xvfb: OK"
