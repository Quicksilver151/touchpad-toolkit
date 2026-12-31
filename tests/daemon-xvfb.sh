#!/usr/bin/env bash
# Private-Xvfb full-daemon lifecycle smoke: X11 HUD + XEmbed tray + settings window.
# Uses the real touchpad passively on a private display (no live desktop interaction).
set -euo pipefail
cd "$(dirname "$0")/.."
BIN="${TPT_BIN:-$PWD/target/release/touchpad-toolkit}"
for tool in Xvfb xdotool xwininfo xdpyinfo xwd cmp cc; do
  command -v "$tool" >/dev/null 2>&1 || { echo "Missing tool $tool (enter nix develop)." >&2; exit 1; }
done
[[ -x "$BIN" ]] || { echo "Missing binary $BIN (run cargo build --release)" >&2; exit 1; }
tmp="$(mktemp -d)"
xvfb_pid=""
owner_pid=""
app_pid=""
cleanup() {
  set +e
  [[ -n "$app_pid" ]] && kill -TERM "$app_pid" 2>/dev/null; wait "$app_pid" 2>/dev/null
  [[ -n "$owner_pid" ]] && kill "$owner_pid" 2>/dev/null; wait "$owner_pid" 2>/dev/null
  [[ -n "$xvfb_pid" ]] && kill "$xvfb_pid" 2>/dev/null; wait "$xvfb_pid" 2>/dev/null
  rm -rf "$tmp"
}
trap cleanup EXIT

display_num=151
while [[ -e "/tmp/.X11-unix/X$display_num" ]]; do display_num=$((display_num + 1)); done
Xvfb ":$display_num" -screen 0 1920x1080x24 -nolisten tcp >"$tmp/xvfb.log" 2>&1 &
xvfb_pid=$!
export DISPLAY=":$display_num"
for _ in $(seq 1 100); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.05; done
xdpyinfo >/dev/null 2>&1 || { echo "Xvfb not ready" >&2; exit 1; }
export LIBGL_ALWAYS_SOFTWARE=1
export TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1
export TOUCHPAD_TOOLKIT_UI_TRACE=1
export XDG_RUNTIME_DIR="$tmp/runtime"
mkdir -p "$XDG_RUNTIME_DIR"
cp config.toml "$tmp/config.toml"

# Fake XEmbed tray owner at root (0,0): icon docks at (4,4), 24x24.
sed -n '/^cat > "\$tmp\/fake_tray.c" <<'"'"'C'"'"'/,/^C$/p' tests/tray-xvfb.sh | sed '1d;$d' > "$tmp/fake_tray.c"
cc "$tmp/fake_tray.c" -lX11 -o "$tmp/fake_tray"
"$tmp/fake_tray" >"$tmp/tray.out" 2>"$tmp/tray.err" &
owner_pid=$!
for _ in $(seq 1 80); do grep -q READY "$tmp/tray.out" && break; sleep 0.05; done
grep -q READY "$tmp/tray.out" || { echo "fake tray not ready" >&2; exit 1; }

"$BIN" --config "$tmp/config.toml" run --dry-run >"$tmp/app.out" 2>"$tmp/app.err" &
app_pid=$!
for _ in $(seq 1 100); do
  if grep -q DOCKED "$tmp/tray.out"; then break; fi
  if ! kill -0 "$app_pid" 2>/dev/null; then echo "daemon exited early" >&2; cat "$tmp/app.err" >&2; exit 1; fi
  sleep 0.05
done
grep -q DOCKED "$tmp/tray.out" || { echo "daemon tray icon did not dock" >&2; cat "$tmp/app.err" >&2; exit 1; }
sleep 0.3

click() { xdotool mousemove --sync "$1" "$2" click 1; sleep 0.12; }
hud_count() { xwininfo -root -tree 2>/dev/null | grep -c 'touchpad-toolkit-hud' || true; }
settings_count() { xwininfo -root -tree 2>/dev/null | grep -c 'Touchpad Toolkit Settings' || true; }
wait_rect() {
  local name="$1"
  for _ in $(seq 1 100); do grep -q "UI_RECT $name " "$tmp/app.err" && return 0; sleep 0.05; done
  echo "settings trace missing UI_RECT $name" >&2; tail -20 "$tmp/app.err" >&2; exit 1
}
click_ui() {
  local name="$1" line x y w h cx cy
  line=$(grep "UI_RECT $name " "$tmp/app.err" | tail -1)
  read -r _ _ x y w h <<<"$line"
  cx=$(awk -v x="$x" -v w="$w" 'BEGIN { printf "%d", 80 + x + w / 2 }')
  cy=$(awk -v y="$y" -v h="$h" 'BEGIN { printf "%d", 80 + y + h / 2 }')
  xdotool mousemove --sync "$cx" "$cy"; sleep 0.15
  xdotool mousedown 1; sleep 0.1; xdotool mouseup 1; sleep 0.3
}

# Show pad map (row 137) -> HUD window mapped.
click 16 16
click 60 137
sleep 0.4
[[ "$(hud_count)" -ge 1 ]] || { echo "HUD window not mapped after Show pad map" >&2; xwininfo -root -tree >&2; cat "$tmp/app.err" >&2; exit 1; }

# Drag the live pad map left/down; release persists normalized [hud] pad_map_x/y.
xdotool mousemove --sync 1700 100 mousedown 1 mousemove --sync 1100 400 mouseup 1
for _ in $(seq 1 80); do grep -q 'pad map position saved' "$tmp/app.err" && break; sleep 0.05; done
grep -q 'pad map position saved' "$tmp/app.err" || { echo "pad map drag did not persist position" >&2; cat "$tmp/app.err" >&2; exit 1; }
grep -q '^pad_map_x = 0\.63' "$tmp/config.toml" || { echo "pad_map_x not saved" >&2; grep pad_map "$tmp/config.toml" >&2; exit 1; }
grep -q '^pad_map_y = 0\.36' "$tmp/config.toml" || { echo "pad_map_y not saved" >&2; grep pad_map "$tmp/config.toml" >&2; exit 1; }
[[ ! -e "$tmp/.config.toml.tmp" ]] || { echo "leftover temp config file" >&2; exit 1; }

# Configure... (row 47) -> settings window opens.
click 16 16
click 60 47
for _ in $(seq 1 60); do [[ "$(settings_count)" -ge 1 ]] && break; sleep 0.05; done
[[ "$(settings_count)" -ge 1 ]] || { echo "settings window did not open from tray" >&2; xwininfo -root -tree >&2; cat "$tmp/app.err" >&2; exit 1; }

# Save & Apply while the pad map (HUD EGL context) is live: tearing down the old HUD
# must not destroy the settings window's GL objects; it must stay responsive/repaint.
wait_rect save-apply
wait_rect nav-engine
click_ui save-apply
for _ in $(seq 1 80); do grep -q 'configuration applied from settings window' "$tmp/app.err" && break; sleep 0.05; done
grep -q 'configuration applied from settings window' "$tmp/app.err" || { echo "Save & Apply did not apply" >&2; cat "$tmp/app.err" >&2; exit 1; }
sleep 0.3
settings_win=$(xdotool search --name '^Touchpad Toolkit Settings$' | head -1)
[[ -n "$settings_win" ]] || { echo "settings window missing after Save & Apply" >&2; exit 1; }
xwd -silent -id "$settings_win" -out "$tmp/ui-before.xwd"
click_ui nav-engine
sleep 0.35
xwd -silent -id "$settings_win" -out "$tmp/ui-after.xwd"
if cmp -s "$tmp/ui-before.xwd" "$tmp/ui-after.xwd"; then
  echo "settings GUI froze after Save & Apply (window did not repaint on navigation)" >&2
  exit 1
fi

# Pause + Resume gestures (row 77) while HUD/settings window are open.
click 16 16
click 60 77
grep -q 'gestures paused' "$tmp/app.err" || { echo "pause action not observed" >&2; cat "$tmp/app.err" >&2; exit 1; }
click 16 16
click 60 77
grep -q 'gestures resumed' "$tmp/app.err" || { echo "resume action not observed" >&2; cat "$tmp/app.err" >&2; exit 1; }

# Reload config (row 107): valid config kept, pad map preserved, windows remain.
click 16 16
click 60 107
sleep 0.4
grep -q 'config reloaded' "$tmp/app.err" || { echo "reload action not observed" >&2; cat "$tmp/app.err" >&2; exit 1; }
[[ "$(hud_count)" -ge 1 ]] || { echo "HUD missing after reload" >&2; exit 1; }
[[ "$(settings_count)" -ge 1 ]] || { echo "settings window lost after reload" >&2; exit 1; }

# Quit (row 175) -> clean exit, no leftover app windows.
click 16 16
click 60 175
for _ in $(seq 1 80); do kill -0 "$app_pid" 2>/dev/null || break; sleep 0.05; done
if kill -0 "$app_pid" 2>/dev/null; then echo "daemon did not quit from tray" >&2; cat "$tmp/app.err" >&2; exit 1; fi
wait "$app_pid"; rc=$?
app_pid=""
[[ "$rc" == 0 ]] || { echo "daemon exit code $rc after tray Quit" >&2; cat "$tmp/app.err" >&2; exit 1; }
sleep 0.2
[[ "$(hud_count)" == 0 ]] || { echo "leftover HUD window" >&2; exit 1; }
[[ "$(settings_count)" == 0 ]] || { echo "leftover settings window" >&2; exit 1; }
grep -q 'quitting from tray' "$tmp/app.err" || { echo "tray quit log missing" >&2; exit 1; }
echo "daemon-xvfb: OK"
