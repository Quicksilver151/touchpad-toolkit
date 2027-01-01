#!/usr/bin/env bash
# Private-Xvfb interactive settings-window test: real xdotool clicks driven by the
# TOUCHPAD_TOOLKIT_UI_TRACE=1 QA rect log. Never touches the live display.
set -euo pipefail
cd "$(dirname "$0")/.."
BIN="${TPT_BIN:-$PWD/target/release/touchpad-toolkit}"
for tool in Xvfb xdotool xwininfo xdpyinfo cc awk; do
  command -v "$tool" >/dev/null 2>&1 || { echo "Missing tool $tool (enter nix develop)." >&2; exit 1; }
done
[[ -x "$BIN" ]] || { echo "Missing binary $BIN (run cargo build --release)" >&2; exit 1; }
tmp="$(mktemp -d)"
xvfb_pid=""; owner_pid=""; app_pid=""; clip_pid=""
cleanup() {
  set +e
  [[ -n "$app_pid" ]] && kill -TERM "$app_pid" 2>/dev/null; wait "$app_pid" 2>/dev/null
  [[ -n "$owner_pid" ]] && kill "$owner_pid" 2>/dev/null; wait "$owner_pid" 2>/dev/null
  [[ -n "$clip_pid" ]] && kill "$clip_pid" 2>/dev/null; wait "$clip_pid" 2>/dev/null
  [[ -n "$xvfb_pid" ]] && kill "$xvfb_pid" 2>/dev/null; wait "$xvfb_pid" 2>/dev/null
  rm -rf "$tmp"
}
trap cleanup EXIT
fail() { echo "config-ui-edit-xvfb FAIL: $*" >&2; echo "--- app.err (tail) ---" >&2; tail -40 "$tmp/app.err" >&2 || true; exit 1; }

display_num=152
while [[ -e "/tmp/.X11-unix/X$display_num" ]]; do display_num=$((display_num + 1)); done
Xvfb ":$display_num" -screen 0 1920x1080x24 -nolisten tcp >"$tmp/xvfb.log" 2>&1 &
xvfb_pid=$!
export DISPLAY=":$display_num"
for _ in $(seq 1 100); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.05; done
xdpyinfo >/dev/null 2>&1 || fail "Xvfb not ready"
export LIBGL_ALWAYS_SOFTWARE=1 TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1 TOUCHPAD_TOOLKIT_UI_TRACE=1
export XDG_RUNTIME_DIR="$tmp/runtime"; mkdir -p "$XDG_RUNTIME_DIR"
cp config.toml "$tmp/config.toml"
: > "$tmp/app.err"

# Fake XEmbed owner (reuse helper from tray test).
sed -n '/^cat > "\$tmp\/fake_tray.c" <<'"'"'C'"'"'/,/^C$/p' tests/tray-xvfb.sh | sed '1d;$d' > "$tmp/fake_tray.c"
cc "$tmp/fake_tray.c" -lX11 -o "$tmp/fake_tray"
"$tmp/fake_tray" >"$tmp/tray.out" 2>"$tmp/tray.err" &
owner_pid=$!
for _ in $(seq 1 80); do grep -q READY "$tmp/tray.out" && break; sleep 0.05; done
grep -q READY "$tmp/tray.out" || fail "fake tray not ready"

# Minimal CLIPBOARD owner serving UTF8_STRING/TARGETS to test external paste.
cat > "$tmp/clip_owner.c" <<'C'
#include <X11/Xlib.h>
#include <X11/Xatom.h>
#include <string.h>
#include <stdio.h>
int main(int argc, char **argv) {
    if (argc < 2) return 1;
    Display *d = XOpenDisplay(NULL);
    if (!d) return 1;
    Window w = XCreateSimpleWindow(d, RootWindow(d, 0), 0, 0, 1, 1, 0, 0, 0);
    Atom clip = XInternAtom(d, "CLIPBOARD", False);
    Atom utf8 = XInternAtom(d, "UTF8_STRING", False);
    Atom targets = XInternAtom(d, "TARGETS", False);
    XSetSelectionOwner(d, clip, w, CurrentTime);
    XSync(d, False);
    printf("READY\n"); fflush(stdout);
    for (;;) {
        XEvent ev;
        XNextEvent(d, &ev);
        if (ev.type == SelectionClear) return 0;
        if (ev.type != SelectionRequest) continue;
        XSelectionRequestEvent *r = &ev.xselectionrequest;
        Atom property = r->property ? r->property : r->target;
        Atom type = None;
        int format = 8;
        const unsigned char *data = (const unsigned char *)argv[1];
        int n = (int)strlen(argv[1]);
        Atom list[3];
        if (r->target == targets) {
            list[0] = targets; list[1] = utf8; list[2] = XA_STRING;
            type = XA_ATOM; format = 32; data = (unsigned char *)list; n = 3;
        } else if (r->target == utf8 || r->target == XA_STRING) {
            type = r->target == utf8 ? utf8 : XA_STRING;
        } else {
            property = None;
        }
        if (property != None) {
            XChangeProperty(d, r->requestor, property, type, format, PropModeReplace, data, n);
        }
        XEvent reply = {0};
        reply.xselection.type = SelectionNotify;
        reply.xselection.requestor = r->requestor;
        reply.xselection.selection = r->selection;
        reply.xselection.target = r->target;
        reply.xselection.property = property;
        reply.xselection.time = r->time;
        XSendEvent(d, r->requestor, False, NoEventMask, &reply);
        XFlush(d);
    }
}
C
cc "$tmp/clip_owner.c" -lX11 -o "$tmp/clip_owner"
"$tmp/clip_owner" "from-clipboard" >"$tmp/clip.out" 2>"$tmp/clip.err" &
clip_pid=$!
for _ in $(seq 1 80); do grep -q READY "$tmp/clip.out" && break; sleep 0.05; done
grep -q READY "$tmp/clip.out" || fail "clipboard owner not ready"

"$BIN" --config "$tmp/config.toml" run --dry-run >"$tmp/app.out" 2>>"$tmp/app.err" &
app_pid=$!
for _ in $(seq 1 100); do grep -q DOCKED "$tmp/tray.out" && break; kill -0 "$app_pid" 2>/dev/null || fail "daemon exited early"; sleep 0.05; done
grep -q DOCKED "$tmp/tray.out" || fail "tray not docked"
sleep 0.3

wait_rect() { local name="$1"; for _ in $(seq 1 100); do grep -q "UI_RECT $name " "$tmp/app.err" && return 0; sleep 0.05; done; fail "no UI_RECT $name"; }
# Settings window created at root (80,80) on WM-less Xvfb; UI_RECT coords are client-local.
ui_rect() { grep "UI_RECT $1 " "$tmp/app.err" | tail -1; }
click_ui() {
  local name="$1"
  local line x y w h cx cy
  line=$(ui_rect "$name") || fail "no rect for $name"
  read -r _ _ x y w h <<<"$line"
  cx=$(awk -v x="$x" -v w="$w" 'BEGIN { printf "%d", 80 + x + w / 2 }')
  cy=$(awk -v y="$y" -v h="$h" 'BEGIN { printf "%d", 80 + y + h / 2 }')
  xdotool mousemove --sync "$cx" "$cy"
  sleep 0.15
  xdotool mousedown 1
  sleep 0.1
  xdotool mouseup 1
  sleep 0.25
}
click_tray() { xdotool mousemove --sync "$1" "$2" click 1; sleep 0.15; }
# Latest painted frame uniquely starts at nav-device (first drawn widget).
last_frame() { awk '/^UI_RECT nav-device /{buf=""} {buf=buf $0 "\n"} END{printf "%s", buf}' "$tmp/app.err"; }
# Wait until the latest painted frame contains present (optional) and not absent.
wait_frame_state() {
  local absent="$1" present="${2:-}" frame
  for _ in $(seq 1 100); do
    frame=$(last_frame)
    if [[ -n "$frame" && "$frame" != *"UI_RECT $absent "* \
      && (-z "$present" || "$frame" == *"UI_RECT $present "* ) ]]; then
      return 0
    fi
    sleep 0.05
  done
  fail "latest frame did not reach state (absent=$absent present=$present)"
}

# Open settings from tray Configure... (row 47).
click_tray 16 16
click_tray 60 47
for _ in $(seq 1 80); do xwininfo -root -tree 2>/dev/null | grep -q 'Touchpad Toolkit Settings' && break; sleep 0.05; done
xwininfo -root -tree 2>/dev/null | grep -q 'Touchpad Toolkit Settings' || fail "settings window did not open"
wait_rect nav-bindings
# Resize the window so the whole default Bindings editor is visible without scrolling
# (WM-less Xvfb: XResizeWindow keeps the top-left at 80,80).
win=$(xdotool search --name '^Touchpad Toolkit Settings$' | head -1)
[[ -n "$win" ]] || fail "could not find settings window id"
xdotool windowsize --sync "$win" 820 1000
sleep 0.3
xwininfo -id "$win" | grep -q 'Width: 820' || fail "settings window did not resize"
xwininfo -id "$win" | grep -q 'Height: 1000' || fail "settings window did not grow"

# Popup opacity animation/repaint deadlines must play without continuous input:
# open the Device selection ComboBox, then idle and require new painted frames.
wait_rect dev-mode
before=$(grep -c '^UI_RECT ' "$tmp/app.err")
line=$(ui_rect dev-mode)
read -r _ _ x y w h <<<"$line"
cx=$(awk -v x="$x" -v w="$w" 'BEGIN { printf "%d", 80 + x + w / 2 }')
cy=$(awk -v y="$y" -v h="$h" 'BEGIN { printf "%d", 80 + y + h / 2 }')
xdotool mousemove --sync "$cx" "$cy"
sleep 0.15
xdotool mousedown 1
sleep 0.08
xdotool mouseup 1
sleep 0.08
mid=$(grep -c '^UI_RECT ' "$tmp/app.err")
sleep 0.55
after=$(grep -c '^UI_RECT ' "$tmp/app.err")
[[ "$after" -gt "$mid" ]] || fail "animation repaint stalled while idle (before=$before mid=$mid after=$after)"
xdotool key Escape
sleep 0.2

# Navigate to Bindings and add a binding via real mouse click.
click_ui nav-bindings
wait_rect add-binding
wait_rect delete-binding-4
click_ui add-binding
wait_rect delete-binding-5

# New binding name is focused + fully selected: external CLIPBOARD paste replaces it.
sleep 0.2
xdotool key ctrl+v
sleep 0.5

# Save & Apply writes the pasted binding name and applies it to the session.
click_ui save-apply
for _ in $(seq 1 80); do grep -q 'configuration applied from settings window' "$tmp/app.err" && break; sleep 0.05; done
grep -q 'configuration applied from settings window' "$tmp/app.err" || fail "Save & Apply did not apply"
grep -q '^name = "from-clipboard"' "$tmp/config.toml" || fail "external clipboard paste did not replace the selected binding name"
grep -q '^command = "true"' "$tmp/config.toml" || fail "Save & Apply did not write command"

# Add another binding: type, Ctrl+A, Ctrl+C, overwrite, Ctrl+A, Ctrl+V copies it back.
wait_rect delete-binding-5
click_ui add-binding
wait_rect delete-binding-6
sleep 0.2
xdotool type --delay 25 "copy-src"
sleep 0.2
xdotool key ctrl+a
sleep 0.1
xdotool key ctrl+c
sleep 0.25
xdotool type --delay 25 "overwrite"
sleep 0.2
xdotool key ctrl+a
sleep 0.1
xdotool key ctrl+v
sleep 0.5
click_ui save-apply
for _ in $(seq 1 80); do [[ "$(grep -c 'configuration applied from settings window' "$tmp/app.err")" -ge 2 ]] && break; sleep 0.05; done
grep -q '^name = "copy-src"' "$tmp/config.toml" || fail "Ctrl+C/Ctrl+V copy-src binding not saved"
if grep -q '^name = "overwrite"' "$tmp/config.toml"; then fail "overwrite name unexpectedly saved"; fi

# Add a third binding (draft now dirty), then Reload -> confirm -> reload.
wait_rect delete-binding-6
click_ui add-binding
wait_rect delete-binding-7
sleep 0.15
xdotool type --delay 25 "dirty-bind"
sleep 0.2
click_ui reload
wait_rect confirm
click_ui confirm
# Confirm discard/reload; refreshed draft has 7 bindings (no index 7).
wait_frame_state delete-binding-7 delete-binding-6
if grep -q '^name = "dirty-bind"' "$tmp/config.toml"; then fail "Reload wrote dirty draft"; fi

# Reset defaults (draft clean after reload, so no confirmation): defaults have 5 bindings.
click_ui reset
wait_frame_state delete-binding-5 delete-binding-4
grep -q '^name = "copy-src"' "$tmp/config.toml" || fail "Reset must not write the file"

# Dirty Close -> confirm -> settings window closes; daemon and tray keep running.
click_ui close
wait_rect confirm
click_ui confirm
for _ in $(seq 1 80); do xwininfo -root -tree 2>/dev/null | grep -q 'Touchpad Toolkit Settings' || break; sleep 0.05; done
xwininfo -root -tree 2>/dev/null | grep -q 'Touchpad Toolkit Settings' && fail "settings window still open after discard+close"
grep -q 'settings window closed' "$tmp/app.err" || fail "settings window close not logged"
kill -0 "$app_pid" 2>/dev/null || fail "daemon exited when settings window closed"

# Quit from tray; clean exit.
click_tray 16 16
click_tray 60 175
for _ in $(seq 1 80); do kill -0 "$app_pid" 2>/dev/null || break; sleep 0.05; done
if kill -0 "$app_pid" 2>/dev/null; then fail "daemon did not quit from tray"; fi
wait "$app_pid"; rc=$?; app_pid=""
[[ "$rc" == 0 ]] || fail "daemon exit code $rc"
echo "config-ui-edit-xvfb: OK"
