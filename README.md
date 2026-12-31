# Touchpad Toolkit

Spatial touchpad gestures, gesture combinations, edge controls, zones, and
touchpad-driven HUD overlays for Linux/X11 — a feature superset of libinput-gestures
built around **absolute position detection**.

> **Status: Phase 0 complete — specification, roadmap, docs, tracked default config, and
> Nix dev shell exist. No application code or binary exists yet.** The next step is
> Phase 1 (Rust scaffold + pure gesture/zone/combo/control engine) when the owner opens
> it. See [`ROADMAP.md`](ROADMAP.md) for the phase checklist and [`PLAN.md`](PLAN.md)
> for the full program specification.

## What it will do

libinput-gestures answers *"how many fingers moved which way?"*. Touchpad Toolkit also
answers *"where did the touch start, where did it end, and what was happening on the pad
while the fingers were down?"* — then runs commands and draws pad-driven HUD widgets in
response.

**MVP target (Phases 1–4):**

- **libinput-gestures parity** — swipes in 4 cardinal directions (8 when any diagonal
  swipe is bound), pinch in/out, clockwise/anticlockwise rotation, holds and timed holds
  (`hold`, `hold+0.5`), exact or wildcard finger counts, configurable thresholds,
  timeouts, device selection (`auto`, `all`, exact name, or path), and dry-run/verbose
  debugging.
- **Spatial additions** — multi-finger taps, named rectangular zones (edges, corners,
  thirds, …), and bindings constrained by start zone and/or end zone.
- **Gesture combinations** — **sequential** combos (`[[sequences]]`: 2–6 gestures in
  order within a time window, e.g. 4-finger swipe up then 3-finger swipe left) and
  **simultaneous gate-anchored** combos (hold 1–3 anchor fingers in a `gate_zone` while
  the remaining fingers perform a swipe/pinch/hold/tap, e.g. anchor a thumb in the
  bottom-left while two fingers swipe). Gate anchors are detected from real contact
  positions and excluded from the active gesture's finger count and metrics.
- **Inline axis controls (sliders)** — swipe/drag along a zone for continuous actions:
  bottom-edge horizontal drag → vertical wheel scrolling (relative steps), media seek to
  an absolute percentage or relative seeking, left-edge vertical drag → brightness,
  right-edge vertical drag → volume. Commands receive shell-safe placeholders
  (`{value_pct}`, `{delta_pct}`, `{steps}`, `{delta_steps}`, …). Optional **small popup**
  (`overlay = true`) shows label, fill bar, and percent at top centre while adjusting.
- **Commands, not scripting** — every binding, sequence, axis update, and dock item runs
  a shell command or script via `/bin/sh -c`, with shell-safe placeholders. Extend it
  with `xdotool`, `wmctrl`, `brightnessctl`, `pactl`, media-player scripts, or your own
  tools. No embedded scripting runtime.
- **Quick-actions dock** — touch three fingers onto the top edge of the touchpad, slide
  left/right to highlight an action, lift all fingers to run it. The dock appears at the
  top centre of the screen above other windows, is driven by the touchpad (not the
  cursor), and is click-through.
- **Live pad map** — a click-through debug overlay toggled from the tray that shows
  zones, live contacts, and paused state; it keeps working while gestures are paused.
- **XEmbed systray** — Pause/Resume gestures, Reload config, Show/Hide pad map, Quit
  (matches the owner's polybar tray; no D-Bus/StatusNotifier dependency).
- **TOML config + CLI** — `run`, `list`, `check`, `init`, `replay`, a tracked annotated
  `config.toml` template, strict validation with clear errors, single-instance guard,
  transactional reload, clean signal/child handling.
- **X11 first** — Qtile + picom + polybar is the reference desktop. Normal operation is
  passive: the toolkit reads raw evdev multitouch alongside libinput and never takes the
  touchpad or moves the cursor itself.

**Post-MVP (planned, gated phases; see [`ROADMAP.md`](ROADMAP.md)):**

- A direct-`egui` configuration window (visual zone editor; bindings, combos, axes,
  docks, and theme editors; Apply/Save/Reload) opened from the tray (Phase 5).
- Capture-based continuous gestures — starting with four-finger drag to move the active
  floating window (Phase 6). Passive edge controls (scroll/seek/brightness/volume) are
  already in the MVP.
- Layers/modes, arbitrary concurrent gesture groups, multi-zone placement chords, radial
  menus, command grids, and a software numpad layer (Phase 7; low priority, along with
  separate investigation of the hardware dot LED).
- Wayland backend (Phase 8, backburner).

### Example interactions

| Touchpad input | Example action |
|---|---|
| 3-finger swipe left/right/up/down (anywhere outside the top-edge zone) | `xdotool key super+Left/Right/Up/Down` — focus neighbouring tiled windows in Qtile |
| 3-finger touch/drag in the top-edge zone | Open quick-actions dock; slide to **Close** (`wmctrl -c :ACTIVE:`), **Next layout** (`xdotool key super+Tab`), **Toggle float** (`xdotool key super+Escape`); lift to run |
| 4-finger tap | `xdotool key super+Escape` — toggle floating window |
| Optional diagonal binding, e.g. `3-finger-swipe-up-right` | `xdotool key ctrl+Tab` — next browser tab (enables 8-direction swipe recognition for 3-finger swipes) |
| Zone-constrained binding, e.g. `3-finger-swipe-left` with `zone = "left-edge"` | Desktop-defined workspace/window action at that edge |
| Sequential combo, e.g. `4-finger-swipe-up` then `3-finger-swipe-left` within 900 ms | Run the combo command; the final swipe's standalone binding is suppressed (tutorial example commented in `config.toml`) |
| Simultaneous gate combo, e.g. anchor one finger in `bottom-left` + 2-finger swipe left | Run the gated command while the anchor stays in-zone/within 10 mm; default 3-finger binding suppressed; anchor drift falls back (example commented in `config.toml`) |
| Bottom-edge horizontal drag (relative axis) | Vertical scroll via `xdotool click --repeat {steps} 5/4` (or any script) |
| Bottom-edge 3-finger horizontal drag (absolute or relative axis) | Seek media to absolute percent `{value_pct}` or relative `{delta_pct}`, with optional "Seek" popup slider |
| Left-edge vertical drag / right-edge vertical drag | Brightness / volume absolute percent (`brightnessctl`, `pactl`, or a script) with optional small popup (inverted so top = high) |
| 4-finger drag to move a floating window | Planned Phase 6 (needs temporary exclusive capture/pointer service) |
| Numpad / command grid / radial menu | Planned Phase 7 |

The first three rows are active defaults in [`config.toml`](config.toml); combos, axes,
and brightness/volume/seek examples are commented templates you can enable. The 4-finger
drag and numpad remain future scope.

## Architecture (planned)

```text
/dev/input/eventN  (protocol-B multitouch, read-only/passive, no grab)
  └─▶ input adapter: slot tracker + calibration → normalized contact frames
        └─▶ pure engine: swipes/pinches/holds/taps + zones + gate interpretations
              │            + sequential combo matcher + binding priority
              │            + quick-actions dock and axis controls (absolute/relative steps)
              ├─▶ action executor: /bin/sh -c, placeholders, async children reaped by SIGCHLD
              ├─▶ HUD painter: direct egui 0.29.1 → X11 ARGB override window → EGL/GLES3
              │     (top-centre popup: quick-actions dock or axis slider; pad map top right;
              │      all click-through)
              └─▶ XEmbed tray + menu on its own polled x11rb connection
```

- **Rust 1.99.1**, one foreground binary, single-threaded `poll(2)` loop, no async
  runtime, no helper daemon.
- **Approved crates:** `evdev`, `serde`, `toml`, `confy`, `x11rb`, `khronos-egl`, `glow`,
  direct `egui` 0.29.1 (`default-features = false`, `default_fonts`), `rustix`, `libc`.
  No `clap`, `eframe`/`winit`/`glutin`/`wgpu`, GTK/Qt, Tokio, or embedded scripting
  runtime. Adding a crate family requires owner approval recorded in `PLAN.md`.
- The HUD and future config GUI reuse the thin X11/EGL/egui painter pattern from the
  owner's [`fountain-of-colors`](../fountain-of-colors) project.
- Gesture/zone/combo/control semantics are specified precisely in [`PLAN.md`](PLAN.md)
  §6. The engine is deterministic and clock-free so replay traces and unit tests pin
  every edge case before code is written.

## Requirements (for the eventual binary)

- Linux with X11, a compositor (picom on the reference desktop) for transparent/rounded
  HUD pixels, a GPU with EGL/OpenGL ES 3, and an XEmbed tray host for the tray icon
  (polybar's tray). Without a compositor, gestures/tray still work but HUD corners may
  render opaquely. `run --headless` needs no X11.
- A protocol-B multitouch touchpad exposing `/dev/input/event*` and readable by your
  user (normally `input` group membership or a udev ACL; same requirement as
  libinput-gestures). Touchscreens and protocol-A devices are unsupported.
- `/bin/sh` plus whatever commands you configure (common choices: `xdotool` for key
  chords and scrolling, `wmctrl` for EWMH window actions, `brightnessctl`/`pactl`/media
  scripts for axes, your own scripts). These tools are not bundled or required by the
  daemon itself.
- A user session environment for `$XDG_CONFIG_HOME`/`$XDG_RUNTIME_DIR` (standard desktop
  sessions provide these).

## Development environment (Nix)

Phase 0 provides [`flake.nix`](flake.nix), [`flake.lock`](flake.lock),
[`.envrc`](.envrc), and [`rust-toolchain.toml`](rust-toolchain.toml). Enter the shell:

```sh
nix develop          # or: direnv allow
```

The shell pins nixpkgs-unstable and currently provides:

- **Rust 1.99.1** (`rustc`, `cargo`, `rustfmt`, `clippy`), Cargo 1.99.0
- **Build:** gcc/binutils/gnu make/pkg-config/gitMinimal
- **EGL/GLES3:** libglvnd `libGL` headers/libs; Mesa/GPU drivers come from the host at
  `/run/opengl-driver` (llvmpipe for private-Xvfb tests; real GPU for performance)
- **X11:** libx11, libxext (XShape), libxrandr, libxfixes, libxcb, xorgproto
- **QA/debug:** Xvfb, xwininfo, xprop, xrandr, xdpyinfo, xdotool, wmctrl, xwd, evtest
- `LD_LIBRARY_PATH` for the shell's EGL/GLES/X11 libs and `RUST_BACKTRACE=1`; real
  `/dev/input/*`, `/dev/uinput`, `/dev/dri/*` are host-provided and not bundled

Verified at Phase 0:

```sh
nix flake check --no-build
nix develop -c rustc --version      # rustc 1.99.1 (58fc8f9c3 2026-10-13)
nix develop -c cargo --version      # cargo 1.99.0 (5f94df478 2026-08-27)
nix develop -c pkg-config --modversion egl glesv2 x11 xext xrandr xfixes
# 1.5 / 3.2 / 1.8.14 / 1.3.7 / 1.5.5 / 6.0.2
```

A C probe compiled/linked EGL+GLES3+X11+XShape+RandR headers/libs, and a private
`Xvfb :97 -screen 0 1920x1080x24` (1920×1080, root depth 24, RandR 1920×1080) started and
was cleaned up without touching the live display. Full evidence is in
[`ROADMAP.md`](ROADMAP.md) R0.2.

## Planned usage (not implemented yet)

```text
touchpad-toolkit [--help] [--version]
touchpad-toolkit [--config PATH] run    [--headless] [--dry-run] [--verbose]
touchpad-toolkit [--config PATH] list
touchpad-toolkit [--config PATH] check
touchpad-toolkit [--config PATH] init   [--force]
touchpad-toolkit [--config PATH] replay [--dry-run] [--verbose] TRACE
```

- `run` — run the foreground daemon (passive evdev reader + HUD + tray). If the default
  XDG config is missing, the tracked template is created at
  `$XDG_CONFIG_HOME/touchpad-toolkit/config.toml`. `--headless` disables X11/tray/HUD;
  `--dry-run` logs commands instead of executing them; `--verbose` logs decisions.
- `list` — show touchpad candidates, support status, ranges/resolution. Use it to find
  the exact name for `device.mode = "name"`.
- `check` — validate the config and print `OK: <B> bindings, <S> sequences, <A> axes, <Z>
  zones, <D> docks`.
- `init [--force]` — write the annotated default config to the XDG/default or
  `--config` path.
- `replay [--dry-run] [--verbose] TRACE` — run a synthetic contact trace through the
  full engine (including gates, sequences, docks, and absolute/relative axes) without a
  touchpad or X11; prints/dispatches the commands that would fire (one rendered command
  per line). See [`PLAN.md`](PLAN.md) §4.7 for the simple text trace format.
- Tray menu target: Pause/Resume gestures, Reload config, Show/Hide pad map, Quit.
  A **Configure…** item arrives with the Phase 5 GUI.

## Configuration preview

The tracked [`config.toml`](config.toml) is the annotated template and source of the
generated default config. Every key is validated strictly by `check` — unknown keys,
unknown zones, malformed gestures, and out-of-range values are errors, never silently
clamped. The full schema and rules are in [`PLAN.md`](PLAN.md) §5–§6.

```toml
[device]
mode = "auto"            # "auto" | "all" | "name" | "path"
name = ""                # exact evdev name when mode = "name"
path = ""                # input node/symlink when mode = "path"
swap_xy = false
invert_x = false
invert_y = false
width_mm = 100.0         # fallback only when resolution is unavailable
height_mm = 70.0

[engine]
swipe_threshold_mm = 25.0
pinch_threshold_mm = 15.0
rotate_threshold_deg = 15.0
tap_max_ms = 250
tap_slop_mm = 8.0
hold_ms = 500
hold_slop_mm = 8.0
gate_slop_mm = 10.0      # max drift of held anchor finger(s) for simultaneous combos
timeout_ms = 1500        # 0 = no timeout for non-hold gestures

[zones]
top-edge = { rect = [0.0, 0.0, 100.0, 12.0] }   # percent of the calibrated pad

[hud]
item_width = 132.0
item_height = 44.0
item_gap = 8.0
padding = 10.0
margin_top = 16.0
corner_radius = 12.0
font_size = 15.0
background = "#1e1e2e"
surface = "#313244"
border = "#45475a"
text = "#cdd6f4"
accent = "#89b4fa"
accent_text = "#1e1e2e"

[[bindings]]
name = "focus-left"
gesture = "3-finger-swipe-left"
command = "xdotool key super+Left"
# + focus-right, focus-up, focus-down, toggle-floating (4-finger-tap) in the tracked file

[[docks]]
name = "quick-actions"
zone = "top-edge"
fingers = 3
hold_ms = 0
items = [
  { label = "Close", command = "wmctrl -c :ACTIVE:" },
  { label = "Next layout", command = "xdotool key super+Tab" },
  { label = "Toggle float", command = "xdotool key super+Escape" },
]
```

Commented templates in [`config.toml`](config.toml) show how to enable combinations and
edge controls (uncomment the matching edge zones in `[zones]`):

```toml
# Sequential combination: 4-finger swipe up, then 3-finger swipe left within 900 ms.
# The completed sequence suppresses the final gesture's standalone binding.
[[sequences]]
name = "swipe-up-then-left"
window_ms = 900
command = "xdotool key super+shift+Left"
steps = [
  { gesture = "4-finger-swipe-up" },
  { gesture = "3-finger-swipe-left" },
]

# Simultaneous combo: anchor one finger in bottom-left while two fingers swipe left
# (2 active fingers + 1 anchor = 3 total contacts).
[[bindings]]
name = "anchored-two-finger-swipe-left"
gesture = "2-finger-swipe-left"
gate_zone = "bottom-left"
gate_fingers = 1
command = "xdotool key super+ctrl+Left"

# Bottom-edge horizontal drag → silent relative vertical scroll.
[[axes]]
name = "bottom-edge-scroll"
zone = "bottom-edge"
axis = "x"
fingers = 1
mode = "relative"
step_pct = 3.0
overlay = false
command = "if [ {delta_steps} -gt 0 ]; then xdotool click --repeat {steps} 5; else xdotool click --repeat {steps} 4; fi"

# Left-edge vertical drag → brightness (top = high) with a small popup slider.
[[axes]]
name = "brightness"
zone = "left-edge"
axis = "y"
fingers = 1
mode = "absolute"
step_pct = 1.0
invert = true
label = "Brightness"
overlay = true
command = "brightnessctl set {value_pct}%"

# Right-edge vertical drag → volume (top = high) with a small popup slider.
[[axes]]
name = "volume"
zone = "right-edge"
axis = "y"
fingers = 1
mode = "absolute"
step_pct = 1.0
invert = true
label = "Volume"
overlay = true
command = "pactl set-sink-volume @DEFAULT_SINK@ {value_pct}%"
```

The same pattern handles media seeking: set `zone = "bottom-edge"`, `axis = "x"`,
`mode = "absolute"`, `overlay = true`, `label = "Seek"`, and a command/script receiving
`{value_pct}`; or `mode = "relative"` with `{delta_pct}` for relative seeking. All of
these examples are commented out by default (the tracked default only enables the
3-finger swipes, 4-finger tap, and top-edge dock).

**Gesture grammar** (canonical; `N` exact 2–5 for swipes/pinches/taps, 1–5 for holds;
omit `N-finger-` for any active count):

```text
[N-finger-]swipe-left|right|up|down|up-left|up-right|down-left|down-right
[N-finger-]pinch-in|out|clockwise|anticlockwise
[N-finger-]hold[+SECONDS]        # e.g. hold+0.5, 3-finger-hold+1.0
[N-finger-]tap                    # multi-finger taps only
```

Optional `zone = "name"` constrains the start centroid; `end_zone = "name"` constrains
where it finishes. Optional `gate_zone = "name"` + `gate_fingers = 1..3` (default 1)
anchor that many contacts inside the zone while the remaining contacts perform the
gesture; anchors are excluded from the gesture's finger count and metrics and must stay
in-zone within `gate_slop_mm`. With no diagonal consumers, swipes are classified
cardinal-only (dominant axis); adding any diagonal binding **or sequence step** enables
8-direction recognition for that finger count and gate tag (same for rotation pinch).
Exact finger counts beat wildcards, zoned bindings beat unconstrained ones, and holds
pick the largest configured delay not exceeding the hold duration. If a gated gesture
candidate matches a configured gated binding/step, it wins over the ungated 3-finger-like
interpretation of the same total contacts. Full rules: [`PLAN.md`](PLAN.md) §6.2–§6.3.

**Sequential combinations:** each `[[sequences]]` step is a binding-like matcher (no
command); the next step must complete within `window_ms` of the previous step's
completion (`50..=10000` ms). On completion, the sequence command fires and the final
gesture's standalone binding is suppressed; only the longest completed sequence wins
(ties: earliest config). Intermediate steps still fire their own bindings, so prefer
leader gestures with no standalone binding. Pause/reload/reset clear partial progress;
there is no HUD indicator for pending combos.

**Command placeholders** (values shell-single-quote escaped; unknown `{...}` left
untouched):

- Bindings and sequence commands (sequence values come from the final step):
  `{gesture}`, `{fingers}`, `{zone}`, `{end_zone}`, `{dx_mm}`, `{dy_mm}`,
  `{duration_ms}`.
- Axis commands only: `{axis}`, `{zone}`, `{value}`, `{value_pct}`, `{steps}`,
  `{delta_steps}`, `{delta_pct}`.
- Dock item commands are literal (no placeholders).

**Inline controls (dock + axes):** at touch start/restart, docks are checked first in
config order, then axes; the first matching control (`fingers` total contacts with start
centroid in `zone`) claims the touch sequence. A quick-actions dock selects an item by
pad x in equal segments and commits on full lift. An axis maps the centroid along its
`axis` across the zone (`0..1`, optionally inverted) and drives a command: **absolute**
mode emits on open and whenever the quantized `step_pct` bucket changes; **relative**
mode accumulates movement into whole `step_pct` steps and emits at most one coalesced
update per frame (`{steps}`, signed `{delta_steps}`, `{delta_pct}`), dropping any
sub-step remainder on release. `overlay = true` shows the small top-centre popup slider
(label, accent fill, integer percent) while active; `overlay = false` (e.g. scrolling)
shows nothing. With `hold_ms > 0` the control only opens after the fingers remain still
within `tap_slop_mm` for that long. Pause/reload/quit close controls without
commit/update; the top-centre popup slot is shared (most recently opened active dock or
overlay-enabled axis). Default dock trigger: three fingers in the top 12% of the pad.

## Planned tests and QA (Phases 1–4)

- Pure engine/config/grammar/zone/trace unit tests and replay fixtures with deterministic
  timestamps (no sleeps, no hardware), covering gate-anchored combos, sequential
  combinations, dock behavior, and absolute/relative axis quantization/steps.
- Synthetic raw-evdev tests; opt-in `/dev/uinput` virtual touchpad when available.
- Action tests using temp-dir fake scripts only — never synthetic keys/window actions,
  volume, or brightness changes on the live display.
- Headless egui tests + private-Xvfb HUD/tray scripts for dock states, axis slider
  popup, pad map, and tray menu, using
  `LIBGL_ALWAYS_SOFTWARE=1 TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1` (test-only opt-in; Xvfb
  validates geometry/behavior, never real-GPU performance or real compositing).
- Real-desktop QA only with owner permission: real touchpad, quick-actions dock and axis
  popups above windows, pad map, polybar tray, combo/axis marker scripts (real
  volume/brightness/key actions only if authorized), reload/pause/quit cleanup, and 60 s
  idle/active + 10-min soak budgets on real hardware. Provisional budgets and methods are
  in [`PLAN.md`](PLAN.md) §10.3.

## Limitations / deferred work (MVP)

- **No binary exists yet.** Everything above describes the specified MVP.
- No GUI config editor in the MVP (edit TOML; `check`, `replay`, and the pad map help).
  A direct-`egui` settings window is the first post-MVP feature (Phase 5).
- No exclusive capture or pointer/window dragging; four-finger drag to move a floating
  window is Phase 6. Normal operation is strictly passive, so the pointer still moves
  while performing gestures, combos, dock selection, or edge-axis drags.
- No layers, arbitrary concurrent recognition of independent gestures on disjoint finger
  groups, multi-zone placement chords, radial menus, command grids, numpad layer, or
  mouse-clickable overlay items (Phase 7). Simultaneous combinations in the MVP are
  limited to gate-anchored gestures (held anchor finger(s) in one gate zone). The
  hardware dot LED next to the calculator icon is a separate, low-priority hardware
  investigation.
- Sequence steps match at gesture completion; intermediate steps may still fire their
  own bindings, and pending sequences have no HUD indicator. Axis controls dispatch at
  most one command per frame per axis (multiple relative steps coalesced into `{steps}`)
  and are quantized by `step_pct`; the toolkit has no built-in scroll/media/volume/
  brightness backend — your configured commands/scripts perform those effects.
- Axis popup sliders and the quick-actions dock share one top-centre popup slot; only
  the most recently opened active one is shown (multi-device edge case).
- No Wayland support yet (Phase 8). X11 only.
- Protocol-B touchpads only; primary monitor only; per-device calibration profiles,
  polygon/circular zones, per-app conditions, and custom HUD fonts/icons are deferred.
- HUD transparency requires a compositor; labels use egui's default font coverage.
- `mode = "all"` runs independent recognizers per touchpad, but the MVP pad map draws
  contacts for the first selected device on the shared pad frame.
- Device loss is fatal in the MVP (clean up + exit 1; restart to recover). No file watcher:
  reload via tray, restart, or `replay`.
- Configs are trusted local files; commands run with your user's privileges. No embedded
  scripting/plugin system is planned — commands and scripts are the extension mechanism.

## Documentation map

- [`PLAN.md`](PLAN.md) — program specification: MVP + post-MVP scope, parity reference,
  stack, architecture, CLI/trace format, config schema/validation, engine/combo/control
  semantics, HUD/tray, lifecycle, tests, budgets, sign-off.
- [`ROADMAP.md`](ROADMAP.md) — phases 0–8, task checklist, verification evidence, change
  log. Phase 0 is complete; Phase 1 is gated until the owner opens it.
- [`AGENTS.md`](AGENTS.md) — working rules: planning gate, dependency approval, plan-first
  workflow, commits, testing/measurement discipline, pitfalls.
- [`config.toml`](config.toml) — annotated default/reference configuration.

## Reference and license notes

- [`libinput-gestures`](https://github.com/bulletmark/libinput-gestures) (GPL-3.0-or-later)
  is a behavioral reference only for parity; no code or config text is copied into this
  repo. Commands/scripts replace its internal helpers.
- The owner's fountain-of-colors project is the structural reference for docs, Nix dev
  shell, XEmbed tray, and the thin X11/EGL/egui painter. If its Spleen 8×16 bitmap font
  (BSD-2-Clause, Frederic Cambus) or painter code is adapted, the applicable copyright
  and license notices will be retained in the source and documented here.
- No project license has been chosen yet.
