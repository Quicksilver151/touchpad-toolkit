# PLAN.md — Touchpad Toolkit

**Status:** Program specification (MVP + post-MVP scope). Phases 0–3 are implemented and
private-Xvfb verified, including the full daemon HUD/tray/settings-window lifecycle;
Phase 4 pause/reload/tray lifecycle is verified on private Xvfb, while real-GPU budgets/
soak and real-desktop QA remain open. Phase 5 settings-window code is implemented and
smoke/unit verified; interactive edit-flow, budget/version gate, and final MVP sign-off
remain open. Phases 6–8 are post-MVP. This file owns
behavior and design decisions; task ordering and verification evidence live in
`ROADMAP.md`; working rules for agents live in `AGENTS.md`.

**Owner decisions locked in (2026-12-31):**

- Build a Linux touchpad toolkit that is a **superset of libinput-gestures**: all of its
  gesture features plus **absolute-position awareness** (zones, edges, corners, start/end
  position constraints) and **touchpad-driven on-screen overlays**.
- **X11 first**; Wayland is explicitly on the backburner and stays behind a backend
  boundary. The reference desktop is Qtile + picom + polybar.
- **Rust** with the owner's Nix dev-shell workflow and the documentation discipline of
  `../fountain-of-colors` (`AGENTS.md` + `PLAN.md` + `ROADMAP.md` + `README.md`).
- **Normal operation is passive**: the toolkit reads raw evdev multitouch alongside
  libinput/X11 and never grabs the touchpad by default. Some post-MVP features may need
  exclusive capture; see §9.
- **Overlays are driven by the touchpad**, not selected with the cursor. Top-centre HUD
  windows are click-through and do not take focus; the pad-map card is the sole HUD
  exception (its card area accepts pointer drags so the owner can move it anywhere).
  Spawning other mouse-clickable overlay items is a later feature.
- **Maximum customizability through declarative config plus shell commands.** Users run
  shell commands, shell scripts, or desktop tools (`xdotool`, `wmctrl`, …). No embedded
  scripting language or plugin runtime will be built.
- **Gesture combinations are first-class (owner request, clarified 2026-12-31):**
  gestures can be combined **sequentially** (ordered steps within a time window) and
  **simultaneously** by holding anchor finger(s) in a gate zone while the remaining
  fingers perform a gesture. Combinations are passive and part of the MVP engine.
  Arbitrary independent gestures on two disjoint finger groups at once are not promised;
  gate-anchored gestures are the supported form of "at the same time" detection.
- **MVP (Phases 1–5):** libinput-gestures parity + spatial bindings + sequential/
  gate-anchored combinations + inline axes/popup + TOML config + CLI + HUD
  (quick-actions dock, axis popup, live pad map) + XEmbed systray **and a graphical
  configuration editor** opened from the tray **Configure…** (Phase 5).
- **Power-user features that need capture** — continuous gestures such as a four-finger
  drag moving a floating window, plus modal layers, radial menus, command grids, and the
  touchpad numpad layer — are planned after the MVP (Phases 6–7). The numpad is low
  priority. The printed overlay on the owner's pad is always visible; the single LED dot
  next to the calculator icon is a separate vendor-hardware investigation.

---

## 1. Vision and scope

**Touchpad Toolkit** turns a Linux touchpad into a spatial input surface. Where
libinput-gestures asks only *"how many fingers moved which way?"*, this toolkit also asks
*"where did the touch start, where did it end, and what was happening on the pad while the
fingers were down?"* Those answers drive commands and touchpad-controlled HUD widgets.

The toolkit is one foreground Rust binary that passively reads raw multitouch frames from
a supported touchpad, runs a deterministic pure-Rust gesture/zone engine, executes
configured commands, renders HUD overlays, and owns an XEmbed tray icon. It does not
replace libinput, the compositor, or the window manager; normal cursor movement, clicks,
scrolling, and native desktop gestures continue to come from the existing desktop stack.

### MVP includes

- One binary, `touchpad-toolkit`, with a hand-parsed CLI: `run`, `list`, `check`, `init`,
  and `replay` (§4.5).
- Passive raw-evdev input (Linux multitouch protocol B) from one or all supported
  touchpads, selected by `auto`, `all`, exact name, or path; calibration (axis swap,
  inversion) and normalized coordinates with physical-mm distance estimation (§4.4).
- A pure gesture/zone engine (§6):
  - swipes in 4 cardinal directions, with optional 8-direction (diagonal) recognition;
  - pinch in/out and clockwise/anticlockwise rotation;
  - holds and timed holds (`hold`, `hold+N`);
  - multi-finger taps (2–5 fingers);
  - exact finger count or wildcard, with exact-count priority;
  - start-zone and end-zone constraints using named rectangular zones;
  - **gate-anchored (simultaneous) combinations**: one to three anchor fingers hold a
    gate zone while the remaining fingers make the gesture (`gate_zone`,
    `gate_fingers`);
  - **sequential combinations**: `[[sequences]]` of 2–6 gesture steps (with optional
    zone/end-zone/gate constraints per step) completed within `window_ms`;
  - configurable thresholds, hold delay, gate drift, timeout, and slop;
  - one command per completed gesture/sequence, selected by deterministic precedence.
- Shell command actions with placeholders, executed asynchronously through `/bin/sh -c`
  (§4.6).
- A basic X11 HUD (direct `egui` on X11/EGL/GLES3, adapted from the owner's
  fountain-of-colors painter):
  - a **quick-actions dock**: a top-of-screen, dock-like overlay opened by a configured
    touchpad trigger, driven by horizontal touchpad position, committed on full release
    (§7.2);
  - an optional **axis slider overlay** for axis controls (e.g. media seek) showing label
    and value while a zone-following drag is active (§7.3);
  - a live **pad map** debug overlay showing zones and contacts, toggled from the tray
    (§7.4).
- **Inline axis controls** (`[[axes]]`): passive, pad-driven continuous controls inside a
  zone, with absolute or relative value updates dispatched to a shell command per
  quantized step (e.g. bottom-edge horizontal drag → vertical wheel scroll). Axis
  actions can also be native **MPRIS2 media seek** controls (`action = "media_seek"`):
  the bottom-edge default axis scrubs the active seekable media player using absolute or
  relative mode, with an optional media popup; one-finger scrub is the default (§6.5,
  §7.3).
- **Axis leave behaviour** (`on_leave = "continue" | "cancel" | "undo"`): when the
  centroid leaves the trigger zone while an axis is active, it can continue, cancel
  without commit, or (media axes) restore the start position (§6.5).
- **Optional pointer lock** (`engine.lock_pointer`, owner request 2027-01-02): while a
  configured axis, quick-actions dock, or potential non-tap gesture is active, the daemon
  confines the X11 pointer with `XGrabPointer` to a 1×1 window at its current position so
  touchpad motion cannot move the cursor; released immediately on lift/cancel (§4.3).
  Uses no `EVIOCGRAB`; enabled by default (including media-seek axes); set
  `lock_pointer = false` to disable.
- An XEmbed systray icon on a polled X11 connection with menu actions: Pause/Resume
  gestures, Reload config, Show/Hide pad map, Quit (§7.5). No tray is required to run
  (`--headless` runs without X11).
- TOML configuration at the XDG config path (or `--config PATH`), generated from the
  tracked commented `config.toml` template, validated strictly with clear errors.
- Single-instance guard, transactional config reload from the tray, clean signal/exit
  handling, async action children with no zombies, and documented failure behavior (§8).
- A **graphical configuration editor** (tray **Configure…**, Phase 5): a WM-managed X11
  window built with the same direct-egui/EGL/X11 painter as the HUD, covering every TOML
  setting — device/calibration, thresholds, visual pad-map zone editor, bindings,
  sequential combinations, gate anchors, axes, docks, and HUD theme — with validation,
  Apply / Save & Apply / Reload from file / Reset defaults, dirty-state guards, and
  optional Auto save (§7.6).
- Tests, private-Xvfb QA, measurable efficiency budgets, real-desktop QA (including the
  GUI), and final MVP sign-off after Phase 5 on the owner's Qtile/picom session (§10–§11).

### Out of scope for the MVP (planned later; see §9)

- Exclusive capture (`EVIOCGRAB`) or any feature that suppresses normal pointer input.
  Pointer/window dragging (including "four-finger drag moves the active floating window")
  and other capture-based continuous gestures are Phase 6. Passive inline axis controls
  (§6.5) are in the MVP and do not suppress the pointer.
- Layers/modes, arbitrary concurrent recognition of independent gestures on disjoint
  finger groups, multi-zone placement chords, radial menus, command grids, numpad layer,
  mouse-clickable spawned overlays, vendor LED/dot control (Phase 7).
- Wayland (Phase 8).
- Embedded scripting, plugins, or a config-expression language. Commands and external
  scripts are the extension mechanism.
- Touchscreens, multitouch protocol A devices, `libinput` C library linkage, or a
  replacement for libinput's pointer acceleration/scrolling/click handling.
- Per-application or active-window conditional bindings, multiple configuration profiles,
  polygon/circular zones, per-device calibration tables, custom HUD fonts/icons, and
  HUD placement on non-primary monitors.
- Packaging/installers, auto-start setup, or udev/systemd unit installation (README
  documents the requirements; packaging is a later phase).

---

## 2. Reference, constraints, and lessons

### 2.1 libinput-gestures feature parity

`libinput-gestures` (Mark Blakeney, GPL-3.0-or-later) is a **behavioral reference only**.
No code, configuration text, or assets from it may be copied into this repository. Its
feature inventory and semantics to match:

| Feature | libinput-gestures behavior | Touchpad Toolkit |
|---|---|---|
| Swipes | `left`, `right`, `up`, `down`; diagonal `left_up`, `right_up`, `left_down`, `right_down` become active when any oblique swipe is configured for the gesture type | Same 8 directions with canonical names `left`, `right`, `up`, `down`, `up-left`, `up-right`, `down-left`, `down-right`; see §6.2 for the exact diagonal-activation rule |
| Pinch | `in`, `out`, `clockwise`, `anticlockwise`; rotation wins when extended pinch is configured and angle exceeds 15° | Same four motions; rotation-vs-spread resolution in §6.2; thresholds configurable |
| Hold | `hold on` and `hold on+N`; command at gesture end chosen by the largest configured delay not exceeding hold duration; no timeout | `hold` and `hold+N`; same largest-delay-at-or-below-duration rule, evaluated at completion; no timeout |
| Finger count | Optional single digit; exact count takes priority over a wildcard; count-specific hold delays inherit wildcard delays | Exact `N-finger-…` or wildcard grammar; priority in §6.3; hold delay resolution matches |
| Thresholds/timeout | `swipe_threshold` in dots; timeout from gesture start to end (0 = off, default 1.5 s) | `swipe_threshold_mm`, `pinch_threshold_mm`, `rotate_threshold_deg`, `tap_slop_mm`, `hold_slop_mm`, and `timeout_ms` (0 = off) |
| Devices | Auto-detect first touchpad; exact name; path/symlink; `all` | `device.mode = "auto" | "all" | "name" | "path"` |
| Commands | One command per gesture key, run directly (no shell parsing by default); debug/dry-run mode | One command per matched binding, always through `/bin/sh -c`; placeholders; `--dry-run`/`--verbose` |
| Dispatch timing | Swipes/pinches/holds act at gesture end | All binding gestures act when the contact sequence completes (the first contact lifts); HUD selection is live while contacts remain down |

Intentional differences: raw-evdev thresholds are in physical millimetres (libinput
applies its own gesture thresholds before libinput-gestures sees them); commands run via a
shell; multi-finger taps, zone conditions, sequential gesture combinations, gate-anchored
simultaneous combinations, and inline axis controls (edge scroll/seek/brightness/volume)
are additions; dispatch happens at release so location constraints and selection are
unambiguous. `_internal` workspace helpers from libinput-gestures are not built in — use
`wmctrl`/`xdotool`/desktop commands.

### 2.2 Raw evdev instead of libinput events

libinput's gesture events do not expose absolute contact positions, reliable edge/zone
origins, or 3×4 touch layouts. The toolkit therefore reads `/dev/input/event*` directly
with the `evdev` crate and owns its multitouch and gesture logic. This keeps behavior
independent of libinput's gesture thresholds and works on X11 without the libinput tools
or fragile debug-event parsing. Consequences:

- Only Linux multitouch **protocol B** touchpads are supported in the MVP
  (`ABS_MT_SLOT`, `ABS_MT_TRACKING_ID`, `ABS_MT_POSITION_X/Y`). Protocol A devices are
  listed as unsupported and rejected.
- Reading `/dev/input/event*` requires permission (normally via the `input` group or a
  udev ACL). This is the same access libinput-gestures requires and is documented in
  README. No privileged helper is part of the MVP.
- The owning X server/libinput stack still receives every event; the toolkit is a passive
  second reader and never calls `EVIOCGRAB` in the MVP.

### 2.3 Fountain of Colors precedent

`../fountain-of-colors` is the owner's own project and the structural reference for this
repo: the four-document system, strict planning gate, explicit crate approvals, X11-first
native stack, XEmbed tray (works with polybar), and a direct-`egui` settings/overlay
painter on top of `x11rb` + EGL/GLES3. Patterns and code from that repo may be adapted
(shared owner), but this project keeps its own spec and tests. If the Spleen 8×16 tray
font (BSD-2-Clause, Frederic Cambus) is adapted from fountain-of-colors, its copyright
and license notice must be retained in `src/tray_font.rs` and noted in README.

### 2.4 Reference environment and hardware constraints

- Owner desktop: NixOS, X11, Qtile 0.33, picom compositor, polybar with an XEmbed tray,
  primary eDP 1920×1080 plus a portrait secondary display.
- Real touchpad observed on this machine: `ASUP1411:00 093A:200B Touchpad`
  (`/dev/input/event13`, I²C HID, absolute multitouch with slots). Its printed numpad
  overlay is always visible; only the dot beside the calculator icon is an LED.
- All toolkit UI (HUD outer windows and inner bars/tracks/items, settings cards/buttons/
  toggles, tray menu, tray icon) is square; the toolkit draws no rounded corners. HUD
  outer windows are painted edge-to-edge and the compositor (picom on the reference
  desktop) may round them and supply transparency/blur/shadows according to its rules.
  Without a compositor the daemon and tray still work with square corners; this is
  documented, not treated as a crash.
- The dev environment has `/dev/uinput` available for opt-in synthetic touchpad tests;
  real hardware access is required for final gesture QA.

---

## 3. Stack and fixed decisions

| Concern | Decision |
|---|---|
| Language | Rust 1.99.1 (edition 2024), pinned by `flake.lock`; Cargo 1.99.x; `Cargo.lock` committed |
| Build/dev environment | Nix flake dev shell (`.envrc` = `use flake`), nixpkgs-unstable pinned in `flake.lock`; host-provided GPU drivers via `/run/opengl-driver` |
| Input | `evdev` 0.13 raw `/dev/input/event*` reading; own protocol-B slot tracker and pure-Rust recognizer; no libinput/libevdev C linkage |
| Config | TOML via `serde` 1 + `toml` 1.2, path/XDG handling via `confy` 2; tracked commented `config.toml` template; explicit `--config PATH` |
| CLI | Hand-parsed subcommands/flags (no `clap`); help/version/usage exit code 2 |
| X11 | Direct `x11rb` 0.14 (`randr`, `shape` features available) for core/HUD/tray; **owner-approved 2027-01-01:** minimal direct `libX11` FFI only in the settings window for XIM/IME and UTF-8 key lookup (needed for mozc/fcitx/ibus); no GTK/Qt/eframe |
| HUD rendering | Direct `egui` 0.29.1 (`default-features = false`, `features = ["default_fonts"]`) with a thin custom X11/EGL/GLES3 painter adapted from fountain-of-colors; `khronos-egl` 6 + `glow` 0.18; no `eframe`/`egui-winit`/`egui-glow`/`winit`/`glutin`/`wgpu`/GTK |
| Config UI (MVP, Phase 5) | WM-managed X11 settings window using the same direct `egui` 0.29.1 + thin X11/EGL/GLES3 painter as the HUD (§7.6); no eframe/egui-winit/GTK/extra event loop |
| Tray | Native XEmbed icon + override-redirect popup menu on a polled `x11rb` connection (no D-Bus/StatusNotifier, no extra polling thread/GTK); Spleen 8×16 ASCII menu glyphs adapted from fountain-of-colors with notice |
| Low-level OS | `rustix` 1 (event/fs/pipe/process/stdio/thread) + `libc` 0.2 for poll, locks, signals/process details; no async runtime on the main path |
| Media seek (owner-approved 2027-01-01) | Native MPRIS2 over the session D-Bus using `zbus` 6 (no Tokio, pure Rust) with `futures-util`/`async-channel` support crates; one dedicated media worker thread with `eventfd` wakeup into the main poll loop; no `libdbus`, no `playerctl` subprocess |
| Process model | One binary; main thread owns the `poll(2)` event loop; optional single media worker thread only while a `media_seek` axis is configured; optional X11 pointer-lock connection when `engine.lock_pointer` is enabled; actions are fire-and-forget child processes reaped via SIGCHLD |
| Release profile | `opt-level = 3`, LTO, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"` |
| Runtime deps | Single binary; system `libEGL` + EGL vendor driver (GPU), `libX11` (settings text input/XIM), `/bin/sh`, optional session D-Bus with MPRIS2-capable players (media axes only; mpv needs `mpv-mpris`); optional user tools (`xdotool`, `wmctrl`, scripts). No network, no daemon helper, no Python/Lua runtime |
| Wayland (later) | Phase 8 only, behind input/output/tray backend boundaries; requires owner approval of added crates before that phase opens |

**Approved crates for the MVP:** `evdev` 0.13, `serde` 1 (`derive`), `toml` 1.2,
`confy` 2, `x11rb` 0.14, `khronos-egl` 6, `glow` 0.18, `egui` 0.29.1
(`default-features = false`, `default_fonts`), `rustix` 1, `libc` 0.2, plus
**owner-approved 2027-01-01** media-seek crates: `zbus` 6 (default runtime, no Tokio),
`futures-util` 0.3, and `async-channel` 2. Transitive
dependencies required by these direct crates are allowed only as locked in `Cargo.lock`
(`nix`, `bitflags`, `nix` features, `epaint`/`emath`/`ecolor`/`ab_glyph`/font crates for
egui, etc.). **Not approved:** `clap`, `eframe`, `egui-winit`, `egui-glow`, `winit`,
`glutin`, `wgpu`, `sdl2`, Tokio/async-std, GTK/Qt bindings, `serde_json`, image libraries,
or any embedded scripting runtime. Adding a direct crate family or C library requires an
explicit owner decision recorded in this file before code depends on it.

### 3.1 Nix development environment (Phase 0)

`flake.nix` + `flake.lock` (nixpkgs-unstable rev `23bf3288…`, the same pin as
fountain-of-colors), `.envrc`, and `.gitignore` define the dev environment. `nix develop` (or `direnv allow`) provides:

- Rust toolchain: `rustc` **1.99.1**, Cargo 1.99.x, `rustfmt`, `clippy` (the Nix
  flake is the single toolchain source of truth).
- Build tools: `gcc`, `binutils`, `gnu make`, `pkg-config`, `gitMinimal`.
- GL/EGL headers/libs: libglvnd `libGL` (`libEGL`, `libGLESv2` + headers); Mesa/GPU
  drivers come from the host through `/run/opengl-driver` (llvmpipe for private-Xvfb
  tests; real GPU for performance).
- X11 headers/libs: `libx11`, `libxext`, `libxrandr`, `libxfixes`, `libxcb`, `xorgproto`.
- QA/debug tools: `xvfb`, `xwininfo`, `xprop`, `xrandr`, `xdpyinfo`, `xdotool`, `wmctrl`,
  `xwd`, `evtest`, `dbus` (private `dbus-run-session` for mock-MPRIS tests).
- Environment: `LD_LIBRARY_PATH` includes the shell's EGL/GLES/X11 libraries;
  `RUST_BACKTRACE=1`. `/dev/input/*`, `/dev/uinput`, and `/dev/dri/*` are host-provided;
  the shell does not bundle Mesa, ffmpeg, PipeWire, or desktop toolkits.

All Cargo builds/tests run inside the dev shell (`nix develop -c cargo ...` or an
activated shell). Verified commands and results are recorded in `ROADMAP.md` R0.2.

---

## 4. Architecture, input pipeline, and lifecycle

### 4.1 Pipeline

```text
/dev/input/eventN  (evdev, MT protocol B, opened read-only + nonblocking, passive)
  │  ABS_MT_SLOT / TRACKING_ID / POSITION_X / POSITION_Y frames at SYN_REPORT
  ▼
Input adapter (per device)
  │  sync Device handles SYN_DROPPED; own slot tracker; calibration
  │  → ContactFrame { contacts: [(slot, tracking_id, x, y)] } (normalized 0..1, top-left)
  ▼
Pure engine (per device; no I/O, deterministic timestamps)
  │  candidate state machine + gate interpretations → gestures (swipe/pinch/hold/tap)
  │  + metrics (active contacts exclude gate anchors) → sequence matcher + binding priority
  │  inline controls: quick-actions dock (selection/commit) and axes (absolute/relative
  │  value steps, optional media-seek action) triggered/pending/owned inside zones
  ▼
Outputs                                  ┌──────────────────────────────────────────┐
  ├─ BindingFired / SequenceFired /     │ action executor: /bin/sh -c, placeholders│
  │  DockCommitted / AxisChanged ───────▶│ child reaping, cwd = config directory     │
  ├─ Dock/Selection/Axis/Control events ─▶ HUD popups: quick-actions dock, axis slider │
  │                                      │ (egui/X11/EGL, click-through, on demand)  │
  └─ raw contacts + zones ──────────────▶ pad map debug overlay (when toggled)       │
                                          │ XEmbed tray on polled x11rb connection    │
                                          └──────────────────────────────────────────┘
```

The engine and all layout/validation helpers are pure Rust modules with no X11, evdev,
clock, or process dependencies; real time, file descriptors, and rendering are adapters
around them.

### 4.2 Planned files and responsibilities

| Path | Responsibility |
|---|---|
| `Cargo.toml`, `Cargo.lock` | Pinned project, release profile, approved crates |
| `config.toml` | Tracked commented default/reference configuration (§5) |
| `src/main.rs` | Hand-parsed CLI, command dispatch, startup/exit codes |
| `src/config.rs` | TOML schema, defaults, strict validation, `confy`/XDG paths, default-template writing |
| `src/gesture.rs` | Gesture enum/grammar parser/display, direction names, zone/binding/sequence-step/axis model |
| `src/zones.rs` | Normalized rectangle zones and containment |
| `src/engine.rs` | Pure per-device candidate state machine, gate interpretations, classification, sequence matcher, binding resolution, dock and axis control state |
| `src/input.rs` | evdev discovery/classification, device selection, calibration/geometry, protocol-B slot tracker, nonblocking device I/O |
| `src/actions.rs` | Placeholder rendering/quoting, `/bin/sh -c` spawn, child tracking/reaping, dry-run logging |
| `src/trace.rs` | Trace format parser and `replay` runner |
| `src/media.rs` | Pure media player/selection/seek controller plus zbus MPRIS2 worker thread, event queue/eventfd bridge, and mock-friendly data model |
| `src/hud/mod.rs`, `src/hud/dock.rs`, `src/hud/axis.rs`, `src/hud/pad_map.rs` | HUD state/layout (pure) and X11/EGL/egui painter + overlay window lifecycle |
| `src/hud/painter.rs` (name may be split) | Thin egui tessellation/font-atlas GLES3 painter adapted from fountain-of-colors |
| `src/tray.rs`, `src/tray_font.rs` | XEmbed tray icon/menu on polled X11 connection; Spleen 8×16 glyphs with BSD-2-Clause notice if adapted |
| `src/config_ui.rs` (Phase 5, MVP) | Managed egui settings-window lifecycle, two-pane preferences UI, pad-map zone editor, all config editors, validation/draft/apply/save/reload/reset logic, X11 pointer/clipboard handling, repaint-deadline scheduling, and GLES3 painter reuse |
| `src/xim.rs` | Minimal direct `libX11` bridge for settings-window keyboard events, UTF-8 lookup, and XIM input methods (fallback when no IM server) |
| `src/session.rs` | Foreground event loop, timers, pause/reload, device lifecycle, signal self-pipe, single-instance lock |
| `tests/` | Rust integration tests, trace fixtures, fake scripts, private-Xvfb/tray/hud shell helpers |

`src/config_ui.rs` (Phase 5, MVP) reuses the egui painter and X11 backend; Wayland
backends are Phase 8. The exact module split may be adjusted in code if PLAN behavior is
unchanged.

### 4.3 Process and event loop

- `touchpad-toolkit run` stays in the foreground and owns every device fd, X11
  connection, tray icon, HUD window, and action child it creates. No daemonize mode, no
  background helper, no network, no runtime state files beyond the single-instance lock.
- Preferred loop: one thread blocks in `poll(2)` (`rustix`) over: open evdev device fds,
  tray X11 connection fd, HUD X11 connection fd, the signal self-pipe (SIGINT, SIGTERM,
  SIGCHLD), the media worker eventfd when a media seek axis is configured, and a timeout
  equal to the nearest pending control-hold or media seek-coalescing deadline (or none).
  Input frames and X11/D-Bus events wake the loop immediately. Nothing is polled at a
  fixed rate while idle.
- **Optional pointer lock (`engine.lock_pointer`).** When enabled, the session opens a
  dedicated `x11rb` connection lazily in non-headless runs. While any device engine reports
  a lock-worthy state (an owned axis/dock, a pending control, or a tracking candidate
  whose active-count/start-zone/gate constraints could match a configured non-tap binding
  or sequence step), the session creates a 1×1 override-redirect InputOnly window at the
  current pointer root position, maps it, and calls `XGrabPointer` with
  `owner_events=false`, `event_mask=NoEvent`, async modes, and that window as
  `confine_to`; the pointer therefore cannot move. It is ungrabbed and the window destroyed
  as soon as no engine wants the lock (lift, leave/cancel, pause, reload, quit) or on
  connection close/process exit. A failed grab (e.g. another client already grabbed) or
  unavailable X11 is non-fatal and retried at most once per lock episode; taps alone and
  unconfigured touches do not lock. Headless mode has no pointer lock. This is an X11
  pointer confine, never `EVIOCGRAB`/touchpad capture.
- Device reads are nonblocking. A readable evdev fd is drained via the synchronized
  `evdev::Device` API (which compensates for dropped events); each complete frame is
  converted to calibrated normalized contacts and passed to that device's engine with a
  monotonic timestamp in milliseconds. `engine.advance(now)` runs before frame updates
  at the same timestamp so pending dock/axis holds open on time; `advance` also runs
  when the poll timeout expires.
- Actions run asynchronously: the loop never waits for a command. SIGCHLD wakes the loop
  and `waitpid(-1, WNOHANG)` reaps every exited child; in `--verbose` mode the exit status
  is logged. Commands still running when the daemon exits are left alive and reparented
  (launchers/notifications must not be killed); no zombie can remain while the daemon
  runs.
- HUD rendering is on demand: no GL work, no swaps, and no overlay window mapped while
  no dock/axis popup is open and the pad map is hidden. A visible HUD repaints only when
  its model changes or X11 requires an Expose/Configure repaint. The HUD connection fd is
  always in the poll set; GL/EGL setup is lazy on first overlay use.
- `SIGINT`/`SIGTERM`: stop accepting frames, cancel open/pending docks and axes without
  committing/emitting, hide overlay windows, close tray connection, disable the tray
  selection if owned, close device fds (releasing any kernel grab in later phases),
  remove the single-instance lock, exit 0. Diagnostics go to stderr; stdout is unused
  in `run` mode.

### 4.4 Raw input, calibration, and physical units

- **Discovery/classification:** scan `/dev/input/event*` (via `evdev`); a touchpad
  candidate supports `ABS_MT_POSITION_X` and `ABS_MT_POSITION_Y`, does not have
  `INPUT_PROP_DIRECT` (touchscreens excluded), and has `INPUT_PROP_POINTER` or finger
  tool keys (`BTN_TOOL_FINGER`/`BTN_TOUCH`). A device is **supported** only if it also
  exposes `ABS_MT_SLOT` and `ABS_MT_TRACKING_ID` (protocol B). `list` prints candidates
  and marks unsupported ones.
- **Selection (`[device] mode`):**
  - `auto` (default): the first supported touchpad in numeric `/dev/input/eventN` order.
  - `all`: every supported touchpad; each has its own input adapter and engine.
  - `name`: exact, case-sensitive evdev name match (first match in eventN order).
  - `path`: the exact node or symlink (`/dev/input/eventN`,
    `/dev/input/by-path/…`, `/dev/input/by-id/…`); must be absolute.
  - Unreadable devices, no matching device, or a chosen `name`/`path` that does not exist
    is a startup error with a permission/`list` hint. An unreadable `auto` scan cannot
    silently skip everything; if no readable supported touchpad is found the error says
    so.
- **Calibration:** raw MT positions are converted to normalized coordinates using each
  axis's `AbsInfo` min/max: `nx = (raw_x - min_x) / (max_x - min_x)`,
  `ny = (raw_y - min_y) / (max_y - min_y)`. Then: if `swap_xy`, swap x and y; if
  `invert_x`, `nx = 1 - nx`; if `invert_y`, `ny = 1 - ny`. The result is `[0,1]×[0,1]`
  with x right and y down (top-left origin), clamped to the unit square for points that
  briefly exceed the reported range.
- **Physical pad size:** for each axis with `AbsInfo.resolution > 0` (units per mm),
  `width_mm = (max_x - min_x) / res_x` and `height_mm = (max_y - min_y) / res_y`;
  otherwise the corresponding `[device] width_mm`/`height_mm` fallback is used. If
  `swap_xy` is set, width_mm and height_mm swap with the axes. Distances:
  `dx_mm = Δx * width_mm`, `dy_mm = Δy * height_mm`, Euclidean magnitude from those.
  Thresholds are always in mm (converted per axis for dx/dy, Euclidean for radial
  magnitudes). The same pad dimensions give the pad-map aspect ratio.
- **Protocol-B slot tracking:** the adapter keeps up to 64 slots with `tracking_id`,
  current `x`/`y`, and active state. `ABS_MT_SLOT` selects the current slot (default 0);
  `ABS_MT_TRACKING_ID >= 0` activates that slot with that contact id; `-1` releases it
  and clears its position; `ABS_MT_POSITION_X/Y` update the current slot. Contacts are
  emitted only at `SYN_REPORT` and only when active and positioned. Slot reuse with a new
  tracking id creates a new contact identity; old coordinates never leak into a new
  contact. Other axes/keys (`BTN_TOUCH`, pressure, etc.) are ignored for recognition.
  Tracking IDs identify contacts in the engine (for per-finger displacement/rotation);
  slot numbers only locate raw updates.
- **Dropped events:** using `evdev::Device` (synchronized mode) rather than raw reads
  lets the crate resynchronize on `SYN_DROPPED`. The engine treats any resulting sudden
  contact-count change through its normal rules; no panic or stuck candidate is allowed.
- Multi-device: each device keeps independent candidate, dock, and contact state. The
  HUD shows the most recently opened active dock (per-device commands still dispatch
  independently); the pad map shows the first selected device's contacts on the shared
  configured pad frame (MVP limitation for `mode = "all"`).

### 4.5 CLI, config location, single instance, exit behavior

```text
touchpad-toolkit [--help] [--version]
touchpad-toolkit [--config PATH] run    [--headless] [--show-pad-map] [--dry-run] [--verbose]
touchpad-toolkit [--config PATH] list
touchpad-toolkit [--config PATH] check
touchpad-toolkit [--config PATH] init   [--force]
touchpad-toolkit [--config PATH] replay [--dry-run] [--verbose] TRACE
```

- `--config PATH` is a global option accepted before or after the subcommand. Without
  it, the config path is the `confy` path for app `touchpad-toolkit`, file
  `config.toml`: `$XDG_CONFIG_HOME/touchpad-toolkit/config.toml` (normally
  `~/.config/touchpad-toolkit/config.toml`). If `XDG_CONFIG_HOME` is unset, confy's
  standard `$HOME/.config` resolution applies.
- `run`: loads the config; if the **default** config path does not exist, first creates
  the directory and writes the tracked commented template there (logged once to stderr),
  then runs. An explicit `--config` path must exist (missing file is an error). Opens
  selected devices and (unless `--headless`) connects to X11 and initializes tray/HUD.
  `--verbose` logs recognized gestures, sequence/binding/dock/axis decisions, action
  dispatch, reload/pause/tray events, and child exit statuses (not raw frames).
  `--dry-run` runs the complete daemon and HUD but logs commands instead of executing
  them. `--headless` disables X11, tray, HUD, and pad map; gestures, sequences, axes, and
  docks still execute (dock commits and axis updates run commands with no visual).
  `--show-pad-map` (non-headless only) starts with the pad map visible (debug/Phase 3
  hook until tray toggling in Phase 4). A plain `run` has neither `--headless` nor
  `--dry-run` set.
- `list`: does not require a config; prints one line per touchpad candidate with device
  path, evdev name, supported/unsupported reason, axis ranges, resolution or fallback
  dimensions, and protocol-B status. Exits 0 even if zero devices are found (prints a
  concise permission hint). Unreadable nodes are not individually enumerable through
  `evdev`; the hint covers the common EACCES case.
- `check`: parses and validates the config, prints `OK: <B> bindings, <S> sequences, <A>
  axes, <Z> zones, <D> docks` and exits 0, or prints the field-path error and exits 1. It
  does not open devices or X11. Requires an existing config (default or explicit; does
  not auto-create).
- `init [--force]`: creates parent directories and writes the tracked template to the
  config path (default XDG path or `--config`). Refuses to overwrite an existing file
  unless `--force`.
- `replay [--dry-run] [--verbose] TRACE`: parses a synthetic contact trace (§4.7), loads
  and validates the config, and feeds frames through the pure engine(s) in headless mode
  (no devices, X11, tray, HUD, or D-Bus). Command axes, docks, gates, and sequences are
  fully simulated; media-seek axes are simulated as outputs but never contact a player or
  send seeks:
  every committed dock item, emitted axis update, completed sequence, or fired binding
  runs its command unless `--dry-run`, in which case the rendered command is printed to
  stdout (one line per dispatch). `--verbose` adds decision/metric lines to stderr.
  Trace/config errors exit 1; success exits 0 regardless of child command exit codes
  (failures are logged). Replay uses `config.device.width_mm`/`height_mm` (the fallback
  pad dimensions) for engine mm geometry and waits for its spawned commands before
  exiting so side effects are complete and deterministic.
- `--help` and `--version` print and exit 0. Unknown subcommands/options or missing
  arguments print usage to stderr and exit 2.
- **Single instance:** `run` acquires a nonblocking exclusive `flock` on
  `$XDG_RUNTIME_DIR/touchpad-toolkit.lock` (falling back to
  `<tmp>/touchpad-toolkit-<uid>.lock` when `XDG_RUNTIME_DIR` is unset or unusable). If
  held, it prints "another touchpad-toolkit instance is already running" and exits 1
  without touching devices or X11. `list`, `check`, `init`, and `replay` take no lock.
- **Exit codes:** 0 clean signal/tray Quit/help/version; 1 config, device, X11, lock, or
  runtime failure; 2 CLI usage error. Runtime device loss (§8) exits 1 after cleanup.

### 4.6 Action execution

- Every binding, sequence, axis, and dock item command is a shell command string executed
  as `/bin/sh -c <rendered>` (argv form, no extra outer shell). The working directory is
  the directory containing the loaded config file; the environment is inherited from the
  daemon; stdin is `/dev/null`; stdout/stderr are inherited so script output lands in the
  terminal/journal. A shell script is invoked by path in the command, e.g.
  `command = "/home/me/.local/bin/media-seek.sh {value_pct}"`.
- **Gesture placeholders** — used by binding commands and sequence commands (dock item
  commands are literal and take no placeholders): `{gesture}`, `{fingers}`, `{zone}`,
  `{end_zone}`, `{dx_mm}`, `{dy_mm}`, `{duration_ms}`. For a binding these describe the
  fired gesture and binding constraints; for a completed sequence they describe the
  **final step's** gesture metrics and that step's configured `zone`/`end_zone`.
  `{gesture}` is the actual canonical gesture that fired (including active finger count
  and any hold delay); `{fingers}` is the actual number of active (non-gate) fingers;
  `{zone}`/`{end_zone}` are the configured zone names or `any` when unconstrained;
  `{dx_mm}`/`{dy_mm}` are the signed start→end centroid displacement of the active
  fingers rounded to one decimal (for taps/holds this is the measured small drift, often
  `0.0`); `{duration_ms}` is the rounded integer milliseconds from candidate start (the
  latest upward contact-count change) to the lift frame.
- **Axis placeholders** — used only by `[[axes]]` commands: `{axis}`, `{zone}`,
  `{value}`, `{value_pct}`, `{steps}`, `{delta_steps}`, `{delta_pct}`. `{axis}` is the
  axis name; `{zone}` its trigger zone; `{value}` the current quantized normalized value
  (`0.0000`..`1.0000`); `{value_pct}` the same value as percent (`0.00`..`100.00`);
  `{steps}` the positive integer number of steps represented by this update (always `1`
  for absolute updates, the whole steps just consumed for relative updates);
  `{delta_steps}` the signed integer step change (initial absolute update `0`, relative
  updates `+steps`/`-steps` according to effective value direction); `{delta_pct}` =
  `delta_steps × step_pct` with two decimals and sign. All axis numbers use ASCII digits,
  optional leading `-` only for deltas, and no thousands separators.
- **Substitution rules (all placeholders):** single pass over the original command; each
  substituted value is shell-single-quote escaped (`'` → `'\''`), so values are always
  literal and never re-expanded; unknown `{...}` text is left untouched. Dock commands
  are literal. Context-specific tokens are available only to their command family
  (gesture tokens in axis commands remain unknown/literal, and vice versa).
- Commands are spawned asynchronously immediately when a binding/sequence fires, an axis
  emits an update, or a dock commits, and are never retried. Spawn failures are logged.
  Dry-run prints one rendered command per line to stdout and spawns nothing. In verbose
  mode, fired binding/sequence/dock/axis identity, gesture/step values, rendered command,
  and child exit status are logged; non-verbose logs only spawn failures (and
  reload/pause/lifecycle errors).
- No command output is captured, no timeout kills user commands, and no environment
  variables beyond the inherited environment are injected. Placeholder values are the
  only data passed from the engine; configs are trusted user files. Axis commands fire at
  most once per input frame (per axis), with multiple steps coalesced into `{steps}`.
  `replay` waits for its own spawned commands before exiting; the long-running daemon
  does not wait at shutdown and leaves already-spawned children alive.
- During Phase 2, `run` requires `--headless`; invoking it without that flag exits 1 with
  a message until the HUD/tray session path lands in Phases 3–4. Device selection, lock,
  signals, and dispatch are otherwise identical to the final daemon.

### 4.7 Replay trace format (dev/test and deterministic verification)

A trace is a UTF-8 text file. Blank lines and lines whose first non-space character is
`#` are ignored. Every other line describes one complete `SYN_REPORT` frame:

```text
<t_ms> [<slot>:<x>:<y>]...
```

- `<t_ms>` is a non-negative integer timestamp in milliseconds, non-decreasing across
  the file. Equal timestamps are allowed (zero elapsed time).
- Each contact is `<slot>:<x>:<y>` where `slot` is an integer `0..=63` and `x`,`y` are
  decimals in `[0,1]` in calibrated top-left coordinates. Slots must not repeat within a
  line. A line with only `<t_ms>` means all contacts lifted. Contacts omitted from a
  line are released; new slots are new contacts. There is no implicit lift after the
  last line.
- Example (three-finger top-edge dock hold and selection; only the commit fires):
  ```text
  # t_ms  slot:x:y ...
  0      0:0.10:0.05 1:0.50:0.05 2:0.90:0.05
  50     0:0.08:0.05 1:0.48:0.05 2:0.88:0.05
  120    0:0.04:0.05 1:0.44:0.05 2:0.84:0.05
  160
  ```
- `replay` calls `advance(t)` before each frame and on expiry of a pending dock/axis
  timer before a later frame, mirroring the live loop. Trace syntax errors report line
  number and reason, exit 1, and execute nothing.

---

## 5. Configuration

### 5.1 `config.toml` defaults

The tracked root `config.toml` is the annotated template; generated user configs are
byte-for-byte copies of it. Equivalent canonical defaults (omitted sections/keys in a
user file take these defaults; unknown keys are errors):

```toml
[device]
mode = "auto"
name = ""
path = ""
swap_xy = false
invert_x = false
invert_y = false
width_mm = 100.0
height_mm = 70.0

[engine]
swipe_threshold_mm = 25.0
pinch_threshold_mm = 15.0
rotate_threshold_deg = 15.0
tap_max_ms = 250
tap_slop_mm = 8.0
hold_ms = 500
hold_slop_mm = 8.0
gate_slop_mm = 10.0
timeout_ms = 1500
lock_pointer = true

[zones]
top-edge = { rect = [0.0, 0.0, 100.0, 12.0] }

[hud]
item_width = 132.0
item_height = 44.0
item_gap = 8.0
padding = 10.0
margin_top = 16.0
corner_radius = 0.0   # legacy, ignored; all UI is square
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
# … focus-right, focus-up, focus-down (3-finger-swipe-right/up/down) and
# toggle-floating (4-finger-tap → "xdotool key super+Escape") are in the tracked file.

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
# Optional sections default to empty: [[sequences]] (2–6 ordered steps, §6.4) and
# [[axes]] (absolute/relative zone controls, §6.5). See config.toml for commented examples.
```

Defaults are chosen for the owner's Qtile setup: active `left-edge`/`right-edge` zones inset away from the
corners (`y 12..88%`) with `Brightness` (`brightnessctl set {value_pct}%`) and `Volume`
(`wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%`) side-edge axes are included by
default; an active bottom-edge (`y 88..100%`) one-finger `Seek` media axis with
`action = "media_seek"`, absolute mode, `on_leave = "undo"`, and popup is included by
default, plus `[media] player = "auto"` and `engine.lock_pointer = true`; three-finger swipes send
`super+Left/Right/Up/Down`; a four-finger tap sends `super+Escape`; three fingers landing
in the top 12% of the pad open the quick-actions dock (which takes precedence over
bindings starting there). The tracked template contains commented examples for
edge/corner zones, zone-constrained and diagonal bindings, simultaneous gate-anchored
bindings, sequential combinations, and inline axes (bottom-edge vertical scrolling or
media seeking, left-edge brightness, right-edge volume, with an optional popup slider).
Replace command strings with the actual bindings/tools on your desktop.

### 5.2 Validation (strict; no silent clamping/fallback)

All sections and their keys are optional and default as in §5.1; `zones` is empty by
default, and `bindings`, `sequences`, `axes`, and `docks` default to empty lists. Unknown
top-level tables/keys, unknown fields in any table/binding/step/axis/dock/item, wrong
types, malformed gestures, unknown zone references, dangling `gate_fingers`, duplicate
names, and out-of-range values are **config errors**: `check`/`run`/`replay` report the
offending field path and reason, and reload keeps the previous valid session. There is no
clamping or numeric fallback. Non-finite floats (`nan`, `inf`) are rejected.

| Field | Rule |
|---|---|
| `device.mode` | one of `auto`, `all`, `name`, `path`; `mode="name"` requires non-empty `name`; `mode="path"` requires an absolute `path` |
| `device.swap_xy/invert_x/invert_y` | booleans |
| `device.width_mm`, `height_mm` | finite, `10.0..=500.0` |
| `engine.swipe_threshold_mm` | `1.0..=200.0` |
| `engine.pinch_threshold_mm` | `1.0..=100.0` |
| `engine.rotate_threshold_deg` | `1.0..=180.0` |
| `engine.tap_max_ms` | `20..=2000` |
| `engine.tap_slop_mm` | `0.5..=50.0` |
| `engine.hold_ms` | `50..=5000` |
| `engine.hold_slop_mm` | `0.5..=50.0` |
| `engine.gate_slop_mm` | `0.5..=50.0` |
| `engine.lock_pointer` | boolean (default true); freezes the X11 pointer while a configured axis/dock/potential non-tap gesture (including media-seek axes) is active |
| `engine.timeout_ms` | `0..=60000` (0 disables the non-hold timeout) |
| collection bounds | at most 64 zones, 256 bindings, 32 sequences, 16 axes, 16 docks; each dock has `1..=12` items; each sequence has `2..=6` steps |
| zone names | `[A-Za-z0-9_-]+`; each zone is a table with exactly `rect = [x, y, w, h]` in percent; all finite, `0 ≤ x,y ≤ 100`, `w > 0`, `h > 0`, `x + w ≤ 100`, `y + h ≤ 100` |
| `hud` geometry | finite: `item_width 48..=400`, `item_height 24..=120`, `item_gap 0..=64`, `padding 0..=64`, `margin_top 0..=400`, `corner_radius 0..=64` (legacy accepted but ignored; all UI is square), `font_size 9..=48` |
| `hud` pad-map placement | finite: `pad_map_x 0..=1`, `pad_map_y 0..=1` normalized within the primary monitor's 20px-inset travel area (default `1.0`, `0.0` = top-right) |
| `hud` colours | strict `#rrggbb` (case-insensitive hex digits), stored normalized lowercase |
| binding `name` | optional; if present non-empty, `≤ 80` chars, unique among bindings; auto-labelled `binding-N` when omitted |
| binding `gesture` | valid grammar (§6.1); required |
| binding `zone`, `end_zone` | optional; each must name an existing zone |
| binding `gate_zone` | optional existing zone name; anchors are the contacts inside it at candidate start |
| binding `gate_fingers` | integer `1..=3`, allowed only when `gate_zone` is set (default 1); for an exact-count gesture, `N + gate_fingers ≤ 5` |
| binding `command` | required, non-empty after trimming |
| sequence `name` | optional; if present non-empty `≤ 80` chars, unique among sequences; auto-labelled `sequence-N` when omitted |
| sequence `window_ms` | required integer `50..=10000` |
| sequence `steps` | required array of `2..=6` tables; each step has required valid `gesture` and optional `zone`, `end_zone`, `gate_zone`, `gate_fingers` with the same rules as bindings; no command or unknown fields |
| sequence `command` | required, non-empty after trimming; supports gesture placeholders from the final step |
| `media.player` | optional string default `"auto"`; otherwise exact well-known MPRIS bus name `org.mpris.MediaPlayer2.<name>` (≤ 255 chars, valid D-Bus name chars) |
| axis `name` | required, non-empty `≤ 80` chars, unique among axes |
| axis `zone` | required existing zone |
| axis `action` | `"command"` (default) or `"media_seek"` |
| axis `on_leave` | `"continue"` (default), `"cancel"`, or `"undo"`; `"undo"` is valid only for `action = "media_seek"` |
| axis `axis` | `"x"` or `"y"` (pad-axis used to derive the value inside the zone) |
| axis `fingers` | integer `1..=5` (contacts required at candidate start to claim/arm the axis) |
| axis `hold_ms` | integer `0..=5000` (default 0; pending activation rules §6.5) |
| axis `mode` | `"absolute"` or `"relative"` |
| axis `step_pct` | finite `0.1..=50.0` (default 2.0; absolute bucket size / relative step size, in percent of zone-axis travel) |
| axis `invert` | boolean (default false; `value = 1 - value` after mapping) |
| axis `label` | optional non-empty `≤ 80` chars (default: axis `name`) |
| axis `overlay` | boolean (default false; show the top-centre slider/media popup while active) |
| axis `seek_step_ms` | optional integer `100..=60000`; valid only for `action = "media_seek"` with `mode = "relative"`; defaults to `5000` when omitted in that combination; forbidden otherwise |
| axis `command` | required non-empty shell command for `action = "command"` (supports axis placeholders only); forbidden for `action = "media_seek"` |
| dock `name` | required, non-empty, unique among docks |
| dock `zone` | required, existing zone |
| dock `fingers` | integer `1..=5` |
| dock `hold_ms` | integer `0..=5000` (default 0) |
| dock `items` | array of `1..=12` tables, each with exactly non-empty `label` and `command` (no placeholders in dock commands) |

No minimum count of bindings/docks/axes/sequences is enforced; a valid config with none
simply does nothing beyond what is configured. `[hud]` values are always validated, even
in headless mode.

### 5.3 Config path and reload

Default path, first-run creation, `--config`, and `init` follow §4.5. Configs are trusted
local files; there is no include mechanism, environment-variable expansion, or `~`
expansion inside commands (the shell handles `~`/variables). There is no file watcher:
edits take effect on tray **Reload config**, a daemon restart, or `replay`. Reload is
transactional (§8.3).

---

## 6. Gesture, zone, combination, and control engine (pure)

The engine operates on normalized contacts and monotonic milliseconds; all thresholds are
converted to normalized pad units using the device's pad width/height (§4.4). Tests feed
synthetic frames and explicit timestamps; there is no hidden clock.

### 6.1 Gesture grammar

Canonical strings (lowercase; no underscores or spaces):

| Form | Legal `N` | Motions |
|---|---|---|
| `[N-finger-]swipe-<motion>` | exact `N` in `2..=5`; omitted = wildcard | `left`, `right`, `up`, `down`, `up-left`, `up-right`, `down-left`, `down-right` |
| `[N-finger-]pinch-<motion>` | exact `N` in `2..=5`; omitted = wildcard | `in`, `out`, `clockwise`, `anticlockwise` |
| `[N-finger-]hold[+D]` | exact `N` in `1..=5`; omitted = wildcard | hold, with optional extra delay `D` (decimal seconds, finite, `0 < D ≤ 60`) |
| `[N-finger-]tap` | exact `N` in `2..=5`; omitted = wildcard | multi-finger tap |

Examples: `3-finger-swipe-left`, `swipe-up-left`, `4-finger-pinch-out`,
`pinch-clockwise`, `hold`, `3-finger-hold+0.5`, `4-finger-tap`. Wildcards match every
legal count for that gesture family: swipes/pinches/taps `2..=5`, holds `1..=5`.
Out-of-range counts are parse errors. `hold` is equivalent to delay `0`; two bindings
with the same gesture/finger-count/zone/gate constraints/name are allowed but resolved
by config order (§6.3).

### 6.2 Contact sequences, interpretations, and classification

A **contact sequence** is the span from the first frame with at least one active contact
until all contacts lift (`C = 0`). Within one device the engine state is `Idle`,
`Tracking` (candidate total contact count `T`), `Suppressed`, `DockOwned`, or `AxisOwned`
(one inline control active; §6.5). (`[[sequences]]` in §6.4 are *gesture sequences* and
are unrelated to a contact sequence.)

**Candidate state machine**

1. `Idle`: when a frame arrives with `C > 0` contacts, start a candidate with
   `candidate_total = C`, start time = frame time, start contacts = this frame's
   contacts, and remember this frame as the last full-count frame.
2. `Tracking(T)`:
   - Frame count `== T`: remember it as the last full-count frame; update gate validity
     and pending-control status (§6.5).
   - Frame count `> T`: **restart** the candidate at this frame with the new total count
     (`T = frame count`, start time/contacts = now/this frame). This handles staggered
     finger landings and added fingers: only the current count is evaluated. All gate
     interpretations and pending-control claims are discarded and recomputed for the new
     candidate.
   - Frame count `< T`: **complete** the candidate at this frame's timestamp using the
     last full-count frame's contacts for end positions; evaluate it once (§ below). Then
     state becomes `Suppressed` if contacts remain (`C' > 0`) or `Idle` if `C' = 0`.
     Lifting fingers one by one must not start smaller-finger gestures.
3. `Suppressed`: ignore every frame with contacts until a frame with zero contacts, then
   `Idle`. No gesture, sequence, or binding can fire for the remainder of a partially
   lifted contact sequence.
4. `DockOwned` / `AxisOwned`: see §6.5; normal candidate logic is bypassed until all
   contacts lift.
5. `advance(now_ms)` exists only for pending control-hold deadlines (dock or axis); no
   other timer changes recognizer state. Gesture timeout is checked at completion.

The candidate start is the latest frame at which the active contact count increased
(including the initial touch). Its start contacts/centroid and its last full-count
contacts/centroid are the anchor frames for metrics and zones.

**Gate interpretations (simultaneous combinations).** A binding or sequence step may carry
a gate constraint `(gate_zone, gate_fingers)` (§6.1, §5.2). At every candidate start or
restart with `T` contacts, the engine builds interpretations:

- The **ungated interpretation** always exists: gate tag `None`, active contacts = all
  `T` contacts, active finger count `P = T`.
- For each distinct gate constraint `(zone, k)` used by any binding or sequence step in
  the config: let `G` be the contacts whose start positions lie inside `zone`. If
  `|G| == k` and `T - k ≥ 1`, a **gated interpretation** exists with gate tag `(zone, k)`,
  gate contacts `G`, active contacts = the other `T - k` contacts, and active finger count
  `P = T - k`. Otherwise that gate constraint has no interpretation for this candidate.
  Gate contacts are fixed by tracking id for the candidate.
- On every full-count frame, a gated interpretation stays valid only while every gate
  contact is still active, still inside its `zone`, and displaced no more than
  `gate_slop_mm` from its gate-start position. A violation cancels that gated
  interpretation permanently for this candidate; the ungated interpretation and other
  gate constraints are unaffected. Validity through the last full-count frame is what
  matters at completion: if a gate contact is the first contact to lift, the candidate
  still completes using the last full-count frame. Any upward count change discards and
  rebuilds all interpretations.
- An interpretation's **active contacts** are all contacts for ungated, and non-gate
  contacts for gated. Its finger count is `P`; gate contacts never contribute to active
  centroids, zones, drift, spread, rotation, tap/hold/swipe/pinch classification, or
  command `{fingers}`/metrics.

**Metrics** (computed per interpretation over its active contacts, in mm using pad
width/height; contacts matched by tracking id)

- `duration_ms = completion_frame_time - candidate_start_time`.
- `centroid` = arithmetic mean of active contacts; `dx_mm`, `dy_mm` = end-minus-start
  centroid scaled by pad width/height; `distance = hypot(dx_mm, dy_mm)`.
- `finger_drift` = maximum displacement of any active contact from its start position
  (`max_i hypot(dx_i_mm, dy_i_mm)`). Active contacts in the last full-count frame all
  started in the candidate and have not lifted.
- `spread` = mean Euclidean mm distance of active contacts from their centroid, at
  candidate start and at the last full-count frame; `spread_delta = end_spread -
  start_spread` (`> 0` = fingers moved apart → pinch out; `< 0` = closer → pinch in).
  Defined for `P ≥ 2`.
- `rotation_deg` = cumulative rotation about the active centroid from frame to frame,
  matching active contacts by tracking id, unwrapping per-frame angle changes, summing
  over full-count frames, converted to degrees. Clockwise in calibrated screen coordinates
  (x right, y down) is positive. Active contacts closer than a tiny epsilon to the
  centroid contribute zero; with a single valid vector this is that vector's rotation,
  with several it is the mean per-frame rotation. (Two fingers turning like a dial
  accumulate their angle around the moving centroid; rotations where each contact's
  vector changes by the same angle agree exactly.)
- All angle/direction math uses calibrated coordinates (x right, y down; up = negative
  y). `atan2(dy_mm, dx_mm)` gives a screen angle in `(-180°, 180°]`.

**Gesture consumers and enabled features.** A **consumer** is a binding or a sequence
step (both carry the same matcher fields and a gate tag, `None` or `(zone, k)`). For an
interpretation with gate tag `g` and active count `P`:

- *rotate-enabled* means at least one **consumer with gate tag exactly `g`** has
  `pinch-clockwise` or `pinch-anticlockwise`, with exact active finger count `P` or
  wildcard.
- *diagonal-enabled* means at least one **consumer with gate tag exactly `g`** has a
  diagonal swipe motion (`up-left`, `up-right`, `down-left`, `down-right`), with exact
  active finger count `P` or wildcard.
- Zone constraints are ignored for enabling; only gesture pattern, count, and gate tag
  matter. A gated binding/step never enables diagonal/rotation classification for the
  ungated interpretation, and vice versa.

**Classification at completion** — for each surviving interpretation, evaluated in this
fixed precedence; the first applicable classification wins and yields at most one
`RecognizedGesture` for that interpretation:

1. **Hold** — if `P` is in `1..=5`, `duration_ms ≥ hold_ms`, and
   `finger_drift ≤ hold_slop_mm`: a hold (never reclassified as swipe/pinch/tap). Holds
   are exempt from `timeout_ms`. A hold gesture exists even if no hold consumer matches.
2. **Tap** — if `P` is in `2..=5`, `duration_ms ≤ tap_max_ms`, and
   `finger_drift ≤ tap_slop_mm`: a tap.
3. **Pinch / rotate** — if rotate-enabled and `|rotation_deg| ≥ rotate_threshold_deg`:
   rotate (`clockwise` if `rotation_deg > 0`, else `anticlockwise`). Otherwise, if
   `|spread_delta| ≥ pinch_threshold_mm`: pinch `out` if `spread_delta > 0`, else `in`.
   No rotation/spread match → continue to swipe. (If rotation meets its threshold but is
   not rotate-enabled, rotation is ignored and only spread can produce a pinch.)
4. **Swipe** — if `distance ≥ swipe_threshold_mm`: direction is
   - *cardinal-only* when not diagonal-enabled: horizontal dominates when
     `|dx_mm| ≥ |dy_mm|` (ties horizontal) → `right` if `dx_mm > 0` else `left`;
     otherwise `down` if `dy_mm > 0` else `up`.
   - *8-sector* when diagonal-enabled: nearest of the eight named directions in 45°
     sectors around `right` (0°), `down-right` (45°), `down` (90°), `down-left` (135°),
     `left` (±180°), `up-left` (−135°), `up` (−90°), `up-right` (−45°).
5. Otherwise that interpretation yields no gesture.

**Timeout:** for non-hold results (tap/pinch/rotate/swipe), if `timeout_ms > 0` and
`duration_ms > timeout_ms`, that result is discarded. Holds never time out.

**Choosing one gesture.** A gesture candidate is **actionable** when at least one
binding or sequence step with exactly the same gate tag matches it under §6.3 (any step
of any sequence counts; current sequence progress/window is not considered here).

- If one or more **gated** candidates are actionable, choose the highest-priority one:
  larger `gate_fingers` first, then gate zone name in ascending (byte-lexicographic)
  order. Discard all other gated and the ungated candidate.
- Otherwise choose the ungated candidate if one exists (actionable or not); if there is
  none, the contact sequence produces no gesture.
- Exactly one `RecognizedGesture` per completed contact sequence (or none) is passed to
  the combination/binding processing in §6.4. It carries kind/motion, active count `P`,
  gate tag, start/end active centroids, metrics, and completion time. An ungated gesture
  without matching binding/step is still produced and will reset/advance sequences as
  described in §6.4. There is no hidden cooldown or debounce.

### 6.3 Zones, matching, and priority

- A point is **in a zone** when `zone.x ≤ x ≤ zone.x + zone.w` and
  `zone.y ≤ y ≤ zone.y + zone.h` (boundaries inclusive; overlaps are allowed and
  resolved by priority, not zone order).
- A **consumer** (binding or sequence step) **matches** a recognized gesture when: its
  gate tag equals the gesture's gate tag (`None` for ungated, or the exact same `(zone,
  gate_fingers)` pair); its parsed gesture family and motion match; its finger count
  equals `P` or is wildcard; if it has `zone`, the candidate-start active centroid is in
  that zone; if it has `end_zone`, the completion active centroid is in that zone; and
  for holds, its delay `D` satisfies `D ≤ duration_ms / 1000`.
- **Standalone binding selection (non-hold):** among matching bindings, prefer in order:
  (1) exact finger count over wildcard, (2) a binding with `zone` over one without,
  (3) a binding with `end_zone` over one without, (4) earlier position in the config. The
  first under this ordering wins. A wildcard binding can win only when no matching
  exact-count binding exists; an exact unzoned binding beats a wildcard zoned binding.
- **Hold selection:** among zone-matching hold bindings for count `P`/wildcard with
  `D ≤ duration`, choose the **largest delay `D`** first; among bindings at that same
  delay prefer exact finger count over wildcard, then `zone` over none, `end_zone` over
  none, then config order. If no hold binding matches the count and zones, no command
  fires (even if a lower-delay binding of another finger count exists). Thus `hold` +
  `3-finger-hold+0.5` acts as "hold 0.5 s or longer" for three active fingers when
  released, and wildcard timed holds apply to counts without a more specific delay at
  that duration.
- **Sequence steps** use the same gesture/count/zone/gate/delay matching condition, but
  are not ranked against each other: every step of every sequence is tested for a match
  as described in §6.4.
- **Inline control precedence:** docks and axes are matched at candidate start/restart
  before gesture resolution (§6.5). A contact sequence consumed by a control produces no
  gesture; a pending control that never opens leaves normal gesture resolution (§6.2)
  and binding/sequence processing intact.

### 6.4 Sequential combinations

A `[[sequences]]` entry (owner-requested sequential combinations) has a name, a
`window_ms`, a command, and an ordered list of 2–6 steps. Each step is a matcher
(gesture + optional `zone`/`end_zone`/`gate_zone`/`gate_fingers`) with no command of its
own. A sequence fires only when all of its steps match consecutive recognized gestures
in order inside the time window.

**State:** the engine keeps, per configured sequence, `progress` (`0` = inactive, or
`1..=len-1` steps matched so far) and `last_completed_ms` (completion timestamp of the
most recent matched step). All progress is cleared on pause, reload, reset, and daemon
shutdown.

**Processing a recognized gesture** `G` at completion timestamp `t`:

1. **Expire:** for every sequence with `progress > 0` and
   `t - last_completed_ms > window_ms`, reset `progress = 0` (and clear its timestamp).
   Exactly `t - last_completed_ms == window_ms` is still valid. Expiration is lazy; no
   timer is needed.
2. **Advance:** for each sequence in config order, with `m = len(steps)` and progress `p`
   after expiry:
   - if `p > 0` and `steps[p]` matches `G` (0-based indexing): candidate progress
     `p' = p + 1`; otherwise if `steps[0]` matches `G`: `p' = 1`; otherwise `p' = 0`.
   - If `p' == m`: the sequence **completes** on `G`. A gesture advances at most one step
     per sequence. A completing gesture never also starts a new instance of the same
     sequence. (If the sequence was at `p > 0` and `steps[p]` did not match, `steps[0]`
     may still match to restart at 1.)
   - If `0 < p' < m`: set `progress = p'` and `last_completed_ms = t`.
   - If `p' == 0`: set `progress = 0`.
3. **Completion selection:** if one or more sequences complete on `G`, choose the one
   with the greatest number of steps; ties go to the earliest sequence in config order.
   For every sequence that completed on this gesture, reset `progress = 0` (they do not
   carry partial progress onward). Dispatch **only** the chosen sequence's command. The
   standalone binding for `G` is suppressed on this completion (no binding fires).
   Sequences that did not complete keep the progress computed in step 2.
4. **No completion:** if no sequence completes on `G`, fire a standalone binding for `G`
   per §6.3 if one matches; otherwise dispatch nothing. Sequences that partially advanced
   or restarted keep their progress.

**Consequences and edge rules:**

- Intermediate steps of a sequence are still recognized gestures. They fire their own
  standalone bindings (if one matches) before the sequence completes. To use a gesture
  purely as a sequence leader, give it no standalone binding, or accept both effects.
- A completed sequence's command uses gesture placeholders from the final step's
  recognized gesture and the final step's configured `zone`/`end_zone` (§4.6). It does
  not expose earlier steps' metrics. Dock item commands and axis commands cannot be
  sequence steps.
- Contact sequences consumed by the dock or an axis (or any pending control that opens)
  produce no recognized gesture, so they neither advance nor complete gesture sequences.
- If two or more sequences can complete on the same gesture, only the longest (ties:
  earliest config order) fires; all completing sequences reset. If none can complete,
  bindings resolve normally.
- Example: with steps `[A, B]`, gesture `A` arms `progress = 1`; a `B` within
  `window_ms` completes the sequence and suppresses `B`'s standalone binding; a `B` after
  expiry does not complete it and fires `B`'s binding instead. With shared prefixes,
  `[A, B]` and `[A, B, C]`: `A` → both at 1; `B` → `[A, B]` completes and fires, `[A, B,
  C]` advances to 2; `C` within `window_ms` completes the longer sequence.
- Pause/reload/reset clear all partial progress without firing; there is no HUD indicator
  for pending combos in the MVP.

### 6.5 Inline controls: quick-actions dock and axes

`[[docks]]` (discrete selection overlay) and `[[axes]]` (continuous absolute/relative
controls) are **inline controls**. Both are driven passively by the touchpad inside a
zone and use the centroid of **all** active contacts (gate anchors are not special for
controls).

**Trigger, priority, and activation.** At every candidate start/restart with `T > 0`:

1. Find matches: a control matches when `control.fingers == T` and the candidate-start
   centroid of all contacts lies inside `control.zone`.
2. Check all docks in config order, then all axes in config order; the first matching
   control **claims** the candidate. Docks therefore have priority over axes, and earlier
   config order wins within a kind. Only the claimed control can open/pend for this
   candidate; other controls are not reconsidered until the candidate restarts.
3. If the claimed control has `hold_ms = 0`: it opens immediately on this frame and the
   contact sequence becomes `DockOwned` or `AxisOwned`; normal gesture interpretations
   and resolution are bypassed until all contacts lift.
4. If `hold_ms > 0`: the control becomes **pending** with deadline
   `candidate_start_time + hold_ms`. Pending keeps the candidate normal for gesture
   classification if it ends before opening. Pending is cancelled if the contact count
   changes (an upward change restarts and re-evaluates all controls; a downward change
   completes the candidate normally) or if any contact's drift from its candidate-start
   position exceeds `tap_slop_mm` on a full-count frame. If the deadline is reached while
   the count is unchanged and every contact is still within `tap_slop_mm` of its start
   position — checked by `advance(now)` before applying a frame at the same or later
   timestamp, or by the poll timeout — the control opens, consumes the contact sequence,
   and no gesture/binding/sequence fires for it. Movement within the slop before the
   deadline does not re-anchor the zone check or drift origin. A cancelled/failed pending
   claim does not fall back to another control for the same candidate; normal gesture
   resolution applies instead.
5. Example: `fingers = 1`, `zone = "top-edge"`, `hold_ms = 200` makes a single-finger
   touchbar that opens only after a short still hold, not on quick top-edge cursor
   movement. The same pending semantics apply to axes.

**Common control-owned behavior.** While `DockOwned`/`AxisOwned`, each frame with at
least one contact updates the control from the centroid of all active contacts; the
contact count may change without closing it. A frame with zero contacts closes the
control as described below and moves the engine to `Idle` (a fresh contact sequence can
start on the next frame). Pause, reload, and quit close the control without commit/update
dispatch. After resume, the engine stays `Suppressed` until it observes a zero-contact
frame, so fingers resting on the pad at resume cannot open controls or fire anything.

#### 6.5.1 Quick-actions dock

A dock has `N = len(items)` ordered items. On opening (immediate frame or timer-only
`advance` using the latest full-count contacts), the selected item is computed from the
centroid's x coordinate: `index = min(N-1, floor(clamp(cx, 0, 1) * N))` — equal
horizontal segments of the whole pad left-to-right map to items in order. Every frame
with contacts recomputes this index and updates the selection if it changed. There is no
vertical selection or cancel region in the MVP; users may add a trailing "Cancel" item.

When a zero-contact frame arrives while `DockOwned`, the dock closes and the currently
selected item's literal command is dispatched once (no placeholders). If all contacts
never lift because of pause/reload/quit, the dock closes without commit. Engine outputs:
`DockOpened`, `DockSelectionChanged`, `DockCommitted`, and `DockClosed { committed }`;
the HUD derives visibility/highlight from them, and `replay` uses `DockCommitted` to
execute/print the command.

#### 6.5.2 Axis controls (absolute and relative)

An axis maps the centroid's coordinate `u` (`x` or `y`, per `axis = "x" | "y"`) inside
its trigger zone to an effective value in `[0, 1]`:

```text
raw   = clamp((u - zone_origin_axis) / zone_size_axis, 0, 1)
value = invert ? 1 - raw : raw
```

`zone_origin_axis`/`zone_size_axis` are the zone's x/w or y/h in normalized pad units, so
moving right (x axis) or down (y axis) increases `raw`; `invert = true` reverses it
(e.g. bottom→top increases brightness/volume on a side-edge strip). The value is computed
from all active contacts (toggle/extra fingers simply move the centroid; the control
stays owned until all contacts lift). The axis closes on a zero-contact frame without
extra dispatch; any un-emitted relative remainder is dropped.

**Absolute mode (`mode = "absolute"`):** the pad position *is* the output value,
quantized to buckets of `step_pct` percent. Let `max_index = floor(100 / step_pct)`
(decimal `f64`, floored) and
`bucket = clamp(round(value * 100 / step_pct), 0, max_index)`. The emitted values are
`value_pct = bucket * step_pct` and `value = value_pct / 100` (when `step_pct` does not
divide 100 the top bucket is slightly below 100; e.g. step 3% → buckets 0,3,…,99).

- On open, compute `bucket` from the opening contacts and **always emit one update**:
  `steps = 1`, `delta_steps = 0`, `delta_pct = 0.00`, `value`/`value_pct` from the
  bucket. Touchdown at 70% therefore commands 70% immediately.
- On every subsequent frame with contacts, recompute `bucket`. If it differs from the
  previously emitted bucket, emit one update with `steps = 1`,
  `delta_steps = bucket - previous_bucket`, `delta_pct = delta_steps * step_pct`, and the
  new `value`/`value_pct`, then remember the bucket. Frames within the same bucket emit
  nothing.
- On close, no further update is emitted. Example: `step_pct = 0.5`, opening at pad
  x = 0.70 in a full-width bottom zone emits `value_pct = 70.00`, `delta_steps = 0`;
  sliding to x = 0.72 emits `value_pct = 72.00`, `delta_steps = 4`, `delta_pct = 2.00`.

**Relative mode (`mode = "relative"`):** movement along the axis produces accumulated
signed steps that update a **persistent per-axis stored value** (owner decision
2027-01-01). The stored value is initialized to `0.5` (50%) when the engine/config
session is created, survives separate gestures and pause/reset, and is replaced on
config reload/Apply. It is independent of absolute finger position.

- At open, set `last_value = value` (finger effective position) and `accumulator = 0`;
  emit `AxisOpened { value = stored, value_pct = stored * 100, overlay }`; **do not emit
  a command yet**. The popup therefore shows the stored level from the first frame.
- On each subsequent frame with contacts, compute the new finger effective `value`; let
  `delta = value - last_value`, add it to `accumulator`, and set `last_value = value`.
  Let `step = step_pct / 100` and `k = floor(|accumulator| / step)` (whole steps). If
  `k == 0`, emit nothing. Otherwise subtract `sign(accumulator) * k * step` from
  `accumulator` (residual carried to later frames) and compute
  `new_stored = clamp(stored + sign * k * step, 0, 1)`; update the persistent stored
  value when it changes. Emit one `AxisChanged` update per frame with `steps = k`,
  `delta_steps = sign * k`, `delta_pct = delta_steps * step_pct`, and
  `value`/`value_pct` equal to `new_stored`/`new_stored * 100` (so `{value_pct}` in a
  command such as `wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%` applies the new
  stored level). If clamping leaves the stored value unchanged at a boundary, no command
  is emitted (the accumulated steps are still consumed; the residual rule is unchanged).
- Clamping at the zone edges means finger movement beyond the axis travel adds nothing
  to the accumulator. On close, any residual with `|accumulator| < step` is dropped (no
  final partial step); no update is emitted on the zero-contact frame.
- Example: `step_pct = 3.0`, zone spanning the pad x-axis (`zone.x = 0`, `zone.w = 100`),
  `invert = false`, stored value 0.50: opening at x = 0.10 emits nothing; sliding to
  x = 0.22 adds 0.12 → `k = 4` steps → stored becomes 0.62, one update with `steps = 4`,
  `delta_steps = +4`, `delta_pct = 12.00`, `value_pct = 62.00`; sliding back to x = 0.04
  adds −0.18 → `k = 6` steps → stored becomes 0.44, `steps = 6`, `delta_steps = -6`,
  `delta_pct = -18.00`, `value_pct = 44.00`; lifting and starting a new gesture keeps
  stored 0.44. A bottom-edge vertical scroll command can use
  `if [ {delta_steps} -gt 0 ]; then xdotool click --repeat {steps} 5; else xdotool click
  --repeat {steps} 4; fi` (right/down-positive → wheel down/up; swap 4/5 to taste).
- A seek-style relative command can pass `{delta_pct}` to a script (e.g. interpret the
  signed percent as percent of the media duration); state/level commands can use
  `{value_pct}` for the new stored level (e.g. `brightnessctl set {value_pct}%`,
  `wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%`) or `{delta_pct}` with tool-native
  relative syntax. These tools/scripts are user-configured commands; the toolkit injects
  no keys or media controls itself.

**Outputs and overlays.** An axis emits `AxisOpened { axis, value_pct, overlay }` and,
for every command-triggering update, `AxisChanged { axis, value_pct, steps, delta_steps,
delta_pct }` plus the corresponding rendered command dispatch; `AxisClosed { axis }` on
close or cancel. The absolute-mode opening update is dispatched together with
`AxisOpened`. Relative mode emits no `AxisChanged` until steps accumulate, then reports
the updated stored value. The HUD shows a popup slider for the axis only when
`overlay = true` (value shown is the stored/emitted value; relative popup updates on
step changes and AxisOpened, not on sub-step finger jitter). With several devices, each engine owns its
controls independently; the top-centre HUD shows the most recently opened active
top-centre popup (dock, or axis with `overlay = true`; an axis with `overlay = false`
does not claim the HUD), while a still-owned control on another device keeps running and
commits/emits on release even if not visible.

#### 6.5.3 Media-seek axes and leave behavior

An axis with `action = "media_seek"` uses the same claim/priority/hold/zone geometry
as a command axis, but never dispatches a shell command or renders percentage
placeholders. Instead the session media coordinator maps its updates to the selected
MPRIS2 player:

- **Snapshot on open.** The coordinator caches the selected seekable player
  (`bus name`, owner, `mpris:trackid`, title/url identity, duration, playback anchor)
  from the media worker without blocking the input loop. On axis open it snapshots that
  player and the current position; if no seekable player is cached the axis is still
  claimed (no binding fallthrough) but does nothing and no popup opens. Track identity
  (`trackid` plus title/url), bus owner, duration, and `CanSeek` are validated while the
  gesture is active; a change cancels the scrub without sending further seeks. Missing
  `mpris:length` after a seek on the same track does not cancel; a stale `Position = 0`
  does not override a newer `Seeked`/our committed target.
- **Absolute mode** uses the existing `step_pct` normalized buckets; preview target =
  `bucket_pct / 100 × duration`. **Relative mode** keeps no persistent axis level: it
  snapshots the opening position as its base, accumulates whole `step_pct` steps of pad
  travel, and each step shifts the preview target by `±seek_step_ms` (default 5000 ms),
  clamped to `0..=duration`. Residual sub-step travel is dropped on close. Relative
  media steps never modify `axis_values` used by command axes.
- **Preview, throttle, commit.** The popup (when `overlay = true`) shows the preview
  target immediately on every update. At most one seek is in flight per player;
  `SetPosition(trackid, target)` is sent, with `Seek(target − current)` fallback only
  for an explicit D-Bus method error (not on timeout). Live updates are coalesced to at
  most one seek per 80 ms and always keep the latest target; release sends the final
  target after any in-flight call finishes. On zero contacts the axis emits
  `AxisClosed { committed: true }`; pause/reload/quit/reset emit `committed: false`
  without a final seek (an in-flight seek may complete).
- **Leave behavior (`on_leave`).** On each frame while an axis is owned, the centroid
  of all active contacts is tested against the trigger zone. The first frame with a
  non-empty contact set whose centroid is outside the zone acts according to the
  setting; pending-hold behavior before open is unchanged:
  - `continue` (default for command axes): existing behavior, keep tracking.
  - `cancel`: stop the axis immediately, close its popup, emit
    `AxisLeft { axis, undo = false }`, and suppress remaining contacts until a
    zero-contact frame. For command axes this stops further dispatches; already-
    dispatched commands cannot be undone.
  - `undo` (valid only for media axes): cancel, then queue a restore seek to the
    opening snapshot position on the same track/owner, replacing any pending drag
    target. The popup closes immediately. If the player/track is no longer valid no
    restore seek is sent. Pause/reload/quit never trigger undo.
  A leave enters `Suppressed` until all contacts lift and never resumes on re-entry.

#### 6.5.4 Control reset and output summary

Pause, resume, and reload clear candidates, pending claims, control ownership, and axis
accumulators without committing or emitting commands. Relevant engine outputs are
`BindingFired`, `SequenceFired`, `DockOpened`, `DockSelectionChanged`, `DockCommitted`,
`DockClosed { committed }`, `AxisOpened`, `AxisChanged`, `AxisClosed { committed }`,
`AxisLeft { undo }`, plus raw control state for the HUD/replay. Command dispatch is driven
only by `BindingFired`, `SequenceFired`, `DockCommitted`, and command-axis
`AxisChanged` (which includes the initial update for absolute axes).

### 6.6 Worked examples

**Default config** (three-finger cardinal swipes, four-finger tap, active left/right
Brightness and Volume side axes, one three-finger top-edge dock, no active
sequences/gates):

- Three fingers landing outside the top 12% and moving left ≥ 25 mm, then lifting, fires
  `focus-left` (`xdotool key super+Left`); wide diagonal swipes still map to the nearest
  cardinal because no diagonal consumers exist.
- Any contact sequence whose candidate-start centroid lands in `top-edge` with exactly
  three contacts becomes `DockOwned`; sliding the centroid across the pad highlights
  `Close`, `Next layout`, or `Toggle float` in equal thirds; lifting all contacts commits
  the highlighted item. No `focus-*` action fires for that contact sequence even if it
  moved horizontally ≥ 25 mm.
- Four fingers landing (even staggered), then lifting within 250 ms and 8 mm of drift,
  fires `toggle-floating` (`xdotool key super+Escape`); holding them ≥ 500 ms with ≤ 8 mm
  drift produces a hold with no matching hold consumer, so nothing fires. Four-finger
  swipes/pinches have no consumers and do nothing.
- Adding a diagonal binding or sequence step such as `3-finger-swipe-up-right` switches
  three-finger ungated swipe classification to 8 sectors; an up-right swipe can then fire
  it, while unbound diagonal sectors produce nothing instead of falling back to cardinal
  consumers.

**Gate-anchored (simultaneous) example** — binding
`gesture = "2-finger-swipe-left"`, `gate_zone = "bottom-left"`, `gate_fingers = 1`,
`command = "anchor-left"`, with the default `focus-left` 3-finger swipe binding still
present and `bottom-left = [0, 75, 25, 25]`%:

- Three contacts land with one inside `bottom-left`; the gated interpretation has one
  gate contact and two active fingers, the ungated one has three active fingers. The
  active two swipe left ≥ 25 mm while the anchor stays inside the zone and within 10 mm
  of its start. The gated candidate classifies as 2-finger swipe-left and is actionable
  (matches the gated binding), so it is chosen over the ungated 3-finger swipe-left;
  `anchor-left` fires and `focus-left` is suppressed.
- If the anchor drifts out of `bottom-left` or > 10 mm before completion, the gated
  interpretation is cancelled; the ungated 3-finger swipe-left candidate is now the
  chosen gesture and `focus-left` can fire. With no contact starting in `bottom-left`,
  only the ungated interpretation exists and the default behavior applies.
- Adding a second contact to the anchor zone after starting restarts the candidate with
  the new total count; gate interpretations are rebuilt from the new start positions.

**Sequential example** — sequence `swipe-up-then-left` with
`window_ms = 900`, steps `[4-finger-swipe-up, 3-finger-swipe-left]`,
`command = "combo-left"`:

- A 4-finger swipe up outside the top-edge dock zone (≥ 25 mm, no standalone consumer)
  completes and arms the sequence (`progress = 1`); no command fires yet.
- A 3-finger swipe left outside the top-edge zone completing ≤ 900 ms later completes the
  sequence: `combo-left` fires and the standalone `focus-left` binding is suppressed for
  that final gesture.
- The same final swipe completing > 900 ms after the first does not complete the sequence
  (expired on arrival), so `focus-left` fires instead. A 3-finger swipe right in between
  does not complete the sequence, resets it (no step matches), and fires `focus-right`
  normally.
- A top-edge three-finger dock sequence in between produces no recognized gesture, so it
  neither arms nor advances nor completes any gesture sequence.

**Axis examples** (all commented in the tracked template; values from §6.5.2):

- `bottom-edge-scroll`: zone `bottom-edge = [0, 88, 100, 12]`%, `axis = "x"`, `fingers =
  1`, `mode = "relative"`, `step_pct = 3.0`, no overlay; sliding right emits positive
  steps (wheel down via `xdotool click 5`), left emits negative steps (wheel up via `4`).
- `seek`: same bottom zone, `axis = "x"`, `fingers = 3`, `mode = "absolute"`,
  `step_pct = 0.5`, `overlay = true`, `label = "Seek"`, command calling a user script
  with `{value_pct}`; touching at 70% emits 70.00 immediately and sliding to 72% emits a
  +2.00 delta, with a small top-centre popup slider while fingers remain down.
- `brightness`: zone `left-edge = [0, 12, 10, 76]`%, `axis = "y"`, `fingers = 1`,
  `mode = "absolute"`, `step_pct = 1.0`, `invert = true`, `overlay = true`, `label =
  "Brightness"`, command `brightnessctl set {value_pct}%`; touching near the top of the
  left edge emits ~99–100%, near the bottom ~1–0%.
- `volume`: zone `right-edge = [90, 12, 10, 76]`%, `axis = "y"`, `fingers = 1`,
  `mode = "absolute"`, `step_pct = 1.0`, `invert = true`, `overlay = true`, `label =
  "Volume"`, command `wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%`; sliding up the
  right edge raises the volume and the popup shows the current percentage.

---

## 7. X11 HUD, pad map, and tray

### 7.1 Overlay windows and rendering

- The HUD uses **two small always-on-top, override-redirect ARGB windows** on the
  primary RandR monitor — never a full-screen or full-width transparent strip (compositor
  blur/shadows apply to the whole window rectangle, so tight windows are required):
  - the **popup window** (`touchpad-toolkit-hud`) is exactly the size of the visible
    top-centre widget: dock = `dock_width × item_height` (default 432×44 for three items),
    axis slider = `min(3*item_width+2*item_gap, monitor_width-2*margin_top) × item_height`
    (default 412×44); centred horizontally with its top at `monitor_y + margin_top`. Its
    XShape input region is **empty** (fully click-through) so gesture overlays never
    intercept pointer input.
  - the **pad-map window** (same title/class) is exactly the pad-map card size (default
    256×210 for a 100×70 mm pad), placed using the normalized `[hud] pad_map_x` /
    `pad_map_y` fields inside the 20px-inset travel area of the primary monitor
    (`x = 20 + pad_map_x * max(0, monitor_w - card_w - 40)`, same for y; defaults `1.0`,
    `0.0` = top-right at `(monitor_x + monitor_w - 20 - card_w, monitor_y + 20)`). Its
    XShape input region is the card rectangle only so it **can be dragged with the mouse
    anywhere inside the monitor's 20px margin**: press-move-release moves the card live
    (clamped to the travel area), and dragging ends by updating the active config's
    `pad_map_x`/`pad_map_y` and atomically writing canonical TOML to the active config
    path (write errors are logged; runtime position is retained). The settings HUD Theme
    page also exposes the same placement via a draggable monitor preview and percent
    fields, so Save/Apply persists it through the normal editor path.
  Each window is created 1×1 while hidden, configured to its tight geometry only while
  visible, and unmapped when inactive. Neither takes keyboard focus, shows in
  taskbar/pager, loses stickiness across Qtile groups/desktops, or falls below normal/
  fullscreen windows (re-raised on root MapNotify/ConfigureNotify while visible; real
  Qtile/picom stacking and shadow behavior verified in Phase 4 QA).
- Rendering uses direct `egui` 0.29.1 tessellation/font-atlas painting into an EGL/GLES3
  context on the ARGB window, with premultiplied alpha (`ONE, ONE_MINUS_SRC_ALPHA`),
  matching fountain-of-colors' thin painter approach. No FBO passes, MSAA, readbacks,
  `glFinish`, textures beyond the egui font atlas, or per-frame shader/context creation.
  Each EGL context owner (HUD painter and settings-window painter) must make **its own**
  context current before creating/destroying its GL objects; dropping the HUD or applying
  a config while the settings window is open must never delete the settings window's
  shader/program/texture namespace (or vice versa). A private-Xvfb regression exercises
  Save & Apply with the pad map visible and proves the settings window still repaints.
  HUD outer backgrounds fill their tight window rectangles edge-to-edge with square
  corners (opaque `background`/1 px `border`); any outer rounding is solely the
  compositor's. All inner widgets (dock items, axis/media tracks and fills, pad regions)
  are also square (`corner_radius` is accepted only for config compatibility and ignored).
  No transparent alpha padding is painted around the outer window corners. `[hud]` geometry values are logical pixels at 1× (the reference
  Xvfb tests use 96 dpi; HiDPI scale factors are not guaranteed in the MVP).
- On a real GPU, software GL (llvmpipe) is rejected for the HUD unless
  `TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1` is set; that opt-in exists only for private
  Xvfb tests. If EGL/GL initialization fails at startup despite an X11 display, the
  daemon logs a clear warning, disables the HUD only (the tray uses its own X11
  connection and stays available), and continues gesture recognition/actions; `--headless`
  is the explicit no-X11 mode. Compositor absence is not an initialization failure.
- Overlay placement uses primary-monitor geometry from RandR with screen-0 fallback.
  No configuration for monitor selection exists in the MVP.

### 7.2 Quick-actions dock layout

- A horizontal bar centered at the top of the primary monitor with `margin_top`
  above it, `padding` around the item row, `item_gap` between items, `item_height` tall
  items, and equal item widths of `item_width` each. The outer bar is a square full-bleed
  rectangle; the compositor rounds its corners. Total preferred width =
  `2*padding + N*item_width + (N-1)*item_gap`. If that exceeds the monitor width minus
  `2*margin_top` horizontal margin, item width shrinks so the bar fits (items stay equal,
  so each item's on-screen segment still matches its pad-x segment).
- Bar background `background`, 1 px border `border`, item fill `surface` for unselected
  items and `accent` for the selected item, labels centered with `font_size` in `text`
  (unselected) or `accent_text` (selected). Item fills and the outer bar are square. Labels
  are single-line and clipped to their item; no icons, tooltips, hover, animation, or
  per-item colors in the MVP.
- The selected segment follows the engine selection index in real time as the pad
  centroid moves. The HUD maps exactly: dock item `i` occupies the same left-to-right
  fraction `[i/N, (i+1)/N)` of the bar as of the pad x-axis. The bar appears with the
  dock's first open event and disappears when the last contact lifts (commit) or on
  cancel/pause/reload. No fade animations are required in the MVP; a hidden dock keeps
  no mapped window.

### 7.3 Axis slider popup

- When an `[[axes]]` control has `overlay = true`, opening it shows a small top-centre
  popup at the same `margin_top` slot as the dock (the popup slot is shared: the most
  recently opened active dock or overlay-enabled axis is drawn; with one device only one
  can be active at a time). Axes with `overlay = false` (e.g. bottom-edge scrolling) show
  nothing. The popup is mapped when the axis opens and unmapped when it closes.
- Layout: a horizontal square full-bleed bar centred at top, `3*item_width + 2*item_gap`
  wide (default 412 px), clamped to the monitor width minus horizontal margins,
  `item_height` tall with `padding` using the `[hud]` theme; the compositor rounds the
  outer window. Inside, a square inner track (`surface`, 1 px `border`) spans the inner width; a square fill in `accent` covers the
  left fraction `value` (clamped 0..1; relative axes use the current effective position,
  absolute axes the last emitted bucket value). The label (`axis.label`, default the axis
  name) is left-aligned and the integer percentage (`round(value_pct)%`) right-aligned in
  `text` with `font_size`, drawn inside the track (single clean bar, no separate label
  row). To preserve contrast the text is clipped and colored per region: `accent_text`
  (dark) where it overlaps the `accent` fill and `text` (light) where it overlaps the
  unfilled `surface`. Single line, clipped to fit; no icons or animation required. This is the "small popup to show the adjustment" for brightness,
  volume, media seek, etc.; it repaints only when the displayed value changes, opens, or
  closes, and fades are not required.
- Brightness/volume example feedback: dragging on the left edge updates a "Brightness"
  bar from ~99–100% at the top to ~0–1% at the bottom (`invert = true`); the right-edge
  "Volume" bar mirrors the current percentage.
- **Media seek popup** (for `action = "media_seek"` with `overlay = true`): the same
  shared top-centre slot shows a two-line media card using theme colours and a timeline
  fill: top line shows the track title (falling back to the axis label) left-aligned and
  `preview / total` right-aligned in `m:ss` (or `h:mm:ss` for durations ≥ 1 h); the time
  column is measured first and a too-long title is single-line elided with `…` into the
  remaining width (never overlapping the time); below is
  the track with fill `preview / duration`. The preview follows the scrub target
  immediately even while D-Bus seeks are throttled. It hides on release/cancel/leave.
  The existing single-line percentage popup is unchanged for command axes.

### 7.4 Pad map debug overlay

- Toggled by the tray menu (Show pad map / Hide pad map); off by default. Visibility is
  session state and survives config reload; reset when the daemon exits. In `--headless`
  mode there is no pad map.
- Drawn as a small square full-bleed card window at the configured normalized position
  (§7.1) (the compositor rounds the outer corners) with the pad rectangle at the configured aspect ratio (`width_mm : height_mm`, width capped at
  240 px) using `background`/`border`. Every configured zone is outlined/filled in
  `accent` with a label (clipped or omitted when too small); live active contacts of the
  first selected device are drawn as dots in `text`/`accent_text`; a header line shows
  the device label and "Paused" when paused. The pad map updates on every touch frame;
  when no contacts are down it still shows the static zone map. Dragging the card with
  the mouse moves it live within the monitor's 20px margin and persists the resulting
  normalized `pad_map_x`/`pad_map_y` to the config file on release (§7.1).
- The pad map remains usable while gestures are paused (it continues to receive raw
  contact frames) but all top-centre popups (docks and axis overlays) are hidden/cancelled
  on pause. If HUD is unavailable, the tray item logs an error rather than crashing.

### 7.5 Systray (XEmbed)

- Linux/X11 tray uses native XEmbed (`_NET_SYSTEM_TRAY_Sn` selection owner,
  `_XEMBED_INFO`, dock request) on its own polled `x11rb` connection, with an
  override-redirect popup menu, matching the owner's polybar setup. No D-Bus,
  StatusNotifier, GTK, or extra polling thread. A deterministic 32×32 RGBA touchpad
  glyph is the icon; menu text is drawn with Spleen 8×16 ASCII glyphs adapted from
  fountain-of-colors (BSD-2-Clause notice retained). While the menu is visible it is
  explicitly stacked above all normal windows on open, and the tray connection selects
  root `SUBSTRUCTURE_NOTIFY | STRUCTURE_NOTIFY` so `MapNotify`/`ConfigureNotify`/
  `CirculateNotify` for other windows re-raise the menu above newly opened or restacked
  windows (ignoring its own configure events to avoid feedback loops). **Stacking
  priority is tray popup menu > HUD popup/pad map > normal windows:** all app overlay
  windows (HUD popup, pad map, tray menu) carry an internal `_TOUCHPAD_TOOLKIT_OVERLAY`
  window property; the HUD re-raise logic ignores map/configure events from any app
  overlay (so opening/raising the tray menu never causes the HUD to jump above it), while
  the tray menu still re-raises above HUD windows whenever visible. This prevents
  z-fighting/flicker when the pad map and tray menu overlap.
- Left or right click opens the menu:
  - **Configure…** (Phase 5, MVP): opens the settings window, or focuses/raises it if
    already open (§7.6)
  - **Pause gestures** / **Resume gestures** (label reflects state)
  - **Reload config**
  - **Show pad map** / **Hide pad map**
  - **Quit**
  Configure… is shown in the tray menu once the Phase 5 settings window is available
  (implemented; see §7.6).
- Pause semantics: entering pause cancels any pending/open control (dock or axis) without
  commit/update dispatch, drops queued media sends without undo, closes the popup, releases
  any pointer lock, and stops binding, sequence, control, and top-centre HUD
  activity; raw contacts keep flowing to the pad map if visible; engines/sequence progress
  are reset and resume (§6.5.4) requires an all-contacts-up frame before recognition
  restarts. Pause state affects only the daemon (tray and pad map still operate).
- Tray failure or absence is non-fatal: the daemon runs without an icon; when a tray
  manager appears later it docks (retrying on `MANAGER` announcements/owner changes).
  Closing/replacing the tray manager hides then re-docks the icon; Quit performs the
  normal clean shutdown. Menu actions are handled in the single event loop without
  blocking input.

### 7.6 Graphical configuration editor (MVP, Phase 5)

- **Invocation/lifecycle:** tray **Configure…** opens a normal WM-managed X11 window
  (title `Touchpad Toolkit Settings`, class `touchpad-toolkit`, resizable default
  **820×640**, minimum **800×520**) or focuses/raises it if already open. Window metadata
  must be well-formed EWMH/ICCCM for real WMs: `_NET_WM_WINDOW_TYPE_NORMAL`, normal
  WM protocol `WM_DELETE_WINDOW`, `_NET_WM_PID`, and a full 18-entry
  `WM_NORMAL_HINTS`/`WM_SIZE_HINTS` (using the standard WmSizeHints encoding, min size
  800×520) so WMs such as Qtile can parse it without error. Closing the window destroys
  its window/EGL surface/GL buffers while the daemon, HUD, and tray keep running;
  Configure… recreates it. One instance; no extra process/thread. Quit/SIGTERM closes it
  cleanly.
- **Visual design (fountain-of-colors §6.5 inspiration, required quality bar):** apply a
  custom Catppuccin-Mocha-like `egui::Style`/`Visuals` (not default egui dark) built from
  tokens: base `#1e1e2e`, mantle `#181825`, card `#24273a`, surface0 `#313244`,
  surface1 `#45475a`, overlay `#6c7086`, text `#cdd6f4`, subtext `#a6adc8`, accent /
  lavender `#b4befe` (primary accent; hover tint `#c6cff5`), green `#a6e3a1`, yellow
  `#f9e2af`, red `#f38ba8`, crust `#11111b`. Body ~13.5px, headings 21–22px, helper/section labels 11.5–12px,
  monospace only for commands/TOML/hex; interactive controls ~28–30px high with square
  corners (all egui/custom rounding zero) and visible hover/active/disabled/focus states.
  **Form layout & density:** compact desktop-settings density with one 30px control
  height for text inputs, combos, number fields and buttons; text vertically centered.
  Two field categories share a 150px left label column: (1) **stretched** text fields and
  multiline text areas fill the remaining row to the card's right padding; (2)
  **fixed-size** combos, number fields and buttons use one 124px width and are
  right-aligned on a shared right edge (toggles are fixed-size and right-aligned too).
  Buttons all use this fixed width/height. Combo triggers are custom-painted square
  controls with horizontally and vertically centered selected text, single-line ellipsis
  for long values, and a right-aligned arrow; long option text never grows the box.
  Content margins are 16×12, cards use 12px padding and 6px gaps, rows 4px gaps. Where
  two short fixed controls fit side by side they share a paired two-column grid (e.g.
  thresholds, dimensions, Fingers/Hold, Action/Mode) to avoid empty middle space.
  Command fields are auto-growing monospace multiline areas (minimum 2 rows, full
  control-column width); Raw TOML uses a large scrollable multiline editor (~460px maximum
  height). Selected text in every text edit is recolored dark (`crust`) on the lavender
  selection highlight so contrast stays high. Related fields are grouped under compact
  category headings (`TRIGGER`/`BEHAVIOR`/`OUTPUT`, `ITEMS`, `STEPS`, etc.) with helper
  text in the control column. Collection editors repeat the same rows inside square cards
  with title/delete header rows; no ad-hoc inline parameter rows.
  - **Sidebar (~184px, mantle background):** brand `Touchpad` / `Toolkit` (accent second
    line) plus `Settings` subtitle; top-to-bottom nav with 34px rows and active square
    surface0 highlight + full-row-height 3px accent left bar, muted text, hover highlight. Top group: Device &
    Pad, Engine, Bindings, Sequences, Axes, Docks, HUD Theme. **Raw TOML** is pinned at the
    bottom with a quiet config-file caption (full path on hover), and the **Auto save**
    toggle (off by default, session-local; square track/knob) sits just above it.
  - **Content pane (base background, 16×12px margins):** active page only, in a per-page
    scroll area; page title + short muted description + divider, then square cards
    (`#24273a`, 1px surface1 border, 12px padding) with uppercase muted
    section headings. Collection pages (Bindings/Sequences/Axes/Docks) use one card per
    item with a strong title, subtle row delete action, and the page's add button in the
    header toolbar; Engine/Theme group related settings into cards; Device & Pad shows the
    styled pad-map preview beside a zone list; Raw TOML wraps its monospace editor in a
    card with a visible Load button.
  - **Sticky full-width footer (mantle background, top border, 48px single row):** spans
    below both sidebar and content with 9px vertical padding. Left: colored status marker
    + truncated status text (`No unsaved changes` green / `Saved, not applied` yellow /
    `Unsaved changes` yellow / semantic status or validation error with tooltip). Right:
    custom-painted buttons in priority order **Save & Apply** (primary accent, lavender
    border/hover), **Apply** (secondary), **Close** (ghost), **Reload from file**,
    **Reset defaults** (subtle), all fixed 124×30px. Dirty Reset/Reload/Close (button or
    WM close) replace the action buttons in the same single row with an inline
    confirmation (`Keep editing` / destructive confirm) instead of a modal. Checkboxes in
    pages use matching custom toggle switches.
  - **Contrast rule:** text/glyphs placed on accent/lavender fills (primary buttons,
    selected labels, active toggle knobs, active pad zones, selection highlights) use
    dark `crust`/`base` text or a dark surface, never light `text`/white; selected
    `SelectableLabel`/list entries and the Device pad-region editor must use dark text on
    accent backgrounds, while tinted/dark zone fills use light text. Audit all themed
    widgets (combos, selected lists, zone preview, buttons, color swatches).
  - **Real text input (owner request 2027-01-01):** every text field supports editing
    shortcuts: Ctrl+A select-all, Ctrl+C/X copy/cut to the X11 `CLIPBOARD` selection,
    Ctrl+V paste from `CLIPBOARD` (including clipboard-history managers that own the
    selection), Ctrl+Z/Ctrl+Shift+Z/Ctrl+Y undo/redo, Unicode/UTF-8 character entry, and
    arrow/Home/End/Backspace/Delete/Tab/Escape. Key events arrive through the primary
    `x11rb` connection (so typing never depends on WM focus/event selection on another
    connection) and are forwarded into a second `libX11` connection's XIM input context:
    `XOpenIM`/`XCreateIC` with `XIMPreeditNothing | XIMStatusNothing`, synthesized
    `XKeyEvent` + `XFilterEvent`/`Xutf8LookupString`, and draining XIM protocol events on
    the Xlib fd. This provides XIM input-method support (mozc/fcitx/ibus via XIM), with
    graceful fallback to the `x11rb` keymap/Unicode mapping whenever no IC exists, XIM
    returns no translation, or XIM consumes a key without producing preedit/commit
    feedback. Clipboard/edit shortcuts bypass XIM. The window owns the
    `CLIPBOARD` selection while copied text is active and answers `TARGETS`/
    `UTF8_STRING`/`STRING` `SelectionRequest`s; paste requests conversion from the
    current owner asynchronously via `SelectionNotify`. Both X11 fds are polled.
  - **Focus on add:** when a new binding, sequence, axis, dock, dock item, or zone is
    added, its name/label text field receives keyboard focus with all existing text
    selected so typing replaces the default immediately.
  - **Animation/paint scheduling:** egui repaint requests are honored via a per-window
    repaint deadline (from `FullOutput.viewport_output[ROOT].repaint_delay`); the daemon
    poll timeout includes that deadline and services the UI on timeout, so combo/list
    popup opacity animations and cursor blink play out without continuous input. No 60fps
    idle loop when no deadline is requested.
  - Text entry supports backspace/delete/select-all/arrows/Home/End/Tab/Escape. The QA
    widget trace (`TOUCHPAD_TOOLKIT_UI_TRACE=1`) names used by tests remain stable across
    visual restyling. The settings window owns its own EGL context and makes it current
    before GL object creation/destruction; applying a new config (which destroys and
    recreates the HUD) must leave the settings painter intact and repainting.
- **Pages and controls (must cover every TOML setting):**
  - **Device & Pad** — `device.mode` (`auto`/`all`/`name`/`path`) with name/path fields,
    `swap_xy`/`invert_*`, fallback `width_mm`/`height_mm` (read-only detected values when
    `list` data is available); interactive **pad-map zone editor** showing the pad
    rectangle, all zones and draggable/resizable rectangles, add/delete/rename, and exact
    percentage fields with live validation.
  - **Engine** — all `[engine]` thresholds/slops/holds/timeout with ranges and units.
  - **Bindings** — table of bindings (name, gesture string with live grammar validation,
    `zone`/`end_zone` pickers, `gate_zone`/`gate_fingers`, command), add/remove/reorder.
  - **Sequences** — list of `[[sequences]]` with name, `window_ms`, command, and ordered
    step editors (each step: gesture + zone/end-zone/gate fields, add/remove/reorder
    within 2–6 steps).
  - **Axes** — list of `[[axes]]` with name, zone, axis x/y, fingers, hold_ms, mode
    absolute/relative, step_pct, invert, popup label, overlay toggle, command, plus
    Action (`command`/`media_seek`), `on_leave`, conditional Seek step (ms), and
    `[media] player` override (`auto` or exact bus name). Each card
    title shows the axis `name`; the HUD popup shows `label`. New axes default
    `label = name`, and editing the name in the GUI keeps `label` in sync while it is
    still auto-derived/empty/generic (`Axis N`); a manually customized label is
    preserved and can be edited in the "Popup label" field. Relative mode updates a
    persistent stored level and exposes it through `{value_pct}`/`{value}` plus the
    per-update `{delta_pct}`/`{delta_steps}`/`{steps}` tokens, so commands do not need to
    be rewritten when switching between absolute and relative.
  - **Docks** — list of `[[docks]]` with name, zone, fingers, hold_ms, and ordered item
    label/command rows (1–12).
  - **HUD Theme** — all active `[hud]` geometry fields (legacy ignored `corner_radius` hidden), a draggable monitor preview plus percent
    fields for `pad_map_x`/`pad_map_y`, colour swatches/pickers, and live hex validation
    for every colour; defaults use Catppuccin Mocha with lavender accent `#b4befe`.
  - **Advanced / Raw TOML** — read-only view of the effective canonical TOML and an
    editable raw view for power users; switching back re-validates and surfaces errors.
- **Shared validation:** the window calls the same `config.rs` parser/validator as
  `check`. Invalid fields show inline errors preserving the typed text; Apply/Save are
  blocked while any error exists (no silent clamp/fallback, no partial invalid config).
  Unknown zones, duplicate names, collection bounds, and cross-field rules are reported
  exactly as `check` does.
- **Apply/Save semantics:** edits change only an in-memory draft. **Apply** validates the
  draft, commits it as the active config, and transactionally reloads the running
  session (same rules as tray Reload: pre-open new devices, swap, cancel controls/clear
  sequences, preserve pause and pad-map state) without writing the file. **Save & Apply**
  writes the validated config to the active config path first, then applies. **Reload
  from file** discards the draft and re-reads the active path (invalid file shows an
  error, active session unchanged). **Reset defaults** loads the tracked default template
  into the draft (not written until Save/Apply). **Auto save** validates after each edit
  and writes valid warning-free drafts to the active path without recreating the session
  (`Saved, not applied` until Apply); invalid drafts are blocked and leave the file
  untouched. Successful Save/Reload updates the saved snapshot and footer pill. Closing
  writes nothing unless Auto save is on.
- **Backend/footprint:** no new GUI framework or crates: same direct `egui` 0.29.1,
  `x11rb`, `khronos-egl`, `glow`, `rustix` stack as the HUD. The settings window has its
  own X11 connection/EGL surface/font-atlas texture and adds its polled fd only while
  open; it repaints on input/explicit request (no 60 fps loop), renders an immediate
  follow-up frame after click/key input so draft mutations made during a frame (add/remove
  rows, dialog open/close, status text) are visible without waiting for another event, has
  zero added idle CPU when closed, and releases window/GL resources on close. It shares the previously
  approved egui-linked binary footprint; Phase 5 measures closed/open PSS/FD/binary impact
  and records it in ROADMAP before locking budgets.
- **QA trace hook:** when `TOUCHPAD_TOOLKIT_UI_TRACE=1` is set, traced interactive widgets
  emit `UI_RECT <name> <x> <y> <w> <h>` lines (client-logical coordinates) on stderr each
  painted frame. This is inert when unset and exists for deterministic private-Xvfb /
  xdotool interaction tests (no production behavior or data changes).

---

## 8. Lifecycle, errors, and robustness

### 8.1 Startup

- Parse CLI; `--help`/`--version` exit 0; usage errors exit 2.
- Acquire the single-instance lock (`run` only). Load/validate config (creating the
  default template for default-path `run` if absent). Fail loudly before opening devices
  or X11 on any config error.
- Open selected touchpad(s); fail with a permission/`list` hint when none usable. For
  `run` without `--headless`, connect to X11 (failure is a startup error). Initialize tray
  (non-fatal) and HUD lazily; HUD init failure logs a warning and disables overlays.
- Missing/bad explicit config, missing device, X11 connection failure, or held lock:
  print one clear stderr error, leave no lock/children/windows behind, exit 1.

### 8.2 Signals and shutdown

- SIGINT/SIGTERM request graceful shutdown; exit 0 after cancelling pending/open controls
  (docks/axes) without commit or update dispatch, clearing partial sequences, unmapping
  overlays, removing the tray icon/selection, closing devices/X11, and releasing the
  lock. No leftover X windows or helper children owned by the daemon. Running action
  commands are not killed.
- SIGCHLD: reap exited action children (`waitpid(-1, WNOHANG)`), log status only in
  verbose mode. No blocking waits in the event loop.

### 8.3 Transactional reload and pause

- Tray **Reload config**: read and validate the same config path first. On error, log the
  validation message and keep the current config/session/device/HUD state completely
  unchanged. On success, prepare new resources transactionally: open any newly selected
  devices before swapping, then install the new config/engines, close no-longer-selected
  devices, cancel pending/open docks/axes without commit/update dispatch, clear sequence
  progress, reset recognizers, and refresh HUD theme/layout/pad map. Pause state and
  pad-map visibility are preserved. A device open
  failure during reload also leaves the old session active and logs the error. No
  process restart and no action children are killed.
- No file watcher in the MVP; modifications apply on tray reload/restart/replay.

### 8.4 Runtime failures

- Device read error/ENODEV (touchpad removed) or fatal X11 connection loss in `run` with
  HUD/tray: log a concise error, perform the same cleanup as signal shutdown, exit 1.
  (The user/system service can restart the daemon; no auto-reconnect in the MVP.)
- A failed tray docking is non-fatal and retried on tray-manager announcements. A failed
  HUD show/repaint logs once and hides/disables the overlay without stopping gestures.
- Action spawn failure logs once per occurrence; child non-zero exit is logged only in
  verbose mode. No panic in the event loop for user/config/input errors.
- Bounded memory: input contact frames, engine state, and pending children are bounded by
  fixed maxima (≤64 contacts/device, ≤5 fingers in gestures, ≤64 zones, ≤256 bindings,
  ≤32 sequences × 6 steps, ≤16 axes, ≤16 docks × 12 items, ≤5 s pending-control timer,
  short-lived children reaped). No unbounded logs/files/caches.

---

## 9. Post-MVP scope (roadmap overview; detailed spec updates required before each phase)

These are planned directions, not MVP promises. Each phase re-opens `PLAN.md` before
implementation and needs owner go-ahead.

- **Phase 6 — Exclusive capture and pointer/window dragging.** Introduce explicitly
  configured consuming modes that call `EVIOCGRAB` only while active, with guaranteed
  ungrab on every exit/error path and verified handling of stale desktop touch state.
  First target: "four-finger drag moves the active floating window" and related pointer/
  window drag actions, with continuous movement events rather than one-shot commands.
  Normal passive gestures, gate-anchored gestures, sequences, axis controls, and the dock
  remain unchanged. Requires a dedicated capture safety spec and tests before code.
- **Phase 7 — Layers, widgets, and numpad.** Named layers/modes (toggled or momentary),
  arbitrary concurrent recognition of independent gestures on disjoint finger groups and
  multi-zone placement chords, radial menus, command grids, and a built-in 3×4 numpad
  layer with a pad-driven overlay and optional capture. Mouse-clickable spawned overlay
  items may be added here. The hardware dot/LED next to the calculator icon is
  investigated separately as an ASUS HID/vendor protocol task (low priority); the printed
  overlay remains drawn on the pad and needs no driver.
- **Phase 8 — Wayland (backburner).** Input reading of evdev remains usable, but overlays,
  tray, and config-window integration need a Wayland backend (layer-shell/StatusNotifier/
  input constraints). Only opened after X11 MVP and Phase 5–7 priorities are settled; new
  crates require owner approval. GNOME/Mutter may remain unsupported for overlay
  features.
- **Other candidates, not scheduled:** polygon/circular zones, per-app/window conditions,
  multiple profiles, HUD monitor selection, richer widgets, packaging/auto-start helpers.

---

## 10. Testing, budgets, and QA

### 10.1 Test layers (always inside `nix develop`)

- **Pure Rust unit tests:** config defaults/parse errors/validation boundaries/zone
  overlap/priority; gesture grammar; engine state machine; every classification rule and
  precedence; diagonal/rotation enabling (bindings and steps, per gate tag); threshold
  boundaries; exact vs wildcard and zone priority; hold delay selection; gate
  interpretation designation/cancellation/priority/ungated fallback; sequential
  matcher progression/expiry/window-boundary/overlap/completion/tie-break/binding
  suppression; dock and axis immediate/pending/cancel/open/update/commit paths; absolute
  bucket quantization and relative step accumulation/residual/drop; pause/resume/reload
  resets; trace parser; gesture and axis placeholder formatting/escaping/single-pass
  rendering; HUD layout math/selection/slider mapping; colours.
- **Input adapter tests without hardware:** construct raw evdev-style events for protocol
  B slot tracking (multiple slots, slot reuse, tracking-id release, out-of-order updates
  within a frame, `SYN_REPORT` batching, missing positions) and calibration/resolution/
  fallback math. If `/dev/uinput` is accessible, an opt-in integration helper may create
  a virtual multitouch touchpad to exercise the real input adapter end-to-end; it must
  clean up the virtual device. Tests must not open or grab the owner's real touchpad
  without permission.
- **Engine replay tests:** trace fixtures (start-up, swipes, pinch/rotate, holds,
  landing order, added finger, early lift, timeout, zones, gate-anchored gestures,
  sequential combinations, docks, absolute/relative axes) verify exact outputs and
  commands. `replay --dry-run` on the default config must yield the default worked
  outcomes of §6.6; real command execution tests use fake shell scripts that append to
  temp files (never xdotool/wmctrl/wpctl/brightnessctl on the live display).
- **CLI/integration tests:** `init`, `check`, `list`, `replay`, help/version, bad usage
  (exit 2), missing/invalid config (exit 1), default config creation, lock contention, no
  execution in dry-run. Child spawn/reap tests prove no zombies and no event-loop
  blocking.
- **Pointer-lock tests:** engine tests that `wants_pointer_lock` is true for owned
  axis/dock, pending controls, and matching non-tap gesture candidates (respecting
  count/zone/gate) and false for idle/tap-only/unmatched touches; private-Xvfb test using
  `PointerLock` + `xdotool mousemove` proving the cursor stays fixed while grabbed and
  moves again after release; no live display or touchpad is used.
- **Media tests:** pure timestamped tests for MPRIS player selection (playing > paused >
  recent, explicit override), track identity/cancel, position anchoring/track quirks,
  seek coalescing/final-commit/leave-undo and throttle deadlines; engine tests for
  media absolute/relative outputs and `AxisClosed`/`AxisLeft`; mock MPRIS service on a
  private `dbus-run-session` verifying SetPosition/Seek fallback, selection, signal
  updates, and cleanup without touching the owner's session bus or real players; HUD
  media popup layout/paint tests in headless egui and private Xvfb; settings tests for
  media fields. Real browser/VLC/mpv QA requires owner permission and is recorded as
  not-run until then.
- **HUD/headless egui tests:** headless `egui::Context` runs validate dock/axis-popup/
  pad-map layout and normalized placement math, selection highlight, slider fill/label/
  percentage, label clipping, overflow fit, theme changes, pad-map drag clamping/
  normalization, animation repaint deadlines, and paint only when model changes.
- **Config-window tests (Phase 5, MVP):** headless `egui::Context` tests drive every
  control/page mapping (device/zone editor/bindings/sequences/axes/docks/HUD/raw TOML),
  draft/validation/Apply/Save & Apply/Reload/Reset/Close/Auto-save state transitions, and
  file writes (temp paths only). Private-Xvfb `tests/config-ui-xvfb.sh` verifies the tray
  Configure… managed window, geometry/class/type, edits, dirty-state guards, apply/reload,
  session restart, resource/FD/window cleanup on close and Quit/SIGTERM, and closed-UI
  zero idle CPU; the Xvfb smoke test also asserts the full `WM_NORMAL_HINTS` property
  (18 CARD32, PMinSize flag, min 800×520) and `_NET_WM_PID` so malformed hints cannot
  regress real-WM window management; style tests assert the Catppuccin Mocha + lavender
  palette, and the pad-map placement preview/percent fields edit `pad_map_x`/`pad_map_y`.
  Private-Xvfb `tests/config-ui-edit-xvfb.sh` drives real xdotool clicks/typing
  into the settings window (using the opt-in `TOUCHPAD_TOOLKIT_UI_TRACE=1` rect log and
  stable widget rects): open from tray Configure…, open a ComboBox and assert frames keep
  painting while idle (animation repaint deadline), add a binding and paste from an
  external X11 `CLIPBOARD` owner into the auto-focused/selected name field, Save & Apply
  (file write + session apply), add another binding and verify Ctrl+A/Ctrl+C/Ctrl+V
  copy/paste, add a dirty binding, Reload → confirm discard, Reset defaults (no file
  write), dirty Close → confirm, then tray Quit exit 0, with all windows/processes
  cleaned up. Real-GPU memory/binary impact measured in Phase 5.
- **Private-Xvfb scripts (never the live display):** explicit
  `LIBGL_ALWAYS_SOFTWARE=1 TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1` opt-in. Verify managed/
  override window properties (ARGB depth, override-redirect, skip-taskbar/pager, above/
  sticky hints, top-center/top-right geometry on 1920×1080), empty XShape input region
  for popups and full-card input shape for the draggable pad map, rendered pixels for dock
  states, axis slider popup states (label/percent/fill movement), and pad map, xdotool
  pad-map drag geometry + normalized release position, window unmapped when hidden, no
  redraw while idle, and cleanup on SIGTERM/Quit/reload/pause. A fake XEmbed tray helper
  (compiled C in a temp dir, as in fountain-of-colors) verifies dock/reparent/menu
  actions: Pause/Resume, Reload config (valid and invalid), Show/Hide pad map, Quit,
  and that opening a new window above an open menu re-raises the menu above it. A second
  Xvfb test overlaps an open menu with the live pad-map HUD window, maps a normal window,
  pumps both connections, and asserts final stacking menu > pad map > normal window
  without z-fighting, plus GUI axis name/label sync tests.
- **Real-desktop QA (owner permission required):** run on the owner's Qtile/picom/polybar
  X11 session. Verify tray icon/menu in polybar, real-touchpad 3-finger focus swipes and
  4-finger tap (with harmless QA commands), quick-actions dock triggered by the top-edge
  zone appearing above normal/fullscreen windows and committing the highlighted item,
  gate-anchored and sequential combos with marker scripts, bottom-edge relative/absolute
  and side-edge axis popups using harmless marker commands (real volume/brightness only
  with owner permission), pad map showing zones/live contacts, the Phase 5 config window
  opened from tray Configure… (edit/zone-drag/apply/save/reload/reset/close), and
  pause/reload/quit cleanup, overlay performance. Never run tests that synthesize keystrokes/window actions on the
  live desktop without owner permission; restore state and leave no test processes/
  windows/devices.
- **Wayland/post-MVP phases:** only tick with a real session/feature verification; record
  "not run — reason" honestly for anything unavailable.

### 10.2 Manual MVP QA checklist

1. `check` accepts `config.toml`; corrupting a value/zone/gesture reports a clear field
   error; `init` creates the template and refuses overwrite unless `--force`.
2. `list` shows the real `ASUP1411:00 093A:200B Touchpad` as supported (permission
   granted) and lists axes/resolution; `auto` selects it.
3. Default gestures on the real touchpad: 3-finger swipes left/right/up/down each send
   the configured Qtile focus shortcut once at release; 4-finger tap toggles floating.
4. Top-edge three-finger dock: overlay appears above all windows, highlight follows pad
   x across the three items, release runs only the highlighted item; swipes starting in
   top-edge do not also focus; no dock command runs on pause/reload/quit.
5. Sequential combinations: with a temporary config pairing a leader gesture and a
   follower (e.g. 4-finger swipe up then 3-finger swipe left within `window_ms`) and
   marker-script commands, verify the combo command fires and the follower's standalone
   binding is suppressed; late/incomplete sequences fall back to the standalone binding;
   partial progress is cleared by pause/reload/quit; no combo state leaks across devices.
6. Simultaneous (gate-anchored) combinations: with a temporary gate binding (e.g. anchor
   one finger in `bottom-left` while two fingers swipe left), verify the gated command
   fires and the ungated three-finger binding is suppressed; drifting the anchor out of
   the zone or beyond `gate_slop_mm` cancels the gate and allows the ungated action;
   staggered landings/added fingers rebuild interpretations as specified; inactive gate
   bindings do not affect default gestures.
7. Axis controls and popup: with a temporary config and marker-script commands, verify
   bottom-edge relative scroll emits the expected `{steps}`/`{delta_steps}`/`{delta_pct}`
   per frame with residual carried/dropped correctly; bottom-edge absolute seek emits the
   opening value and delta updates and shows the "Seek" popup; left-edge "Brightness"
   and right-edge "Volume" popups track value (inverted, top = high); popups appear above
   windows, update smoothly, hide on lift, and emit nothing for axes with `overlay =
   false`; pause/reload/quit close controls without further dispatches.
8. Pad map toggles from tray, shows zones and live contacts, works while paused, and
   hides with no leftover window after quit.
9. Tray menu labels toggle Pause/Resume and Show/Hide pad map; valid reload applies new
   thresholds/theme/commands/axes/sequences; invalid reload leaves the session running;
   tray disappearance/reappearance re-docks.
10. SIGTERM/SIGINT/tray Quit exit 0 with no leftover process, X window, tray selection,
    lock, or zombie; second instance is rejected; an action child launched just before
    quit is not killed.
11. Idle CPU/FD/memory stability meets §10.3; no busy-poll; overlay-hidden idle uses no
    GL work.

### 10.3 Efficiency budgets (provisional; locked with owner after Phase 4 real baseline)

Measured on the owner's real X11 + Qtile + picom desktop with the release binary; Xvfb/
llvmpipe numbers are geometry/behavior-only and never budget evidence. Methods: CPU from
`/proc/<pid>/stat` over 60 s samples; memory from `/proc/<pid>/smaps_rollup` (PSS/Private_
Dirty/RSS) and FD count from `/proc/<pid>/fd`; binary size after strip; startup to first
ready; overlay latency from engine event to mapped/HUD update.

- Idle daemon (tray docked, HUD hidden, no touches), 60 s average: **≤ 0.1% of one core**;
  no periodic wakeups or drawing; PSS/Private_Dirty roughly in line with the owner's egui
  precedent, provisional **PSS ≤ 55 MiB, Private_Dirty ≤ 30 MiB** (locked after baseline).
- Active gesture/axis input and visible HUD updates (dock selection, axis popup, or pad
  map at ~60 Hz): provisional **≤ 3.0% of one core**, no unbounded per-frame growth;
  overlay hidden during normal gestures keeps idle-like CPU between touch frames. Axis
  command dispatch is bounded to at most one child spawn per frame per active axis;
  `{steps}` coalesces fast moves.
- Stripped release binary: provisional **≤ 4.5 MiB** (egui-linked; expected near the
  fountain-of-colors ~3.4 MiB class); startup to ready **≤ 300 ms**; HUD show after
  trigger **≤ 100 ms** (wall clock, no compositor stall).
- 10-minute active soak (touches/overlay toggles/reloads): stable RSS/PSS, FDs return to
  baseline, no zombies/leftover windows. Budgets missed are findings to fix or bring to
  the owner for an explicit PLAN revision.
- Settings window (Phase 5): zero added steady CPU/FDs/GL objects while closed; open idle
  repaints only on demand; record PSS/Private_Dirty and binary impact with the egui stack
  already linked, and lock or adjust budgets with the owner before Phase 5 sign-off. On
  Xvfb/llvmpipe these numbers are geometry/behavior evidence only.

### 10.4 Known MVP limitations (documented in README)

No exclusive capture or pointer/window dragging, no layers/radial menus/numpad, no
Wayland, no clicks on HUD widgets except dragging the pad-map card (the settings window
is mouse/keyboard-operated; top-centre popups remain click-through), primary monitor only, protocol-B touchpads only, tracks
only first device on pad map with `mode="all"`, labels depend on egui default fonts
(non-Latin glyph coverage may be limited), overlay transparency requires a compositor,
device loss is fatal (restart to recover), and command output is not captured. Normal gestures,
combos, and dock/axis manipulation move the pointer as a side effect of passive reading.
Simultaneous combinations are gate-anchored gestures only (one active gesture per contact
sequence; no arbitrary concurrent gesture groups or multi-zone placement chords).
Sequence steps are matched at gesture completion; intermediate steps may still fire their
own standalone bindings, and there is no HUD indicator for pending sequences. Axis
controls are quantized and dispatch at most one command per frame per axis (multiple
relative steps coalesced into `{steps}`); brightness/volume/scroll are still user
commands/scripts, while media seeking is a native MPRIS2 action. MPRIS support depends
on the app exposing the player (mpv needs the `mpv-mpris` plugin; browsers need Media
Session/MPRIS support and some sites ignore seek requests); all other media controls
(play/pause/next, media keys) remain out of scope. Media popup titles use the existing
UI font (non-Latin coverage limited).

---

## 11. MVP sign-off

The X11 MVP is signed off only when: all Phase 1–5 roadmap items (including the graphical
configuration editor) are ticked with real evidence; unit/integration/private-Xvfb
scripts pass after final changes; `cargo fmt --check`, `cargo clippy -- -D warnings`,
`cargo test`, and release build are clean; budgets in §10.3 (including settings-window
impact) are measured on real hardware and locked; real-desktop QA (owner permission)
passes the §10.2 checklist including the config window opened from the tray;
README/PLAN/ROADMAP/AGENTS agree with actual behavior; and no unapproved crates or files
outside the repo/app config are present.
