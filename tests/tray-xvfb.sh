#!/usr/bin/env bash
# Private-Xvfb XEmbed tray + popup menu test. Never touches the live display.
set -euo pipefail
cd "$(dirname "$0")/.."
for tool in Xvfb xdotool cc; do
  command -v "$tool" >/dev/null 2>&1 || { echo "Missing tool $tool (enter nix develop)." >&2; exit 1; }
done
tmp="$(mktemp -d)"
xvfb_pid=""
owner_pid=""
cleanup() {
  set +e
  [[ -n "$owner_pid" ]] && kill "$owner_pid" 2>/dev/null; wait "$owner_pid" 2>/dev/null
  [[ -n "$xvfb_pid" ]] && kill "$xvfb_pid" 2>/dev/null; wait "$xvfb_pid" 2>/dev/null
  rm -rf "$tmp"
}
trap cleanup EXIT

display_num=149
while [[ -e "/tmp/.X11-unix/X$display_num" ]]; do display_num=$((display_num + 1)); done
Xvfb ":$display_num" -screen 0 1920x1080x24 -nolisten tcp >"$tmp/xvfb.log" 2>&1 &
xvfb_pid=$!
export DISPLAY=":$display_num"
export LIBGL_ALWAYS_SOFTWARE=1
export TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1
ready=0
for _ in $(seq 1 100); do
  if xdpyinfo >/dev/null 2>&1; then ready=1; break; fi
  sleep 0.05
done
[[ "$ready" == 1 ]] || { echo "Xvfb not ready" >&2; cat "$tmp/xvfb.log" >&2; exit 1; }

cat > "$tmp/fake_tray.c" <<'C'
#include <X11/Xlib.h>
#include <X11/Xatom.h>
#include <stdio.h>
#include <unistd.h>
int main(void) {
    Display *d = XOpenDisplay(NULL);
    if (!d) return 1;
    int s = DefaultScreen(d);
    Window root = RootWindow(d, s);
    Window w = XCreateSimpleWindow(d, root, 0, 0, 400, 24, 0, 0, 0x202020);
    XSelectInput(d, w, StructureNotifyMask | SubstructureNotifyMask);
    XMapWindow(d, w);
    Atom tray = XInternAtom(d, "_NET_SYSTEM_TRAY_S0", False);
    Atom opcode = XInternAtom(d, "_NET_SYSTEM_TRAY_OPCODE", False);
    Atom manager = XInternAtom(d, "MANAGER", False);
    XSetSelectionOwner(d, tray, w, CurrentTime);
    XEvent announce = {0};
    announce.xclient.type = ClientMessage;
    announce.xclient.window = root;
    announce.xclient.message_type = manager;
    announce.xclient.format = 32;
    announce.xclient.data.l[0] = CurrentTime;
    announce.xclient.data.l[1] = tray;
    announce.xclient.data.l[2] = w;
    XSendEvent(d, root, False, StructureNotifyMask, &announce);
    XSync(d, False);
    printf("READY\n"); fflush(stdout);
    for (;;) {
        XEvent ev;
        XNextEvent(d, &ev);
        if (ev.type == ClientMessage && ev.xclient.message_type == opcode && ev.xclient.format == 32) {
            long code = ev.xclient.data.l[1];
            Window icon = (Window)ev.xclient.data.l[2];
            if (code == 0 && icon) {
                XReparentWindow(d, icon, w, 4, 4);
                XResizeWindow(d, icon, 24, 24);
                XMapWindow(d, icon);
                XSync(d, False);
                printf("DOCKED 0x%lx\n", (unsigned long)icon); fflush(stdout);
            }
        }
    }
}
C
cc "$tmp/fake_tray.c" -lX11 -o "$tmp/fake_tray"
"$tmp/fake_tray" >"$tmp/tray.out" 2>"$tmp/tray.err" &
owner_pid=$!
for _ in $(seq 1 80); do grep -q READY "$tmp/tray.out" && break; sleep 0.05; done
grep -q READY "$tmp/tray.out" || { echo "fake tray not ready" >&2; cat "$tmp/tray.err" >&2; exit 1; }
cargo test --test tray_xvfb -- --ignored --nocapture --test-threads=1
grep -q DOCKED "$tmp/tray.out" || { echo "tray icon did not dock" >&2; cat "$tmp/tray.out" >&2; exit 1; }
echo "tray-xvfb: OK"
