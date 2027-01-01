# AGENTS.md — working rules for Touchpad Toolkit

This file tells AI agents (and humans) how to plan, build, test, and commit work in this
repository. Read it together with `PLAN.md` and `ROADMAP.md` before touching anything.

## 1. Branches and documents

| Item | Owns | Answers |
|---|---|---|
| `PLAN.md` | The **Program specification** | *What* the toolkit is and does: stack, input, gesture/zone/dock semantics, config, HUD, tray, lifecycle, budgets, tests, risks. |
| `ROADMAP.md` | The **implementation checklist** | *In what order* and *how far along*: phases, tasks, exit criteria, verification evidence, change log. |
| `AGENTS.md` | How agents work here | Rules, workflow, commits, testing, pitfalls. |
| `README.md` | User-facing docs | Pitch, status, requirements, run/config instructions, limitations. |

- `master` is the active branch (native Rust/X11 implementation). There is no archived
  implementation branch in this repo.
- Precedence when documents disagree: the owner's latest explicit instruction wins, then
  `AGENTS.md` (process), then `PLAN.md` (spec), then `ROADMAP.md`, then `README.md`. If
  two documents disagree, fix them in the same piece of work — never silently pick one.
- `PLAN.md` stays a **spec**, not a task tracker. `ROADMAP.md` stays a **checklist**, not a
  place to define behavior. Put behavior in `PLAN.md`; link roadmap items to plan
  sections when useful.
- Phase 0 (docs + Nix dev shell) and Phase 1 (pure core) are done. Application code for
  each subsequent phase (Phases 2–5 are MVP, including the Phase 5 GUI editor; Phases
  6–8 are post-MVP) starts only when the owner explicitly opens that phase.

## 2. Non-negotiable rules

- **Never push.** No `git push`, remote creation, or remote/PR edits unless the owner
  explicitly asks for that action in the current message. Local commits only.
- **Never rewrite history.** No force-push, rebasing old commits, or amending existing
  commits unless the owner explicitly asks. Do not squash unless explicitly asked in the
  current message.
- **Planning gate.** Start a new phase (or any application code while its phase is not
  open) only after the owner explicitly says to start implementing that phase. While
  closed, only docs (and Phase 0 dev-environment work if requested) are allowed.
- **Plan first, code last.** Any behavior, config, dependency, protocol, or scope change
  updates `PLAN.md`, `ROADMAP.md`, and affected docs before code. See §3.
- **No unapproved dependencies.** The approved direct crate set is in `PLAN.md` §3
  (`evdev`, `serde`, `toml`, `confy`, `x11rb`, `khronos-egl`, `glow`, direct `egui`
  0.29.1, `rustix`, `libc`). No `clap`, `eframe`/`egui-winit`/`egui-glow`/`winit`/
  `glutin`/`wgpu`, Tokio/async-std, GTK/Qt bindings, `serde_json`, image libraries, or
  embedded scripting runtimes. Adding a crate family, C library, or build tool requires
  an explicit owner decision recorded in `PLAN.md`.
- **Runtime deps stay tiny.** One foreground Rust binary; no daemon helper, no Python/
  Lua runtime, no network, no snapshot/state files beyond the single-instance lock.
  Required runtime system pieces: Linux evdev touchpad access, X11, a compositor for
  transparent HUD pixels, `libEGL` + GPU driver, `/bin/sh`; optional user tools such as
  `xdotool`/`wmctrl` for configured commands.
- **X11 first; Wayland later.** X11 is the only supported backend through the MVP and
  Phases 6–7. Wayland is Phase 8 and must stay behind input/output/tray backend
  boundaries; do not add Wayland crates before that phase opens. GNOME/Mutter may remain
  unsupported for overlays.
- **Passive by default; capture only with a spec.** Normal operation reads evdev
  read-only alongside libinput and must never call `EVIOCGRAB` or otherwise take the
  touchpad from the desktop. Exclusive capture belongs only to explicitly configured
  consuming modes in Phase 6+, with guaranteed ungrab on every exit/error path and a
  dedicated capture-safety spec approved before implementation. Exception (owner-approved
  2027-01-02): optional `engine.lock_pointer` confines the X11 pointer with `XGrabPointer`
  to a 1x1 window while a configured axis/dock/potential non-tap gesture is active; it
  does not grab the touchpad and must always ungrab on lift/cancel/pause/reload/quit.
- **Touchpad-driven overlays.** MVP HUDs (quick-actions dock, optional axis slider
  popup, pad map) are driven by touchpad position, click-through (empty XShape input
  region), and never take focus. Mouse-clickable overlay items are post-MVP scope.
- **Commands, not scripting.** Users extend the toolkit with shell commands/scripts.
  Do not build an embedded scripting language, expression evaluator, plugin runtime, or
  hidden second config. The TOML file is the single source of truth; the future GUI edits
  the same schema. Built-in scroll/media/volume/brightness backends are not part of the
  MVP: axis controls dispatch commands/scripts with value placeholders.
- **Scope guard for the MVP.** libinput-gestures parity + zones/bindings + sequential
  combinations + gate-anchored (simultaneous) combinations + inline axis controls
  (absolute/relative zone sliders, edge scroll/seek/brightness/volume) + TOML + CLI +
  quick-actions dock + axis popup + pad map + XEmbed tray + the graphical configuration
  editor opened from tray Configure… (Phase 5). Exclusive-grab pointer/window dragging
  (Phase 6), layers/arbitrary concurrent gesture groups/radial menus/command grids/numpad/
  hardware LED (Phase 7), and Wayland (Phase 8) are not MVP features. Do not smuggle
  them in.
- **License/reference hygiene.** `libinput-gestures` is GPL-3.0-or-later and is a
  **behavioral reference only** — never copy its code, comments, or config text. The
  owner's `../fountain-of-colors` repo may be used as an architectural/pattern reference
  (same owner); if its Spleen 8×16 tray font (BSD-2-Clause, Frederic Cambus) or painter
  code is adapted, retain the copyright/license notice in the source and README. Do not
  copy third-party code with incompatible licensing.
- **Self-contained repo.** Do not modify `~/.config/touchpad-toolkit`, Qtile, picom,
  polybar, or desktop autostart during development/tests unless the owner explicitly
  asks for an install/integration step. Runtime config lives at the XDG path
  (`$XDG_CONFIG_HOME/touchpad-toolkit/config.toml`) or the explicit `--config` path.
- **No orphan processes or windows.** The daemon owns its devices, X11 connections, HUD
  windows, tray icon, and action children. On normal exit, errors, or signals it must
  cancel docks/axes without commit or update dispatch, clear partial sequence progress,
  hide overlays, close X11/tray/device resources, and release the lock. Action commands
  already spawned are intentionally left to finish (reparented on daemon exit) and must
  be reaped while the daemon lives. Tests must clean up Xvfb, fake windows, fake tray
  helpers, and synthetic uinput devices.
- **Live-display discipline.** Never run interactive/visual/input tests on the owner's
  live `$DISPLAY` without explicit permission. Iterative tests use private Xvfb displays.
  Never send synthetic keystrokes, clicks, window actions, or grabs to the live session
  from tests. If live QA is authorized, use harmless commands/fake scripts where
  possible, restore focus/workspace, and leave no test windows or processes behind.
- **No fake verification.** Tick a roadmap item only when its stated checks actually ran.
  If a real touchpad, GPU, compositor session, or display was unavailable, record
  **"not run — reason"** and leave the item unticked. Xvfb/llvmpipe results validate
  geometry/behavior only and must never be reported as real-GPU performance evidence.

## 3. Feature and change workflow — plan first, roadmap second, code last

1. **Read** `AGENTS.md`, `PLAN.md`, `ROADMAP.md`, and the relevant files.
2. **Update the spec first (`PLAN.md`).** Add/change every affected section (scope,
   protocol, config, engine semantics, HUD/tray, lifecycle, budgets, tests, non-goals).
   Remove anything stale. Record defaults; ask the owner only when truly blocking.
3. **Update user-facing docs** (`README.md`) when the change is visible.
4. **Refactor the roadmap (`ROADMAP.md`) before implementing** when scope, order,
   phases, dependencies, or exit criteria change. Re-read it top to bottom; renumber,
   regroup, remove obsolete items, add new tasks. Append a change-log row. Never leave a
   half-old, half-new roadmap.
5. **Implement** in small, self-contained increments matching `PLAN.md` and surrounding
   style. If implementation shows the plan is wrong, go back to step 2.
6. **Test** as you go (§5). A roadmap item is ticked only after its behavior exists and
   its checks pass.
7. **Tick verified roadmap items** and append concise evidence (command/result, hardware,
   "not run — no real touchpad session", etc.). Leave unverified items unticked.
8. **Commit** in the format below. Never push.
9. **Report** to the owner: what changed, what was verified, and any open risks.

## 4. Commit message format

Use **Conventional Commits**:

```text
<type>(<scope>): <summary>

[optional body: what changed and why, wrapped at ~72 columns]

[optional footer: Refs: R2.2, Plan: §6.2]
```

- `type`: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `style`, `chore`, `build`,
  `ci`, `revert`.
- `scope` (optional; prefer one): `cli`, `config`, `input`, `evdev`, `gesture`, `zones`,
  `engine`, `actions`, `trace`, `replay`, `hud`, `x11`, `tray`, `lifecycle`, `perf`,
  `gui`, `tests`, `docs`, `plan`, `roadmap`, `agents`, `readme`, `dev`, `repo`.
- `summary`: imperative mood, lowercase first letter, no trailing period, ≤ 72 chars.
- Body: explain *why* when it isn't obvious; call out behavior/config/performance changes.
- Footers: reference roadmap task IDs (`Refs: R2.3`) and plan sections (`Plan: §6.2`).
- One logical change per commit. Keep plan/doc commits separate from code when practical.
- Never commit broken code, generated QA captures, or unverified performance claims.
  Commits use the actual current date unless the owner explicitly requests another.
- Examples: `docs(plan): specify gesture classification and zone priority`,
  `feat(engine): resolve hold delays and binding priority`,
  `feat(hud): render touchpad-driven quick-actions dock`.

## 5. Testing and verification

Toolchain: use the Nix dev shell (`nix develop`, or `direnv allow` via `.envrc`); run
commands as `nix develop -c <cmd>` or inside an activated shell. It pins
`nixpkgs-unstable` via `flake.lock` and provides Rust 1.99.1 (`rustc`, `rustfmt`,
`clippy`) + Cargo 1.99.x, gcc/binutils/make/pkg-config/gitMinimal, libglvnd EGL/GLES3
headers+libs, X11/Xext/Xrandr/Xfixes/xcb headers+libs, `Xvfb`, `xwininfo`, `xprop`,
`xrandr`, `xdpyinfo`, `xdotool`, `wmctrl`, `xwd`, `evtest`, plus `LD_LIBRARY_PATH` and
`RUST_BACKTRACE=1`. Mesa/GPU drivers are host-provided via `/run/opengl-driver`; real
`/dev/input/*` and `/dev/uinput` are host-provided. The shell does not bundle Mesa,
ffmpeg, PipeWire, Python, or desktop toolkits. Do not rely on host dev packages outside
the shell or add tools to the shell without a PLAN update/owner approval.

- **Rust unit tests (`cargo test`)** must cover pure modules without devices, display, or
  X11: config parsing/defaults/validation/errors, gesture grammar, zone containment,
  engine state transitions/classification/precedence, binding/dock resolution, hold
  delays, placeholders/quoting, trace parser, HUD layout/selection math, colours.
- **Engine determinism:** tests feed synthetic frames with explicit timestamps; never
  depend on wall-clock sleeps for recognizer behavior. Cover staggered landings, added
  fingers, lifting one by one, timeout, threshold boundaries, diagonal/rotation enabling
  (per gate tag, bindings and sequence steps), exact-vs-wildcard/zone priority, gate
  interpretation selection/cancellation/fallback, sequential combo progress/expiry/
  window-edge/tie-break/final-binding-suppression, pause/reload resets, and dock/axis
  timer behavior (`advance` before frame at equal timestamps).
- **Axis controls:** test absolute bucket quantization (including `step_pct` values that
  do not divide 100), opening/initial dispatch, unchanged-bucket frames emitting nothing,
  relative accumulator/residual carry, multi-step coalescing, edge clamping, invert,
  overlay on/off, close dropping residual, and no command on pause/reload/quit. Verify
  placeholder formatting (`{value}`, `{value_pct}`, `{steps}`, `{delta_steps}`,
  `{delta_pct}`) and shell quoting. HUD tests cover the axis popup label/percent/fill.
- **Input adapter tests:** synthetic raw evdev event batches for protocol B slot tracking
  and calibration/resolution fallbacks; no real touchpad needed. Opt-in `/dev/uinput`
  synthetic touchpad helper is allowed only if it cleans up its virtual device. Never
  open/grab the owner's real touchpad in automated tests without explicit permission.
- **Action/CLI tests:** fake shell scripts append to temp files; prove shell quoting,
  placeholder single-pass behavior, dry-run (no execution), cwd=config directory,
  non-blocking spawn, reaping/no zombies, non-zero child status logging, exit codes,
  default config creation, lock contention. Never run configured `xdotool`/`wmctrl`
  commands on the live session in tests.
- **HUD tests:** headless `egui::Context` tests for layout/state/paint decisions; private
  Xvfb scripts for window properties, XShape empty input, pixels, hide/unmap, no idle
  redraw, overflow fit, selection updates, and cleanup. Private-Xvfb GL runs require
  `LIBGL_ALWAYS_SOFTWARE=1 TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1`; the software-GL opt-in
  must never be set in normal runs. Xvfb cannot validate real transparency/compositing,
  stacking against a real WM, or performance; record that honestly.
- **Tray tests:** private Xvfb with a fake XEmbed tray owner (C helper compiled in a
  temp dir) verifying dock/reparent, menu clicks (Pause/Resume, Reload valid+invalid,
  Show/Hide pad map, Quit), tray disappearance/reappearance, and cleanup; the owner's
  polybar tray is checked only in authorized live QA.
- **Config-window tests (Phase 5, MVP):** headless `egui::Context` tests drive every
  page/control mapping (device/zone editor, bindings, sequences, axes, docks, HUD theme,
  raw TOML) and draft/validation/Apply/Save & Apply/Reload/Reset/Close/Auto-save state
  transitions with temp-dir writes only. Private-Xvfb `tests/config-ui-xvfb.sh` verifies
  the tray Configure… managed window lifecycle, edits, dirty guards, apply/session
  reload, resource/FD/window cleanup on close and Quit/SIGTERM, and zero idle CPU when
  closed; no eframe/winit/GTK/extra event loop. Real-GPU memory/binary impact is measured
  in Phase 5, never claimed from Xvfb.
- **Real-desktop QA (owner permission required):** real touchpad gestures, tray in
  polybar, quick-actions dock and axis popups above normal/fullscreen windows, pad map,
  gate/sequence combos, the Phase 5 config window from tray Configure… (edit/drag zones/
  apply/save/reload/reset/close), pause/reload/quit, cleanup, and performance budgets. Use
  harmless marker scripts for combos/axes during tests; only exercise real volume/
  brightness/key actions with owner permission. Never create Qtile groups or change desktop config;
  restore focus/workspace and close test windows afterwards. Xvfb/llvmpipe results are
  never a substitute for real-GPU budgets.
- **Performance evidence:** measure real-session 60 s idle and active samples with
  `/proc/<pid>/stat`, `/proc/<pid>/smaps_rollup`, `/proc/<pid>/fd`, stripped binary size,
  startup, overlay latency, and a 10-minute soak as specified in `PLAN.md` §10.3. Record
  environment (GPU/driver/compositor/WM/display) and raw numbers in ROADMAP. Budgets are
  provisional until locked with the owner after the Phase 4 baseline.
- **Tests are not optional.** Never delete, skip, or weaken a test to get green. A failing
  budget is a real result: fix the code or bring a plan change to the owner; never relabel
  Xvfb/llvmpipe numbers as real-GPU results.
- **Manual QA checklist (`PLAN.md` §10.2):** run the relevant items; record pass/fail/
  not-run honestly.

## 6. Things to watch out for

### Rust / project shape

- Keep the dependency tree intentionally tiny and pinned (`Cargo.lock` committed). Each
  new crate needs owner approval first. `egui` is already needed for the MVP HUD, so the
  Phase 5 GUI reuses it rather than adding a toolkit.
- Hand-roll the small CLI; do not add `clap`. Keep `main` a thin orchestrator; pure logic
  lives in modules with no X11/evdev/process/clock dependencies (`config`, `gesture`,
  `zones`, `engine`, `trace`, HUD layout math). Use `Result` at boundaries; no panics in
  the event loop or for user/config/input errors.
- Maybe-unused deps: do not add crates "for later" (e.g., XTEST/Wayland) before the phase
  that needs them. Add them when the phase opens, with PLAN approval.
- Release profile: `opt-level = 3`, LTO, `codegen-units = 1`, `panic = "abort"`, strip;
  measure binary size/memory/startup.
- Touch-frame path should reuse buffers and avoid per-frame formatting, logging, or
  unbounded `collect()`s. Fixed maxima apply (≤64 contacts/device, ≤5 gesture fingers, ≤12
  dock items, ≤64 zones). Idle loop must block in `poll`, not spin or render.

### Raw input and calibration

- Protocol B only: never infer touches from `BTN_TOUCH` alone; use `ABS_MT_SLOT`,
  `ABS_MT_TRACKING_ID`, and `ABS_MT_POSITION_X/Y`, batching per `SYN_REPORT`. A slot's
  old coordinates must not leak into a new tracking id after release/reuse.
- `evdev::Device` synchronized mode handles `SYN_DROPPED`; do not switch to raw reads
  without an equivalent resync design. Frames can have zero contacts, arrive in bursts,
  or repeat identical coordinates; timestamps come from a monotonic clock in ms.
- Calibration order is fixed by PLAN §4.4: normalize with raw AbsInfo ranges, then swap
  xy, then invert x/y; swap physical width/height with `swap_xy`. Thresholds are in mm;
  resolution is preferred, config fallback only when resolution is zero/missing. Use
  `f64` for geometry/classification tests to keep tolerances predictable.
- Device reads are nonblocking and drained completely each wake. A read error or lost
  device is fatal with cleanup in the MVP; do not silently start polling other devices.

### Gesture engine (PLAN §6 is authoritative)

- Candidate start resets on every upward finger-count change; classification uses the
  last full-count frame when a finger first lifts; lifting one by one after completion
  suppresses the rest until zero contacts. Do not introduce hidden cooldowns or
  thresholds. Adding a finger can produce a different finger-count gesture; removing one
  mid-gesture never starts a smaller-count gesture.
- Fixed precedence: hold → tap → pinch/rotate → swipe; timeout rejects non-hold results;
  holds never time out. Diagonal swipe classification (8 sectors) and rotation pinch
  require the corresponding diagonal/rotate bindings to exist for that finger count or
  wildcard, ignoring zone constraints. Without diagonals, swipes are cardinal-only.
- Exact finger count beats wildcard; zone beats no zone; end_zone beats none; earlier
  config wins ties. Hold selection picks largest delay ≤ duration first, then specificity.
  One command per non-hold gesture. Do not "fire every matching binding" — that is not
  libinput-gestures behavior.
- Gate-anchored combinations (PLAN §6.2): at candidate start/restart build the ungated
  interpretation plus one per distinct `(gate_zone, gate_fingers)` used by consumers;
  a gated interpretation exists only when exactly `k` start contacts lie in the zone and
  at least one active contact remains. Gate contacts are fixed, excluded from all active
  metrics/classification/zones, and must stay active, in-zone, and within `gate_slop_mm`
  on every full-count frame or that interpretation is cancelled permanently. Diagonal/
  rotation enabling uses consumers with the **same gate tag**. If any gated candidate is
  actionable, choose by (gate_fingers desc, zone name asc) and suppress ungated; otherwise
  fall back to the ungated candidate. One chosen gesture per completed contact sequence.
- Sequential combinations (PLAN §6.4): each `[[sequences]]` entry keeps one progress
  counter and last-matched timestamp; expire only when `t - last > window_ms`; advance
  the next step if it matches, else restart at step 0 if it matches, else reset; a
  completed sequence suppresses the final gesture's standalone binding; longest sequence
  wins, ties earliest config; all completing sequences reset; completing gestures do not
  start a new instance; intermediate steps still fire their own bindings. No timers or
  HUD indicator for pending sequences; clear progress on pause/reload/reset.
- Inline controls (PLAN §6.5): at candidate start/restart check docks in config order,
  then axes in config order; the first matching control claims the candidate (immediate
  if `hold_ms = 0`, otherwise pending with the same drift/count cancel rules as the old
  dock). A cancelled/failed pending claim does not fall back to another control. Owned
  controls track the centroid of **all active contacts**; docks commit selected item on a
  zero-contact frame; axes map centroid coordinate along the zone axis to the effective
  value (clamp, invert), quantize absolute mode into `step_pct` buckets (emit on open and
  on bucket change), and accumulate whole relative steps (residual carried, dropped at
  close; no command on open/close). No commits/updates on pause/reload/quit.
- Keep the engine deterministic and clock-free: pass timestamps in; return structured
  outputs. If a test needs a sleep, the API is wrong.

### Actions

- All commands run via `/bin/sh -c` with cwd = config directory, stdin null, inherited
  stdout/stderr. Gesture placeholders are for bindings and sequence commands (sequence
  context = final step's gesture/constraints); axis placeholders are only for axis
  commands; dock commands are literal. Placeholder substitution is single-pass over the
  original template with shell single-quote escaping; unknown braces stay literal and
  context-specific tokens stay unknown to other command families. Never `eval` config
  values or re-expand substituted text. Axis updates dispatch at most one command per
  frame per axis (steps coalesced).
- Spawn asynchronously and reap via SIGCHLD (`waitpid(-1, WNOHANG)`); never block the
  input loop or capture child output. Dry-run spawns nothing and prints exactly one line
  per would-be command. Do not kill already-running action children on daemon exit.
- Never run configured commands on the live display during tests; use temp-dir marker
  scripts.

### X11, HUD, and tray

- HUD windows: ARGB depth-32, override-redirect, empty XShape input region, no focus
  steal, skip taskbar/pager, sticky, stacked above normal/fullscreen windows while
  visible; re-raise when new windows map while visible. Unmap when hidden and do no GL
  work then. Use primary RandR monitor geometry with screen-0 fallback.
- Reuse the fountain-of-colors lesson: real transparency needs a compositor and an
  RGBA8/alpha8 EGL config on the ARGB visual; clear to premultiplied `(0,0,0,0)` and blend
  with `ONE, ONE_MINUS_SRC_ALPHA`. No FBO/MSAA/readbacks/`glFinish`, no shader/context
  creation per frame, no 60 fps loop for a static HUD. Paint on input/model changes,
  Expose/Configure, or egui repaint requests only. The top-centre popup slot is shared:
  show only the most recently opened active dock or overlay-enabled axis slider; an axis
  with `overlay = false` maps no window. Unmap when the control closes.
- HUD init failure disables overlays with a warning; it must not stop gesture recognition
  or commands. Software GL (`llvmpipe`) requires the test-only
  `TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1` opt-in and is never performance evidence.
- Tray stays on its own polled `x11rb` connection with an override-redirect popup menu
  using Spleen 8×16 ASCII glyphs (retain BSD-2-Clause notice); no D-Bus/SNI, GTK, or
  polling thread. Tray absence/failure is non-fatal; handle `MANAGER` announcements and
  tray-owner changes. Pause cancels/hides docks and axis popups, resets engines/sequence
  progress, and requires an all-up frame after Resume; pad map keeps showing raw
  contacts while paused.
- Settings window (Phase 5 MVP): reuse the HUD's direct egui/X11/EGL stack only (no
  eframe/egui-winit/GTK); normal WM-managed window with its own polled fd/EGL surface
  only while open; editing changes a draft, writes nothing without Save/Save & Apply/
  Auto save, validates with the same `config.rs` rules, and Apply reuses the transactional
  session reload path. Closed window adds zero steady CPU/FDs/GL objects.
- Reload is transactional: validate then prepare new devices before swapping; failure at
  any step leaves the old config/session intact. Preserve pause and pad-map visibility;
  cancel docks/axes without commit/update dispatch and clear partial sequence progress.

### Performance and verification

- Budgets/methods live in `PLAN.md` §10.3. They are provisional until the owner locks
  them after a real baseline. Xvfb/llvmpipe numbers are geometry/behavior evidence only.
- Do not claim real-touchpad or real-display behavior from unit/replay/Xvfb tests. Record
  hardware/session conditions and "not run — reason" honestly.
- No unbounded caches/logs/files. The only runtime file the daemon writes besides the XDG
  config default/`init` is the single-instance lock; tests use temp dirs.

### Scope and verification

- Keep the MVP focused: passive raw gestures + zones + shell commands + sequential/gate
  combinations + inline axis controls + quick-actions dock + axis popup + pad map +
  XEmbed tray. Defer layers, arbitrary concurrent gesture groups, grab-based pointer
  control, numpad/LED, mouse-clickable overlays, and Wayland.
- Do not modify the owner's desktop config, tray setup, or qtile groups. Live QA requires
  explicit permission and careful cleanup.
- Preserve the exact engine precedence, priority, and dock rules above unless PLAN is
  updated with owner approval; many subtle UI bugs would otherwise hide in "reasonable"
  rewrites.

## 7. Where to find things

- `PLAN.md` — spec. Start with §1 (scope), §3 (stack), §4 (architecture/input/CLI),
  §5 (config), §6 (engine semantics), §7 (HUD/tray), §10 (tests/budgets).
- `ROADMAP.md` — current phase checklist, verification evidence, change log. Work
  top-down; only unticked tasks in the open phase.
- `AGENTS.md` — this file.
- `config.toml` — tracked annotated default/reference config; generated XDG defaults are
  copies of it. `README.md` shows the common fields/examples.
- Development environment (already present): `flake.nix`, `flake.lock`, `.envrc`,
  `.gitignore` — Nix dev shell with Rust 1.99.1, EGL/GLES3/X11
  headers/libs, Xvfb/xwininfo/xprop/xrandr/xdpyinfo/xdotool/wmctrl/xwd/evtest; host
  `/dev/input`, `/dev/uinput`, `/run/opengl-driver`. Use `nix develop -c <cmd>`; never
  assume host dev packages.
- Planned native layout (created as phases land):
  - `Cargo.toml`, `Cargo.lock` — pinned Rust project and approved crates.
  - `src/main.rs` — hand-parsed CLI and command dispatch.
  - `src/config.rs` — TOML schema/defaults/strict validation, confy XDG paths, template
    writing.
  - `src/gesture.rs`, `src/zones.rs` — grammar/zone/binding/sequence-step/axis model.
  - `src/engine.rs` — pure per-device candidate state machine, gate interpretations,
    classification, sequence matcher, binding resolution, dock and axis control state.
  - `src/input.rs` — evdev discovery, selection, calibration, slot tracker, nonblocking
    device adapter.
  - `src/actions.rs` — placeholders/quoting, `/bin/sh -c` spawn, child reaping.
  - `src/trace.rs` — replay trace parser/runner.
  - `src/hud/` — HUD state/layout plus thin X11/EGL/GLES3 egui painter and overlay window
    lifecycle (quick-actions dock, optional axis slider popup, pad map; exact file split
    may evolve without changing behavior).
  - `src/tray.rs`, `src/tray_font.rs` — XEmbed tray icon/menu and Spleen 8×16 glyphs.
  - `src/session.rs` — event loop, timers, pause/reload, signals, single-instance lock.
  - `tests/` — Rust integration tests, trace fixtures, fake scripts, private-Xvfb/tray/HUD
    shell helpers.
  - `src/config_ui.rs` — Phase 5 (MVP) egui settings window: lifecycle, pages/controls,
    pad-map zone editor, draft/validation/apply/save/reload logic, X11/GLES3 backend reuse.
  - Later phases: capture/continuous gesture modules (Phase 6), layers/widgets (Phase 7),
    Wayland backends (Phase 8).
- Runtime/build outputs: `target/`, `qa-out/`, `tests/tmp/` (ignored); user config in
  XDG config dir; no other persistent runtime files.

## 8. Quick checklist for every task

- [ ] Read `AGENTS.md`, `PLAN.md`, `ROADMAP.md`, and relevant files; confirm the phase
      gate is open for this work.
- [ ] Spec updated first (`PLAN.md`), including budgets/tests/non-goals if affected.
- [ ] `README.md` updated if user-visible.
- [ ] `ROADMAP.md` fully refactored when scope/order changed; change-log row appended.
- [ ] Code matches spec; no unapproved crates/deps; no smuggling of post-MVP scope.
- [ ] Inside the dev shell: `cargo fmt --check`, `cargo clippy -- -D warnings`,
      `cargo test`, and relevant replay/private-Xvfb checks pass.
- [ ] Pure engine/config tests are deterministic (no wall-clock sleeps); fake scripts
      used instead of live `xdotool`/`wmctrl`; no touchpad grabs.
- [ ] No orphan processes/X windows/fake devices; no live-display or Qtile/picom/polybar
      changes without permission.
- [ ] Roadmap checkboxes ticked only for verified work; "not run — reason" recorded where
      needed.
- [ ] Commit in `<type>(<scope>): <summary>` format; never push.
