# Touchpad Toolkit

Spatial touchpad gestures, gesture combinations, edge controls, zones, and
touchpad-driven HUD overlays for Linux/X11 — a feature superset of libinput-gestures
built around **absolute position detection**.

> Touchpad Toolkit is under active development. This README describes the intended
> user-facing behavior; see [`ROADMAP.md`](ROADMAP.md) for implementation status.

## Features

- **libinput-gestures parity**
  - Swipes in 4 cardinal directions (8 when diagonal swipes are configured)
  - Pinch in/out and clockwise/anticlockwise rotation
  - Holds and timed holds (`hold`, `hold+0.5`)
  - Exact finger counts or any count, with exact-count priority
  - Configurable thresholds, hold timing, timeouts, and device selection (`auto`,
    `all`, exact name, or device path)
- **Absolute-position awareness**
  - Named rectangular zones for edges, corners, thirds, or any region of the pad
  - Bindings constrained by starting zone and/or ending zone
  - Multi-finger taps
- **Gesture combinations**
  - **Sequential**: two to six gestures performed in order within a configurable time
    window (e.g. 4-finger swipe up, then 3-finger swipe left)
  - **Simultaneous**: hold one to three anchor fingers in a gate zone while the
    remaining fingers perform a swipe, pinch, hold, or tap
- **Edge controls (inline axes)**
  - Drag along a zone to produce an absolute or relative value
  - **Native media seek** on the default bottom edge: one-finger horizontal drag scrubs
    the active MPRIS2 player (browsers, VLC, mpv + `mpv-mpris`) in absolute timeline mode
    or fixed-time-step relative mode
  - Left-edge drag for brightness, right-edge drag for volume — driven by commands or
    scripts you configure
  - `on_leave` setting when the finger drifts out of the trigger zone: `continue`,
    `cancel`, or (media seek) `undo` back to the starting playback position
  - Optional small popup while adjusting: label/fill/percentage for command axes, or
    track title + elapsed/total time + timeline for media seek
  - Pointer lock enabled by default (including media-seek scrubs): confines the X11
    pointer while an axis, quick-actions dock, or potential non-tap gesture is active
    so the cursor cannot move; released immediately when the gesture ends/cancels.
    Disable with `[engine] lock_pointer = false`.
- **Graphical configuration editor (MVP)**
  - Tray **Configure…** opens or focuses a Catppuccin-Mocha-styled settings window with a
    lavender accent, square styling, compact spacing, sidebar navigation with full-height
    active marker, compact categorized forms (stretched text/multiline command fields;
    fixed-size right-aligned combos/numbers/buttons with centered combo labels and one
    height), two-column groups for related short controls, card sections, and a
    single-row sticky status/action footer,
    for editing the same TOML configuration: device selection/calibration, thresholds,
    visual zone editor, bindings, sequential combinations, gate anchors, axes, dock items,
    and HUD theme (including a draggable pad-map placement preview)
  - Real text fields with clipboard copy/cut/paste (X11 `CLIPBOARD`, including
    clipboard-history managers), select-all/undo/redo, UTF-8, and XIM input methods
    (mozc/fcitx/ibus); new item names are focused and fully selected for instant typing
  - Apply/Save & Apply, Reload from file, Reset defaults, close, inline validation, and
    dirty-state protection — no hidden second config
- **On-screen overlays**
  - Quick-actions dock at the top of the screen, driven by touchpad position and
    committed when you lift your fingers
  - Optional adjustment popups for axes (brightness, volume, seek, …)
  - Live pad map for seeing zones and contacts, toggled from the tray; drag the card
    anywhere on the primary monitor and its `[hud]` position is saved on release
  - Click-through top-centre overlays above other windows; no focus stealing (the pad-map
    card is the only pointer-draggable overlay)
- **Systray**
  - XEmbed tray icon with **Configure…** (opens or focuses the graphical configuration
    editor), Pause/Resume gestures, Reload config, Show/Hide pad map, and Quit
- **Commands, not scripting**
  - Every binding, sequence, axis update, and dock item runs a shell command or script
  - Shell-safe placeholders such as `{gesture}`, `{value_pct}`, `{delta_pct}`, and
    `{steps}` let your scripts react precisely
- **TOML configuration**
  - One strict, validated config file; mistakes are reported clearly
  - Normal operation is passive: the toolkit reads raw touchpad input alongside
    libinput and never grabs the touchpad or moves the cursor itself

## Example interactions

| Touchpad input | Example action |
|---|---|
| 3-finger swipe left/right/up/down | `xdotool key super+Left/Right/Up/Down` — focus neighbouring tiled windows in Qtile |
| 3 fingers landing in the top-edge zone, sliding left/right, then lifting | Quick-actions dock: **Close** (`wmctrl -c :ACTIVE:`), **Next layout** (`xdotool key super+Tab`), **Toggle float** (`xdotool key super+Escape`) |
| 4-finger tap | `xdotool key super+Escape` — toggle floating window |
| `4-finger-swipe-up`, then `3-finger-swipe-left` within 900 ms | Run a combo command; the final swipe's standalone binding is suppressed |
| One anchor finger in `bottom-left` while two fingers swipe left | Run a gated command; the anchor must stay in its zone within 10 mm, otherwise the normal 3-finger binding applies |
| One-finger bottom-edge horizontal drag | Native media seek (absolute timeline position by default; relative fixed-time steps optional), with optional media popup; leaving the zone can cancel or undo |
| Bottom-edge horizontal scripted drag | Vertical scrolling via `xdotool click --repeat {steps} 5/4`, or any script (commented sample) |
| Left-edge / right-edge vertical drag | Brightness / volume via `brightnessctl` / `wpctl` (top = high, with popup) |

The focus swipes, four-finger tap, quick-actions dock, side-edge brightness/volume bars,
and one-finger bottom-edge media seek are enabled in the default
[`config.toml`](config.toml). Combo, gate, and scripted scroll examples are commented
templates ready to enable.

## How it works

```text
  Touchpad hardware
  /dev/input/eventN  (multitouch protocol B, read-only and passive — no grab)
          │
          ▼
  ┌───────────────────────────── Input adapter ─────────────────────────────┐
  │  slot/tracking-ID parser · calibration (swap/invert) · mm geometry      │
  └───────────────────────────────────┬─────────────────────────────────────┘
                                      │ normalized contact frames
                                      ▼
  ┌────────────────────────── Pure gesture engine ──────────────────────────┐
  │  gesture classification: swipe · pinch/rotate · hold · tap             │
  │  zones · gate-anchored simultaneous combos · sequential combos         │
  │  inline controls: quick-actions dock · absolute/relative axes          │
  └───────┬───────────────────────────────┬─────────────────────────┬──────┘
          │ commands / media intents      │ HUD state               │ raw contacts + zones
          ▼                               ▼                         ▼
  ┌────────────────┐        ┌──────────────────────────┐   ┌─────────────────────┐
  │ Action runner  │        │ Top-centre popup slot    │   │ Pad map overlay     │
  │ /bin/sh -c     │        │ dock · axis · media card │   │ (top-right, on      │
  │ placeholders   │        │                          │   │  toggle from tray)  │
  └───────┬────────┘        └──────────────────────────┘   └─────────────────────┘
          │ async children (reaped)     click-through X11 overlays, above windows
          ▼
  xdotool · wmctrl · brightnessctl · wpctl · your scripts
  Media seek worker (optional thread): MPRIS2 over session D-Bus → player

  ┌────────────────────────── XEmbed systray ───────────────────────────────┐
  │  Pause/Resume gestures · Reload config · Show/Hide pad map · Quit       │
  └──────────────────────────────────────────────────────────────────────────┘
```

All gesture, combination, and overlay logic is deterministic and pad-driven. Each HUD
widget is drawn in its own tightly sized window (one click-through top-centre popup and
one draggable pad-map card), so compositor blur and shadows only cover the visible widget
instead of a full-screen strip. All toolkit UI is square — HUD windows/inner bars, settings
cards/buttons/toggles, tray menu and icon — and HUD windows paint full-bleed backgrounds;
only the compositor may round outer HUD window corners. The toolkit observes the touchpad
alongside your existing desktop stack; it does not replace libinput, the window manager,
or your cursor.

## Requirements

- Linux with X11 and a compositor (picom on the reference desktop) for optional
  compositor-rounded/translucent HUD overlays. The toolkit itself renders all UI square;
  without a compositor the HUD is still usable with square corners.
  `run --headless` needs no X11.
- A protocol-B multitouch touchpad (Linux evdev multitouch with slots and tracking IDs)
  readable by your user — normally via the `input` group or a udev ACL.
- A GPU with EGL/OpenGL ES 3 for the HUD overlays.
- `libX11` for the settings window's keyboard/XIM text input (already present on X11 desktops).
- An XEmbed system tray host for the tray icon (for example polybar's tray).
- `/bin/sh` and whatever commands/tools you configure: `xdotool`, `wmctrl`,
  `brightnessctl`, `wpctl`, or your own scripts. These are not bundled; the toolkit
  itself only runs the commands you write. The default config enables left-edge
  **Brightness** (`brightnessctl`) and right-edge **Volume** (`wpctl`) axes.
- For the default bottom-edge **Seek** axis: a session D-Bus with an MPRIS2-capable
  player. Firefox, Chromium/Chrome-based browsers, and VLC expose MPRIS themselves
  (when a site uses the Media Session API); **mpv needs the `mpv-mpris` plugin**.
  Media backend absence is non-fatal: all other gestures and axes still work.

## Build

The supported build environment is the pinned Nix flake:

```sh
nix develop
cargo build --release
```

The binary is written to `target/release/touchpad-toolkit`. Run the test suite with:

```sh
nix develop -c cargo test
```

## Usage

```text
touchpad-toolkit [--help] [--version]
touchpad-toolkit [--config PATH] run    [--headless] [--show-pad-map] [--dry-run] [--verbose]
touchpad-toolkit [--config PATH] list
touchpad-toolkit [--config PATH] check
touchpad-toolkit [--config PATH] init   [--force]
touchpad-toolkit [--config PATH] replay [--dry-run] [--verbose] TRACE
```

- `run` — run the foreground daemon (passive touchpad reader, X11 HUD, and XEmbed tray). If the default
  config is missing, the default template is created at
  `$XDG_CONFIG_HOME/touchpad-toolkit/config.toml`. `--headless` disables X11 and the HUD;
  `--show-pad-map` displays the live pad map at startup; `--dry-run` logs commands instead
  of executing them; `--verbose` logs gesture and dispatch decisions.
- `list` — show touchpad candidates and support status. Use it to find the exact name for
  `device.mode = "name"`.
- `check` — validate the config and print
  `OK: <B> bindings, <S> sequences, <A> axes, <Z> zones, <D> docks`.
- `init [--force]` — write the annotated default config to the XDG path or `--config`.
- `replay [--dry-run] [--verbose] TRACE` — feed a synthetic contact trace through the
  engine without a touchpad or X11; prints or dispatches the commands that would fire.
  The trace format is described in [`PLAN.md`](PLAN.md) §4.7.
- Tray menu: Configure… (opens or focuses the settings window), Pause/Resume gestures,
  Reload config, Show/Hide pad map, Quit.
- The current development build implements the core, X11 HUD, XEmbed tray, and the
  settings window opened from tray **Configure…** (`check`, `init`, `list`, `replay`,
  `run`, and `run --headless`). Some interactive QA and budget sign-off items remain.
- `--config PATH` may be given before or after the subcommand. Without it, the config
  path is `$XDG_CONFIG_HOME/touchpad-toolkit/config.toml` (normally
  `~/.config/touchpad-toolkit/config.toml`).

## Configuration

[`config.toml`](config.toml) is the annotated default and reference configuration. The
file is validated strictly: unknown keys, unknown zones, malformed gestures, and
out-of-range values are errors — nothing is silently clamped. Full schema and behavior
rules live in [`PLAN.md`](PLAN.md).

Key sections:

```toml
[device]
mode = "auto"            # "auto" | "all" | "name" | "path"
name = ""                # exact evdev name when mode = "name"
path = ""                # input node or symlink when mode = "path"
swap_xy = false
invert_x = false
invert_y = false
width_mm = 100.0         # fallback only when the device reports no resolution
height_mm = 70.0

[engine]
swipe_threshold_mm = 25.0
pinch_threshold_mm = 15.0
rotate_threshold_deg = 15.0
tap_max_ms = 250
tap_slop_mm = 8.0
hold_ms = 500
hold_slop_mm = 8.0
gate_slop_mm = 10.0      # max drift of held anchor fingers for simultaneous combos
timeout_ms = 1500        # 0 = no timeout for non-hold gestures
lock_pointer = true      # confine the X11 pointer while an axis/dock/potential gesture is active

[zones]
top-edge = { rect = [0.0, 0.0, 100.0, 12.0] }      # percentages of the calibrated pad
left-edge = { rect = [0.0, 12.0, 10.0, 76.0] }
right-edge = { rect = [90.0, 12.0, 10.0, 76.0] }

[hud]
item_width = 132.0
item_height = 44.0
item_gap = 8.0
padding = 10.0
margin_top = 16.0
pad_map_x = 1.0          # pad-map card position 0..1 within 20 px inset (1,0 = top-right)
pad_map_y = 0.0
corner_radius = 0.0     # legacy, ignored; all toolkit UI is square
font_size = 15.0
background = "#1e1e2e"   # Catppuccin Mocha palette with lavender accent
surface = "#313244"
border = "#45475a"
text = "#cdd6f4"
accent = "#b4befe"
accent_text = "#1e1e2e"

[[bindings]]
name = "focus-left"
gesture = "3-finger-swipe-left"
command = "xdotool key super+Left"

# Enabled by default: side-edge brightness and volume bars with popups.
# Relative mode keeps a stored level (starts at 50%), so {value_pct} stays the target
# level while {delta_pct}/{delta_steps}/{steps} describe each detected movement.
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
command = "wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%"

# Relative volume variant: each gesture swipes the stored level up/down from 50%
# and {value_pct} is the new stored target level for the same command.
# [[axes]]
# name = "volume"
# zone = "right-edge"
# axis = "y"
# fingers = 1
# mode = "relative"
# step_pct = 1.0
# invert = true
# label = "Volume"
# overlay = true
# command = "wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%"

# Enabled by default: one-finger bottom-edge native MPRIS2 seek with popup.
# Switch mode to "relative" and add seek_step_ms (100..=60000) for fixed time steps.
[media]
player = "auto"

[[axes]]
name = "seek"
zone = "bottom-edge"
axis = "x"
fingers = 1
hold_ms = 0
action = "media_seek"
mode = "absolute"
step_pct = 0.5
on_leave = "undo"
label = "Seek"
overlay = true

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

### Gestures

Canonical gesture strings (`N` is 2–5 for swipes, pinches, and taps, 1–5 for holds;
omit `N-finger-` for any active count):

```text
[N-finger-]swipe-left|right|up|down|up-left|up-right|down-left|down-right
[N-finger-]pinch-in|out|clockwise|anticlockwise
[N-finger-]hold[+SECONDS]        # e.g. hold+0.5, 3-finger-hold+1.0
[N-finger-]tap                    # multi-finger taps only
```

Optional constraints for bindings and sequence steps:

- `zone = "name"` — the starting centroid must be inside this zone
- `end_zone = "name"` — the finishing centroid must be inside this zone
- `gate_zone = "name"` and `gate_fingers = 1..3` (default 1) — simultaneous
  combination: that many anchor contacts must start in the gate zone and remain there
  (within `gate_slop_mm`) while the remaining contacts perform the gesture. Anchors are
  excluded from the gesture's finger count and metrics.

When no diagonal consumer (binding or sequence step) exists for a finger count, swipes
are classified cardinal-only by dominant axis. Adding any diagonal binding or step
enables 8-direction recognition for that finger count and gate tag; the same applies to
rotation pinch. Exact finger counts beat wildcards, zoned bindings beat unconstrained
ones, and holds choose the largest configured delay not exceeding the hold duration.
When a gated gesture matches a gated binding or step, it takes priority over the ungated
interpretation of the same contacts.

### Sequential combinations and edge controls

Uncomment the relevant examples in [`config.toml`](config.toml):

```toml
# 4-finger swipe up, then 3-finger swipe left within 900 ms
[[sequences]]
name = "swipe-up-then-left"
window_ms = 900
command = "xdotool key super+shift+Left"
steps = [
  { gesture = "4-finger-swipe-up" },
  { gesture = "3-finger-swipe-left" },
]

# Anchor one finger in bottom-left while two fingers swipe left
[[bindings]]
name = "anchored-two-finger-swipe-left"
gesture = "2-finger-swipe-left"
gate_zone = "bottom-left"
gate_fingers = 1
command = "xdotool key super+ctrl+Left"

# Bottom-edge horizontal drag -> relative vertical scroll (no popup)
[[axes]]
name = "bottom-edge-scroll"
zone = "bottom-edge"
axis = "x"
fingers = 1
mode = "relative"
step_pct = 3.0
overlay = false
command = "if [ {delta_steps} -gt 0 ]; then xdotool click --repeat {steps} 5; else xdotool click --repeat {steps} 4; fi"

# Left-edge vertical drag -> brightness, top = high, with popup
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

# Right-edge vertical drag -> volume, top = high, with popup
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
command = "wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%"

# Native media seek (same action as the default bottom-edge axis)
[[axes]]
name = "seek"
zone = "bottom-edge"
axis = "x"
fingers = 1
action = "media_seek"
mode = "absolute"       # or "relative" with seek_step_ms = 5000
step_pct = 0.5
on_leave = "undo"       # continue | cancel | undo (undo only for media_seek)
label = "Seek"
overlay = true          # optional media popup with title + time + timeline
```

- **Sequences**: the next step must complete within `window_ms` of the previous step's
  completion (50–10000 ms). When a sequence completes, its command fires and the final
  gesture's standalone binding is suppressed. Intermediate steps still run their own
  bindings if configured, so prefer leader gestures with no standalone binding. Partial
  progress is cleared by pause, reload, or quit.
- **Inline controls (dock + axes)**: at touch start, docks are checked first in config
  order, then axes; the first matching control (configured `fingers` landing in its
  `zone`) claims that touch sequence.
  - A dock selects an item by pad x in equal segments; lifting all fingers commits it.
  - An axis maps the centroid along its `axis` across the zone to 0–100% (optionally
    inverted). **Absolute** mode emits on open and whenever the quantized `step_pct`
    bucket changes. **Relative** mode accumulates movement into whole `step_pct` steps,
    emits at most one update per frame (`{steps}`, signed `{delta_steps}`,
    `{delta_pct}`), and drops any sub-step remainder on release. Relative command axes
    keep a persistent per-axis stored level (starting at 50%).
  - `action = "media_seek"` turns the axis into a native MPRIS2 timeline scrub instead
    of a shell command. Absolute mode maps `step_pct` buckets to the track duration;
    relative mode starts at the current position and moves by `seek_step_ms` for each
    accumulated pointer step. `[media] player = "auto"` chooses a playing seekable
    player, then the most recently active paused one; or set an exact
    `org.mpris.MediaPlayer2.*` bus name. Release commits the final seek; pause/reload/quit
    cancel without a final seek.
  - `on_leave = "continue" | "cancel" | "undo"` decides what happens when the contact
    centroid leaves the trigger zone after opening. `cancel` stops emitting/seeking and
    suppresses the rest of the touch; `undo` (media seek only) also seeks back to the
    playback position captured at gesture start.
  - `overlay = true` shows the small top-centre popup while active: slider (label, fill,
    percent) for command axes, or title + elapsed/total time + timeline for media seek.
    `overlay = false` shows nothing. The popup slot is shared with the quick-actions dock.
  - `[engine] lock_pointer` (default `true`, including media-seek scrub axes) uses
    `XGrabPointer` to confine the X11 pointer to a 1×1 window at its current position
    while an axis/dock is owned or pending, or while a tracking touch could become a
    configured non-tap gesture (respecting finger count, start zone, and gate anchors). It ungrabs on lift, cancel/leave, pause, reload, and
    quit. It never grabs the touchpad (`EVIOCGRAB`) and is a no-op in `--headless` mode;
    a grab conflict with another client is logged and non-fatal (cursor then behaves
    normally for that gesture).
  - `hold_ms > 0` requires the fingers to rest in the zone, within `tap_slop_mm`, for
    that long before the control opens.
  - Pause, reload, and quit close controls without committing or sending further
    updates.

### Placeholders

Values are substituted once and shell-single-quote escaped; unknown `{...}` text is left
untouched.

- Bindings and sequence commands: `{gesture}`, `{fingers}`, `{zone}`, `{end_zone}`,
  `{dx_mm}`, `{dy_mm}`, `{duration_ms}`. For a sequence, values come from its final step.
- Axis commands: `{axis}`, `{zone}`, `{value}`, `{value_pct}`, `{steps}`,
  `{delta_steps}`, `{delta_pct}`.
- Dock item commands are literal (no placeholders).

## Limitations

- X11 only; Wayland is not supported yet.
- No exclusive touchpad capture or pointer/window dragging (for example, dragging a
  floating window with four fingers is not available yet). Normal operation is strictly
  passive, so the pointer still moves while performing gestures, combos, dock selection,
  or edge-axis drags.
- No layers, radial menus, command grids, numpad layer, or mouse-clickable overlay items.
  Simultaneous combinations are limited to gate-anchored gestures (held anchor fingers
  in one gate zone); arbitrary independent gestures on separate finger groups are not
  supported. The hardware dot LED beside the numpad icon is not controlled.
- Protocol-B touchpads only; primary monitor only, and pad-map contacts for `mode =
  "all"` show the first selected device.
- Sequence steps match at gesture completion; intermediate steps may still fire their own
  bindings, and there is no HUD indicator for pending sequences.
- Axis controls dispatch at most one command per frame per axis (multiple relative steps
  are coalesced into `{steps}`) and are quantized by `step_pct`. Scroll, volume, and
  brightness are user commands/scripts; **media seek** is the one native backend.
  MPRIS support depends on the app (mpv requires `mpv-mpris`; browsers need Media Session
  support and some sites ignore seek calls); play/pause/next and media keys are not
  included. Media popup titles use the existing UI font, so non-Latin glyph coverage is
  limited. The one-finger default bottom-edge zone claims touches that start in the
  bottom 12% of the pad, so adjust `fingers`/the zone if that conflicts with your use.
- Axis popups and the quick-actions dock share one top-centre slot; only the most
  recently opened active one is shown.
- Pointer lock requires X11; it is unavailable in `--headless` mode and cannot freeze the
  cursor if another client already holds an X11 pointer grab. Taps alone and touches that
  cannot match a configured axis/dock/non-tap gesture are not locked, so ordinary pointer
  movement still works.
- Overlay transparency needs a compositor; labels use the default egui font coverage.
- Device loss is fatal: the daemon cleans up and exits, and must be restarted.
- Configs are trusted local files; commands run with your user's privileges.

## Documentation

- [`config.toml`](config.toml) — annotated default and reference configuration
- [`PLAN.md`](PLAN.md) — full program specification and behavior reference
- [`ROADMAP.md`](ROADMAP.md) — implementation phases, checklist, and verification
- [`AGENTS.md`](AGENTS.md) — contributor and agent working rules

## Reference and license notes

- [`libinput-gestures`](https://github.com/bulletmark/libinput-gestures) (GPL-3.0-or-later)
  is a behavioral reference only; no code or config text is copied into this repo.
- The owner's fountain-of-colors project is the structural reference for the XEmbed tray
  and the direct-egui X11/EGL painter. If its Spleen 8×16 bitmap font (BSD-2-Clause,
  Frederic Cambus) or painter code is adapted, the applicable copyright and license
  notices are retained in the source and documented here.
- No project license has been chosen yet.
