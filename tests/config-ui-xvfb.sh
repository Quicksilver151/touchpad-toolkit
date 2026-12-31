#!/usr/bin/env bash
# Private-Xvfb settings-window smoke test. Never touches the live display.
set -euo pipefail
cd "$(dirname "$0")/.."
DISPLAY_NUM="${CONFIG_UI_XVFB_DISPLAY:-:150}"
Xvfb "$DISPLAY_NUM" -screen 0 1920x1080x24 -nolisten tcp >/tmp/tpt-config-ui-xvfb.log 2>&1 &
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
export DISPLAY="$DISPLAY_NUM"
export LIBGL_ALWAYS_SOFTWARE=1
export TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1
cargo test --test config_ui_xvfb -- --ignored --nocapture --test-threads=1
echo "config-ui-xvfb: OK"
