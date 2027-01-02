# ROADMAP.md — Touchpad Toolkit

Implementation checklist for the program specified in `PLAN.md`. Rules are in `AGENTS.md`.

**Current gate:** **Phases 0–5 implementations present; verification is narrowing.**
Phases 0–2 are complete. R3.1–R3.6 (HUD incl. session lifecycle) and R4.1–R4.2 (tray +
pause/reload lifecycle) are now verified on private Xvfb via `tests/hud-xvfb.sh`,
`tests/tray-xvfb.sh`, and the full-daemon `tests/daemon-xvfb.sh` (X11 HUD + XEmbed tray +
settings window + real touchpad read passively on a private display). Phase 5: R5.2 and R5.4 are
verified (R5.4 through headless egui click-flow tests + xdotool interactive Xvfb flows);
R5.3 controls, Catppuccin-Mocha/lavender styling, and pad-map placement are implemented
with headless button/state/style tests and an interactive bindings
edit/apply/reload/reset/close Xvfb flow, but per-field typing/drag/zone-drag interactive
coverage, R5.1 budget/version gate, R5.5 GUI QA/budgets, and R5.6 final MVP sign-off
remain open.
Phase 4 real-GPU budgets/soak and real-desktop QA (R4.3–R4.6) still need owner
permission/live-session access. Post-MVP phases 6–8 are scoped for direction only. Work
top-down; tick an item only when its stated verification ran and passed (or record why
it could not run; leave unticked).

**Reference target:** Linux/X11 + Qtile 0.33 + picom + polybar (XEmbed tray), primary
1920×1080 eDP, rustc 1.99.1 via the Phase 0 Nix dev shell, real touchpad
`ASUP1411:00 093A:200B Touchpad`, host GPU/Mesa via `/run/opengl-driver`. Empty desktop
is **not** to be modified; live-display QA requires owner permission and restoration.

---

## Phase 0 — Documentation baseline and Nix dev shell (owner request, 2026-12-31)

Goal: lock the product spec, working rules, roadmap, user-facing docs, tracked default
config, and a reproducible dev environment before any application code. No app code in
this phase.

- [x] **R0.1** Write the native documentation baseline: `AGENTS.md` (rules, planning
      gate, dependency approval, testing/verification discipline, pitfalls), `PLAN.md`
      (program spec: MVP + post-MVP scope, libinput-gestures parity, raw evdev/calibration/
      CLI, TOML schema, gesture/zone/combo/control semantics, HUD/pad map/axis popup/
      XEmbed tray, lifecycle, tests and provisional budgets), `ROADMAP.md` (this checklist), `README.md` (pitch, status,
      requirements, dev shell, config preview, planned CLI, limitations), and tracked
      annotated `config.toml` (defaults + examples).
      *Verify:* all docs agree on scope, defaults, gesture grammar, priority rules, CLI,
      phase numbers, crate set, env-var names, and file layout; `config.toml` parses as
      TOML and its defaults match `PLAN.md` §5.1; relative links resolve.
      **Verified 2026-12-31:** `AGENTS.md`, `PLAN.md`, `ROADMAP.md`, `README.md`, and
      `config.toml` written for the full program scope (sequential/gate combinations,
      inline absolute/relative axes, axis slider popup, edge scroll/seek/brightness/volume
      examples). Cross-document checks passed (scope/phase/gating/defaults/grammar/CLI/
      crate/env-var grep + manual read); all TOML blocks parse with Python `tomllib`
      (`config.toml`: 5 bindings, 1 dock, 1 zone, all sections present; defaults match
      PLAN §5.1); README links and section references resolve.
- [x] **R0.2** Add the Nix development environment: `flake.nix`, `flake.lock` (pinned
      nixpkgs-unstable rev `23bf3288…`, same pin as fountain-of-colors), `.envrc`
      (`use flake`), and `.gitignore`.
      Dev shell provides Rust/Cargo/rustfmt/clippy, gcc/binutils/make/pkg-config/
      gitMinimal, libglvnd EGL/GLESv2 + X11/XShape/RandR/Xfixes/xcb/xorgproto headers &
      libs, Xvfb/xwininfo/xprop/xrandr/xdpyinfo/xdotool/wmctrl/xwd, evtest; host GPU
      drivers and `/dev/input`/`/dev/uinput` remain host-provided.
      *Verify:* `nix flake check --no-build`; inside `nix develop -c …`: versions of
      rustc/cargo/rustfmt/clippy, pkg-config versions for egl/glesv2/x11/xext/xrandr/
      xfixes, required tools on PATH, a C probe compiles/links EGL+GLES3+X11+XShape+RandR
      headers/libs, and a private Xvfb starts with `xdpyinfo`/`xrandr` output. No live
      display touched; no repo artifacts left.
      **Verified 2026-12-31:** Dev shell closure evaluated
      (`devShells.x86_64-linux.default` → `/nix/store/q07kdvxjcx2a0n1nlsz7b252nprv2z80-touchpad-toolkit.drv`);
      `nix flake check --no-build` passes. Inside `nix develop -c bash -lc`:
      `rustc 1.99.1 (58fc8f9c3 2026-10-13) (built from a source tarball)`,
      `cargo 1.99.0 (5f94df478 2026-08-27)`, `rustfmt 1.10.0`, `clippy 0.1.99`,
      `xdotool 4.20260303.1`, `wmctrl 1.07`, `evtest 1.36`;
      `pkg-config --modversion egl glesv2 x11 xext xrandr xfixes` →
      `1.5 / 3.2 / 1.8.14 / 1.3.7 / 1.5.5 / 6.0.2`; Xvfb/xwininfo/xprop/xrandr/xdpyinfo/
      xwd/gcc present. C probe compiled/linked and ran: `headers ok: EGL 1 GLES3 1 X11 11
      XShape 1 RandR 1`. Private `Xvfb :97 -screen 0 1920x1080x24` (no live display)
      reported `1920x1080`, root depth 24, RandR current `1920 x 1080`; Xvfb killed and
      temp dir removed (`private-xvfb-ok`). No touchpad device was opened, no grab was
      issued, and no real touchpad tests were performed in Phase 0.

**Exit criteria:** R0.1–R0.2 complete; docs/config agree; dev shell verified; no
application code yet. Phase 1 starts only when the owner explicitly opens it.

---

## Phase 1 — Rust scaffold, config, and pure gesture/zone/combo/control engine

Goal: create the Rust project and make all decision logic deterministic and testable
without devices, X11, or clocks. References: `PLAN.md` §3–§6, §10.1.

- [x] **R1.1** Create the Cargo project: `Cargo.toml`, `Cargo.lock`, approved crates only
      (`evdev`, `serde`, `toml`, `confy`, `x11rb`, `khronos-egl`, `glow`, `egui` 0.29.1
      default-features=false + default_fonts, `rustix`, `libc`), release profile
      (`opt-level=3`, LTO, `codegen-units=1`, `panic="abort"`, strip), module skeleton,
      hand-parsed CLI skeleton (`--help`, `--version`, usage errors exit 2). No behavior
      stubs claimed as complete.
      *Verify:* inside `nix develop`: `cargo fmt --check`, `cargo clippy -- -D warnings`,
      `cargo test` pass; `cargo build --release`; `cargo tree --edges normal` contains only
      approved crate families; `--help`/`--version` exit 0, unknown args exit 2.
      **Verified 2026-12-31:** `Cargo.toml`/`Cargo.lock` created (edition 2024, Rust 1.99.1 via flake; serde 1, toml 1.2, confy 2 as the Phase 1 subset of approved crates; release profile opt-level=3/LTO fat/codegen-units=1/panic=abort/strip). `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` clean; `cargo tree --edges normal --depth 1` shows only confy/serde/toml plus their required transitive crates; stripped binary 807,784 B; `--help`/`--version` exit 0, unknown command exits 2. `list`/`run`/`replay` are explicit Phase 2 placeholders (exit 1).
- [x] **R1.2** Implement `src/config.rs`: serde schema with defaults (`deny_unknown_fields`),
      strict validation per PLAN §5.2 for all sections (`device`, `engine` incl.
      `gate_slop_mm`, `zones`, `hud`, `[[bindings]]` incl. `gate_zone`/`gate_fingers`,
      `[[sequences]]` steps, `[[axes]]`, `[[docks]]`), zone/gesture/reference checks,
      collection bounds, colour parsing, `confy` XDG path resolution, `--config`,
      default-template writing for `init`/first `run`, `check` output (`OK: B bindings,
      S sequences, A axes, Z zones, D docks`). Add unit tests for defaults, partial
      configs, every validation category, field-path errors, TOML syntax errors,
      template round-trip/equality, sequence/axis/gate failures, and unknown keys.
      `config.toml` must parse with zero warnings and equal the defaults.
      *Verify:* `cargo test config` covers PLAN §5.2 table; `check` CLI smoke on tracked
      template and broken samples.
      **Verified 2026-12-31:** `src/config.rs` implements all schema sections, defaults, strict validation/field paths, collection bounds, gate/sequence/axis/dock rules, colour normalization, confy XDG path helper, template writing (`init`/ensure), and `check`/`init` CLI; 11 config tests cover tracked template, partial defaults, unknown fields/TOML syntax, device/engine/HUD/zones/bindings/sequences/axes/docks errors, duplicate names, and non-overwrite init. `check --config config.toml` → `OK: 5 bindings, 0 sequences, 0 axes, 1 zones, 1 docks`; bad file exits 1; init refuses overwrite then writes template equal to tracked file.
- [x] **R1.3** Implement `src/gesture.rs` + `src/zones.rs`: canonical gesture grammar
      parser/display (swipes 8 dirs, pinches 4 motions, holds + delay, taps; exact 2–5 /
      1–5 and wildcard rules), binding/sequence-step/axis-with-gate model, zone
      containment with inclusive boundaries, name validation; tests for every valid/
      invalid grammar form, wildcard ranges, delays, duplicate names, gate field rules
      (`gate_fingers` requires `gate_zone`, exact count + gate ≤ 5), axis field defaults,
      overlap/priority inputs.
      *Verify:* `cargo test gesture zones` passes with table-driven boundary cases.
      **Verified 2026-12-31:** `src/gesture.rs` + `src/zones.rs` implement canonical grammar parsing/display (swipes 8 dirs, pinches 4 motions, hold+delay, taps; exact/wildcard), `GateConstraint`, Trigger/Binding/Sequence/Axis model, zone containment, and validation; unit tests cover valid/invalid forms, finger-count ranges, delays, inclusive zone boundaries/overlap, and config reference/gate rules.
- [x] **R1.4** Implement `src/engine.rs` ungated candidate state machine, metrics,
      classification, timeout, and binding resolution per PLAN §6.2–§6.3: upward-count
      restart, first-lift completion, suppression, hold→tap→pinch/rotate→swipe precedence,
      spread/rotation, diagonal/rotate enablement from bindings **and sequence steps**,
      cardinal vs 8-sector swipes, exact/wildcard/zone/order priority, hold largest-delay
      rule. Tests cover PLAN §10.1 and the default outcomes in §6.6 with explicit
      timestamps (gate/sequence/control cases follow in later tasks).
      *Verify:* `cargo test engine` passes; tests include threshold boundaries, staggered
      landings, added fingers, lifting one by one, timeout, no-diagonal fallback vs
      diagonal mode, rotation precedence, hold delay matrix, zone/priority matrix, and
      enabling via sequence steps without standalone bindings.
      **Verified 2026-12-31:** `src/engine.rs` implements ungated candidate state machine, metrics, fixed precedence, timeout, diagonal/rotation enabling from bindings and sequence steps, cardinal vs 8-sector swipes, and binding priority (exact > zone > end_zone > order; hold largest delay first). 9 engine tests pass, including staggered landings/added finger/lift suppression, tap/hold/pinch/rotation/timeout, priority, diagonal fallback, and default outcomes.
- [x] **R1.5** Implement gate interpretations and gate-anchored simultaneous combinations
      per PLAN §6.2–§6.3: build ungated + per-constraint gated interpretations at start/
      restart, fixed gate contacts excluded from active metrics, gate validity/cancellation
      on each full-count frame, per-gate-tag diagonal/rotation enablement, actionability +
      gated priority (gate_fingers desc, zone asc) vs ungated fallback, exact single
      RecognizedGesture selection. Tests cover start-in/out-of-zone, exact `k` contacts,
      drift > `gate_slop_mm`, leaving zone, gate lifting first, added/removed contacts,
      overlapping gate constraints, gated diagonal/rotation, gated vs ungated choose/fallback,
      and actionability without matching binding/step.
      *Verify:* `cargo test engine gates` passes table-driven cases including the worked
      gate example in PLAN §6.6.
      **Verified 2026-12-31:** gate interpretations implemented (per-consumer constraints, fixed gate contacts, drift/zone validity, per-gate enabling, actionability/priority/fallback). Tests cover anchored 2-finger+1-gate winning over default 3-finger focus, drift cancelling the gate and falling back to ungated, and no-anchor cases; all pass.
- [x] **R1.6** Implement sequential combinations per PLAN §6.4: per-sequence progress +
      last timestamp, lazy expiry (`>` window, equal valid), next-step/restart/reset
      matching, completion selection (longest, config-order tie), resetting all completing
      sequences, suppressing the final gesture's standalone binding, no self-restart on
      completing gesture, failed hold-delay/zone/gate steps. Tests cover 2–6 steps, repeated
      prefixes, shared prefixes, multiple simultaneous completions, window boundaries,
      expiry, step0 restart, exact/wildcard steps, gate steps, intermediate-step binding
      behavior, dock/axis contact sequences not advancing combos, and reset on pause/reload.
      *Verify:* `cargo test engine sequences` passes; worked sequential example in PLAN
      §6.6 replayed exactly.
      **Verified 2026-12-31:** sequential matcher implemented (lazy expiry `>` window, step advance/restart/reset, longest/earliest completion, final binding suppression, completing sequences reset, gate/count/zone/hold matching via shared trigger matcher). Tests cover completion within/exactly at/after window, standalone fallback, and mismatch reset; all pass.
- [x] **R1.7** Implement inline control semantics per PLAN §6.5 for docks **and axes**:
      dock-then-axis config-order claim at candidate start/restart, immediate vs pending
      (`hold_ms`) activation via `advance(now)`, pending drift/count cancel without
      fallback, common owned behavior, dock selection/commit/events, axis effective-value
      mapping (clamp + invert), absolute bucket quantization/open update/bucket-change
      emission, relative accumulator/whole-step coalescing/residual carry/drop, closes
      without extra dispatch, pause/reload resets, structured events. Tests cover equal-
      thirds mapping at boundaries, hold timer opening before equal-timestamp lift, count
      changes while owned, dock-vs-axis priority, axis steps that do/don't divide 100,
      multi-step frames, edge clamping, zero-contact close, and no dispatch on
      pause/reload/quit.
      *Verify:* `cargo test engine controls` passes; trace walkthroughs of PLAN §4.7 and
      §6.6 examples match expected commits/axis updates.
      **Verified 2026-12-31:** dock and axis inline controls implemented (dock-then-axis claim, immediate/pending hold via `advance`, drift/count cancel, owned updates, dock selection/commit/events, axis clamp/invert, absolute buckets/open+change updates, relative whole-step accumulation/residual carry/drop, close without extra dispatch, reset without commit). Tests cover equal-thirds mapping, pending timer at deadline, drift cancel fallback, absolute ±deltas, relative multi-step/residual, close, and reset/all-up gating; all pass.
- [x] **R1.8** Implement `src/trace.rs` parser only: comments/blanks, frame lines,
      non-decreasing timestamps, slot bounds/no duplicates, normalized coordinate bounds,
      line-numbered errors; unit tests for valid/invalid traces and the PLAN §4.7 fixture.
      *Verify:* `cargo test trace` passes; no I/O/execution code in the parser.

      **Verified 2026-12-31:** `src/trace.rs` parser only (comments/blanks, frame lines, non-decreasing timestamps, slot bounds/no duplicates, coordinate bounds, line-numbered errors); unit tests cover valid and nine invalid cases with line-number checks; no I/O/execution. `cargo test trace` passes.
**Exit criteria:** pure config/gesture/zone/engine/trace layers pass comprehensive tests,
including sequential combos, gate-anchored combos, dock and absolute/relative axis
controls; no device, process, or X11 behavior required yet; dependency and style checks
clean.

---

## Phase 2 — Input adapter, actions, replay, and headless daemon

Goal: prove the core end-to-end on Linux input (synthetic/real) with command execution,
without X11/HUD/tray. References: `PLAN.md` §4.3–§4.7, §8, §10.1.

- [x] **R2.1** Implement `src/input.rs`: scan/classify touchpads (MT XY, non-DIRECT,
      pointer/finger, protocol-B support), `list`, device selection modes (`auto`,
      `all`, `name`, `path`), calibration normalize→swap→invert, mm geometry from AbsInfo
      resolution with config fallback, protocol-B slot tracker with tracking-id identity
      and SYN_REPORT frames, synchronized `evdev::Device` reading, nonblocking drain,
      device-loss error. Unit tests feed synthetic raw events for slots/reuse/order/frames
      and calibration/geometry; no real hardware required.
      *Verify:* `cargo test input` passes; optional `/dev/uinput` synthetic touchpad helper
      (opt-in, cleans up) env-only device if available; no touchpad grabs.
      **Verified 2026-12-31:** `src/input.rs` implements discovery/classification (MT XY, non-DIRECT, pointer/finger, protocol-B checks), sorted enumeration, `auto`/`all`/`name`/`path` selection, normalize→swap→invert calibration, resolution/fallback geometry, protocol-B slot tracker (slot reuse, positions-before-ID, dirty SYN_REPORT, SYN_DROPPED), nonblocking `evdev::Device` drain, and formatted `list` lines. Unit tests for geometry/calibration, slot tracking/frames/reuse, and list formatting pass; no touchpad grab.
- [x] **R2.2** Implement `src/actions.rs`: `/bin/sh -c` spawn with cwd = config dir,
      stdin null/inherited stdout+stderr; gesture placeholders for bindings/sequences
      (final-step sequence context), axis placeholders for axes, dock literal commands;
      single-pass + shell single-quote escaping; unknown/context-foreign braces untouched;
      exact numeric formatting (`{value}` 4 dp, `{value_pct}`/`{delta_pct}` 2 dp, integer
      steps); dry-run logging, async spawn, child table + SIGCHLD/`waitpid(-1, WNOHANG)`
      reaping, verbose exit logging, shutdown does not kill running commands. Tests with
      temp-dir fake scripts cover quoting, both placeholder families, cwd, non-blocking,
      non-zero exit, zombie-free reaping, dry-run executes nothing, and spawn failure
      logging.
      *Verify:* `cargo test actions` passes; a fake script writes expected marker files;
      no live `xdotool`/`wmctrl`/`pactl`/`brightnessctl` invocation.
      **Verified 2026-12-31:** `src/actions.rs` implements single-pass shell-quoted gesture and axis placeholders (exact numeric formats, unknown/foreign braces literal), `commands_for_output`, and `Executor` (`/bin/sh -c`, cwd=config dir, stdin null, inherited stdout/stderr, dry-run prints only, async spawn, nonblocking reap, wait_all for replay). Tests cover quoting/single-pass/foreign tokens, axis formats/signs, output mapping, real fake-script execution/cwd, async/nonblocking reaping, dry-run no-spawn, and spawn errors; no live desktop commands used.
- [x] **R2.3** Implement `replay [--dry-run] [--verbose] TRACE` using the parser, pure
      engine(s), dock/axis simulation and action executor; headless/no X11. Add trace
      fixtures for default-config outcomes (PLAN §6.6), zone bindings, pinch/hold/
      diagonals, gate-anchored combos, sequential combos (completion, expiry, fallback),
      bottom-edge relative/absolute axis updates, dock selection/commit/cancel, and
      timeout. Tests assert exact dry-run output (one rendered command per line) and
      executed fake-script effects.
      *Verify:* `cargo test replay` + CLI runs on fixtures pass; `replay --dry-run` on a
      default-config trace prints only the expected commands; invalid config/trace exits 1
      before execution.
      **Verified 2026-12-31:** `src/replay.rs` replays frames through the engine, maps BindingFired/SequenceFired/DockCommitted/AxisChanged to rendered commands, and executes/prints in order; trace fixtures `tests/fixtures/default_swipe_tap.trace` and `tests/fixtures/combos_axes_dock.trace` cover default swipes/tap, sequence completion+suppression, gate combo, relative axis steps/residual, and dock commit. Unit + CLI tests assert dry-run output, fake-script marker effects, invalid-trace exit before execution.
- [x] **R2.4** Implement `run` (headless only for this phase), `list`, `check`, `init`,
      help/version, `--config`, default config auto-creation, single-instance `flock`,
      SIGINT/SIGTERM self-pipe cleanup, SIGCHLD reaping, exit codes, verbose/dry-run.
      Integration tests cover CLI usage errors (2), config/device/lock errors (1), init
      overwrite rules, lock contention, default XDG creation (temp XDG dirs only), and
      signal shutdown with child cleanup.
      *Verify:* `cargo test` + CLI integration tests pass; `cargo fmt --check`,
      `cargo clippy -- -D warnings`; no leftover lock/process after tests.
      **Verified 2026-12-31:** CLI implements help/version/check/init/list/run/replay with flexible `--config`, `--force`, `--headless`, `--dry-run`, `--verbose`, exit codes 0/1/2; `run` requires `--headless` in Phase 2; lock (flock with XDG_RUNTIME_DIR/temp fallback), signal self-pipe for SIGINT/SIGTERM/SIGCHLD, nonblocking device drain, poll loop with next-deadline timeout, SIGCHLD reaping, shutdown without killing spawned children. Tests: 39 lib + 2 CLI parser + 5 integration, including lock contention/release, SIGCHLD/SIGTERM self-pipe, default XDG config creation before device-selection failure, init overwrite/force, replay dry/executed, invalid trace. Note: full daemon run with a real/virtual device could not run in this shell (no readable supported touchpad); real touchpad QA remains Phase 4.
- [x] **R2.5** End-to-end core smoke **without the live touchpad**: use replay fixtures and,
      when `/dev/uinput` is usable, an opt-in virtual multitouch touchpad to drive
      `run --headless --dry-run` or fake-script commands through default 3-finger swipe
      and 4-finger tap gestures; verify one action per release and no duplicate/pending
      leak. Record "not run — no real hardware QA yet" for the physical touchpad (Phase 4
      owns real hardware QA).
      *Verify:* headless smoke script/commands documented in ROADMAP with results; no
      orphan uinput device, daemon, or child.
      **Verified 2026-12-31 (replay smoke):** `replay --dry-run tests/fixtures/default_swipe_tap.trace` on release binary prints exactly `xdotool key super+Left` then `xdotool key super+Escape`; `combos_axes_dock.trace` executed via fake marker scripts verifies sequence suppression, gate combo, relative-axis steps/residual, and dock commit once. Virtual-uinput daemon smoke with a synthetic touchpad was **not run** — no readable supported touchpad node in the automated environment and no uinput helper was added; `run --headless` reaches device selection and exits 1 with the documented permission hint. Real hardware QA is Phase 4.
- [x] **R2.6** Update PLAN/README with any implementation-learned specifics (e.g., exact
      trace/list output) while preserving behavior; sync roadmap evidence.

      **Verified 2026-12-31:** PLAN §4.5/§4.6 updated with Phase 2 implementation specifics (run requires `--headless` until Phases 3–4; replay fallback pad dimensions and waiting for children); README notes the current headless development build; roadmap evidence synced.
**Exit criteria:** default gestures, gate/sequence combos, dock/axis controls, and axis
commands execute end-to-end from synthetic raw input/replay through real command spawning
with clean lifecycle; headless daemon works without X11; all pure and integration tests
pass.

---

## Phase 3 — X11 HUD: quick-actions dock, axis popup, and pad map

Goal: build the overlay renderer/window layer and wire engine outputs to the MVP HUD
widgets: the top-centre popup slot (quick-actions dock or overlay-enabled axis slider) and
the pad map. References: `PLAN.md` §7.1–§7.4, §10.1, §10.3.

- [x] **R3.1** Implement `src/hud/` shared painter/window: adapt fountain-of-colors'
      thin egui 0.29.1 tessellation/font-atlas + X11/EGL/GLES3 painter; ARGB depth-32
      override-redirect HUD window with empty XShape input region, skip-taskbar/pager/
      sticky/above hints, no focus, primary-RandR placement with screen-0 fallback,
      on-demand paint only, unmap when hidden, lazy EGL/GL init, software-GL opt-in guard,
      HUD init failure non-fatal. Tests: headless egui layout/paint logic; private-Xvfb
      script `tests/hud-xvfb.sh` (software-GL env only) verifies window properties,
      geometry, XShape emptiness, pixels, no idle redraws, hide/unmap, cleanup.
      *Verify:* `cargo test hud`; script passes on private Xvfb; no live display touched;
      retained Spleen/fountain-of-colors notices where applicable.
      **Verified 2027-01-01 (private Xvfb; tight-window fix):** `src/hud/{mod,x11,painter}.rs` + `src/gl/egl.rs` implement two click-through ARGB override-redirect windows sized tightly to their visible widgets (popup 432x44 at (744,16) for the default dock / 412x44 at (754,16) for the axis popup; pad-map card 256x210 at (1644,20) on 1920x1080 Xvfb), each created 1x1 while hidden, empty XShape input, utility/above/sticky/skip-taskbar/pager properties, XRandR primary fallback, per-window lazy EGL/GLES3 + egui 0.29 painters, on-demand paint/unmap, software-GL opt-in/rejection. Fixes the previous full-width ARGB strip whose transparent area caused picom blur/shadow across the screen. `tests/hud-xvfb.sh` passes `tests/hud_xvfb.rs`: tight geometry/position per window, hidden 1x1/unmapped, map states, empty input shape, no leftover windows; library tests include layout/model/color cases.
- [x] **R3.2** Implement quick-actions dock runtime/state/layout: map engine dock events
      to HUD visibility, selected index, equal-width items, overflow fit to monitor width,
      rounded bar/items, theme colours, text clipping, show/hide per commit/cancel/pause/
      reload; pads-driven selection updates; no fade required. Headless egui tests for
      layout, selection mapping (equal thirds/12 items), overflow shrink, geometry, and
      only-on-change repaint. Extend `tests/hud-xvfb.sh` (or `tests/dock-xvfb.sh`) with a
      trace/uinput-driven run under private Xvfb checking all three item highlights and
      hide after lift/dock commit command via fake script.
      *Verify:* tests + script pass; pixels/geometry recorded; no real commands on live
      display.
      **Verified 2026-12-31 (private Xvfb + headless):** dock model/output mapping and layout/painting implemented (equal-width items, overflow shrink, colors/rounding, label clipping, selection highlight, show/hide on open/close, axis popup shares slot). Xvfb test observes the tight 432x44 dock window at (744,16), mapped bar pixels and a pixel change after selection moves to item 2, then unmaps on DockClosed; headless model test covers open/select/commit/close and default items.
- [x] **R3.3** Implement the axis slider popup per PLAN §7.3: show the top-centre popup
      for axes with `overlay = true` on open, shared popup slot with the dock (most
      recently opened active), horizontal bar at `3*item_width + 2*item_gap` clamped to
      monitor width, `[hud]` colors/geometry, label + integer percent + accent fill from
      `value`, relative overlays track current position even without steps, hide/unmap on
      close, axes with `overlay = false` map no popup. Headless egui tests for layout,
      fill/label/percent mapping, invert/value edge cases, text clipping, overflow, and
      only-on-change repaint. Private-Xvfb checks for pixel/geometry changes as values
      move (yellow/green accent fill fraction and percent label states), hide/unmap, and
      cleanup.
      *Verify:* tests + `tests/hud-xvfb.sh` (or `tests/axis-xvfb.sh`) pass with fake-script
      axis commands; record geometry/pixel evidence.
      **Verified 2026-12-31 (private Xvfb + headless):** axis popup shows only for `overlay = true`, label + fill + integer percent, shared top-centre geometry, value updates on AxisChanged/AxisValue, unmaps on AxisClosed; non-overlay axes map no popup. Xvfb test verifies the tight 412x44 popup at (754,16) and compares 25% vs 80% pixels; layout tests cover 412 px width, narrow-screen clamp, and origin.
- [x] **R3.4** Implement pad map HUD: toggle/session state hooks (CLI/session field now,
      tray wiring in Phase 4), pad frame at width_mm:height_mm aspect (≤240 px), zones
      with labels, live contact dots for first selected device, Paused header, top-right
      placement margins, updates on frames, keeps showing contacts while paused, hidden
      by default. Headless layout tests; private-Xvfb pixel/geometry checks for zones,
      dots, pause label, hide/unmap, cleanup.
      *Verify:* tests + script pass on private Xvfb using synthetic trace/uinput contacts;
      record screenshots/statistics in ROADMAP.
      **Verified 2027-01-01 (private Xvfb + headless; owner-requested movable pad map):** pad-map model/layout/painter implemented (tight card, aspect-preserving pad area, zones, live contact dots, Paused header, no pixels outside the card). Xvfb test paints the tight 256x210 pad-map window at default top-right (1644,20), verifies its pixels, drags it with real xdotool events to (1044,320) and checks normalized release position + clamping math, full-card XShape input shape (popups remain empty/click-through), then unmaps when cleared. `tests/daemon-xvfb.sh` drags the live map, verifies canonical `[hud] pad_map_x/pad_map_y` persistence with atomic write/cleanup and that Reload preserves the map.
- [x] **R3.5** Integrate HUD with `run` (non-headless) session: X11 connection, poll
      integration, engine dock/axis events → HUD, expose/configure handling, transactional
      reload refresh/theme update, pause/reset hides top-centre popups but preserves
      pad-map visibility, HUD disabled fallback. Private-Xvfb lifecycle test covering
      start/hide/show/reload with valid+invalid config and SIGTERM cleanup.
      *Verify:* `cargo test` + private-Xvfb integration script passes; FD/window counts
      return to baseline; no leftovers.
      **Verified 2027-01-01 (private Xvfb full daemon):** `session::run_daemon` creates the HUD for non-headless runs, polls its X11 fd, forwards engine outputs, updates pad-map contacts, handles Expose/Configure/restack, disables HUD on GL failure, and keeps headless mode. `tests/daemon-xvfb.sh` ran the release daemon against private Xvfb :151 with fake XEmbed tray and real touchpad (passive/dry-run): tray Show pad map mapped `touchpad-toolkit-hud`; Configure opened the settings window; Pause/Resume logged and completed; Reload rebuilt config/HUD with pad map preserved; Quit exited 0 with no leftover HUD/config windows. HUD geometry/pixel semantics covered separately by `tests/hud-xvfb.sh`. Xvfb results are behavior evidence only, not real-GPU/performance evidence.
- [x] **R3.6** Update docs with actual HUD behavior, test commands, and measurements
      (Xvfb geometry only; no real-GPU claims).

      **Verified 2026-12-31:** PLAN §4.5/§7.1 and README usage updated for `run`/`--show-pad-map`, current development build (core + X11 HUD; tray/Configure later), HUD strip window behavior, and private-Xvfb test command; Xvfb results recorded as geometry/behavior only, not real-GPU/performance evidence.
**Exit criteria:** quick-actions dock, axis slider popup, and pad map render and behave
per PLAN on private Xvfb with synthetic contacts; hidden/unmapped HUD windows do zero
rendering while idle; all tests pass; no live display used.

---

## Phase 4 — Tray, lifecycle, efficiency, and core real-desktop QA

Goal: complete the core desktop integration (pre-GUI), prove robustness/efficiency, and
verify on the owner's real X11 desktop/touchpad. References: `PLAN.md` §4.3, §5.3, §7.5,
§8, §10.

- [x] **R4.1** Implement `src/tray.rs` + `src/tray_font.rs`: native XEmbed tray icon on
      polled x11rb connection, override-redirect popup menu with Spleen 8×16 glyphs
      (BSD-2-Clause notice retained), items Pause/Resume gestures, Reload config,
      Show/Hide pad map, Quit; MANAGER/dock/reparent handling, non-fatal absence/retries,
      no extra thread/D-Bus/GTK. Private-Xvfb fake-tray test (`tests/tray-xvfb.sh`)
      covers dock/reparent, each menu action, pause frame/overlay behavior, valid/invalid
      reload, pad-map toggle, Quit cleanup, tray owner close/reopen re-dock.
      *Verify:* `cargo test tray`; fake-tray script passes; no leftover icon/window.
      **Verified 2026-12-31 (private Xvfb + unit tests):** `src/tray.rs`/`src/tray_font.rs` (Spleen 8x16 ASCII glyphs, BSD-2-Clause notice + `assets/fonts/spleen/LICENSE.txt`) implement XEmbed tray docking via `_NET_SYSTEM_TRAY_Sn`/opcode/MANAGER and an override-redirect popup menu on its own polled x11rb connection; deterministic touchpad RGBA icon; menu labels Pause/Resume gestures, Reload config, Show/Hide pad map, Quit. Unit tests cover icon pixels and ASCII glyph coverage (`cargo test tray`: 2 pass). `tests/tray-xvfb.sh` (private Xvfb :149, fake XEmbed owner) passes `tests/tray_xvfb.rs`: icon docks/reparents, xdotool clicks produce TogglePause, TogglePause, TogglePadMap, ReloadConfig, Quit. Phase 5 later adds Configure… as the first menu item (R5.2; tray test updated and passing). **Fixed 2027-01-01 (owner report: menu appeared behind newly opened windows):** tray connection now watches root `SUBSTRUCTURE_NOTIFY | STRUCTURE_NOTIFY`; while the menu is visible, `MapNotify`/`ConfigureNotify`/`CirculateNotify` for other windows re-raise it with `StackMode::ABOVE`, and opening the menu stacks it above explicitly (own configure ignored to avoid loops). `tests/tray_xvfb.rs` maps a fresh overlapping window while the menu is open and asserts the menu stays higher in root stacking order and remains clickable. **Stacking priority fix 2027-01-01:** HUD and tray menu windows carry `_TOUCHPAD_TOOLKIT_OVERLAY`; HUD restack handling ignores app-overlay map/configure/circulate events, while tray re-raises above HUD, fixing z-fighting/flicker when the tray menu overlaps the pad map. `tests/tray_xvfb.rs` second test overlaps menu with pad map, maps a normal window, pumps both connections and asserts final order menu > pad map > normal window plus menu click action.
- [x] **R4.2** Complete lifecycle/robustness per PLAN §8: pause/resume semantics (cancel
      dock/axis, clear sequence progress, reset engines, all-up gating, pad-map live while
      paused), transactional reload (validate, pre-open new devices, swap, cancel docks/
      axes, clear sequences, preserve pause/pad-map), non-blocking action reaping,
      signal/Quit cleanup, single-instance lock fallback, device-loss cleanup/exit 1,
      bounded queues/children. Tests cover invalid reload leaving live session/state
      intact, device selection change, pause-resume with fingers still down, repeated
      reloads, SIGTERM during open dock/axis (no commit/update), partial sequence cleared
      on reload, and no orphan processes/locks.
      *Verify:* unit/integration + private-Xvfb scripts pass; repeat lifecycle matrix
      recorded.
      **Verified 2027-01-01 (private Xvfb full daemon + integration tests):** pause/resume resets engines and clears popups while pad map stays live/paused-gated; Show/Hide pad map; transactional `try_reload` re-reads config, pre-opens devices, rebuilds HUD/engines before swapping, and keeps the old session on failure; tray Quit cleanly exits. `tests/daemon-xvfb.sh` exercises Pause, Resume, Reload (HUD+settings window survive), pad map, Configure, Quit exit 0 and leftover-window checks. CLI integration test verifies default XDG config creation and clean SIGTERM shutdown (0) of the headless daemon when a readable touchpad is present (exit 1 + permission hint otherwise), and lock reuse; unit tests cover lock contention and SIGCHLD/SIGTERM self-pipe. Live invalid-reload/device-loss real-desktop QA remains in R4.5.
- [ ] **R4.3** Efficiency and allocation audit: confirm idle poll blocks without timers,
      hidden HUD does no GL/X11 paint, visible HUD paints only on changes, touch path
      reuses buffers/no per-event logging unless verbose, bounded state; add allocator/
      trace instrumentation only if useful. Measure provisional budgets on the real X11
      desktop (owner permission) with release binary: 60 s idle, active gesture/axis/HUD
      updates, stripped binary size, startup, overlay latency, and 10-minute soak;
      PSS/Private_Dirty/FDs/zombies/leftover windows; record GPU/driver/WM/compositor/
      display and raw numbers. Lock or bring budget adjustments to the owner before
      ticking.
      *Verify:* real-session numbers recorded honestly; Xvfb numbers excluded from budget
      claims; budgets met or owner-approved.
- [ ] **R4.4** Finalize README/docs for actual MVP behavior: status, requirements
      (permissions/udev/input group, compositor, xdotool/wmctrl optional), install/build,
      CLI, tray/menu, config reference/examples, replay/tracing, tests/benchmarks/QA,
      limitations (no GUI/capture/layers/Wayland, primary monitor, protocol B, passive
      pointer side effects, device loss), license/reference notes; sync PLAN/ROADMAP/
      AGENTS with implementation facts.
      *Verify:* README commands/keys checked against binary/config; links valid; docs agree.
- [ ] **R4.5** Real-desktop QA part 1 (owner permission; never alter Qtile/picom/polybar
      config): run MVP on the live session and verify PLAN §10.2 checklist items 1–10 with
      the real touchpad: default gestures, quick-actions dock, sequential and gate-anchored
      combos, axis controls/popups (bottom-edge scroll/seek, left-edge brightness,
      right-edge volume) using marker/fake scripts unless real system actions are
      explicitly authorized, overlay above normal/fullscreen windows, tray in polybar, pad
      map, pause/reload/quit cleanup. Record pass/fail/not-run with evidence; restore
      focus and close test windows. If live permission/hardware unavailable, record not
      run and leave unticked.
      *Verify:* each checklist item has evidence.
- [ ] **R4.6** Core (pre-GUI) sign-off: all Phase 1–4 checks green, core budgets measured
      and locked, real QA recorded, known gaps listed, no untracked test artifacts, docs
      consistent. Final MVP sign-off waits for Phase 5 (R5.6).
      *Verify:* evidence summary in ROADMAP; core sign-off note (no tag required).

**Exit criteria:** core X11 functionality (Phases 1–4) meets PLAN §11 apart from GUI
items; tray, HUD, config reload, lifecycle, and performance are verified; README is
user-ready for the core; Phase 5 GUI and post-MVP work remain gated.

---

## Phase 5 — Graphical configuration editor and MVP sign-off (MVP, X11, owner-priority)

Goal: add the owner-required **MVP graphical configuration editor** — a lightweight egui
settings window opened from tray **Configure…**, editing the same TOML schema, reusing
the egui/X11/EGL painter (no new GUI framework, no `eframe`/`winit`/GTK). Behavior and
controls are specified in PLAN §7.6; fountain-of-colors §6.5 is the UX reference. All
tasks unticked until the owner opens the phase.

- [ ] **R5.1** GUI plan/budget gate: confirm PLAN §7.6 details (window title/class/size,
      two-pane navigation, pad-map zone editor, all pages/controls, validation/dirty-state/
      action semantics, performance impact); confirm approved crate set (reuse `egui`
      0.29.1, no new GUI stack) and memory/binary budget with owner before locking.
      *Verify:* PLAN §7.6/§10 updated + approved; dependency list unchanged or approved.
      **Not verified (not ticked):** PLAN §7.6 already specifies the GUI behavior and the implementation reuses the approved egui 0.29.1 stack (no new crates), but the budget/version gate and owner sign-off on measured binary/memory impact have not been done.
- [x] **R5.2** Implement managed settings-window lifecycle + backend: tray Configure…
      opens/focuses one WM-managed X11 window (lazy EGL/EGL surface/context, own polled
      fd only while open, on-demand repaint, text/pointer/key input, close destroys UI
      resources while daemon/HUD keep running), cleanup on Quit/SIGTERM.
      *Verify:* headless egui tests + private-Xvfb script for open/focus/close/reopen,
      FD/GL object/window cleanup, closed UI adds no idle CPU.
      **Verified 2026-12-31 (private Xvfb):** `src/config_ui.rs` implements a normal WM-managed ARGB X11 window (`Touchpad Toolkit Settings`, class `touchpad-toolkit`, 820x640 default, 680x520 min hints) with its own polled x11rb connection/EGL/GLES3 context and direct egui 0.29 painter; `ConfigUi::tick` pumps X11 pointer/keyboard/focus/configure/expose/close events and paints on demand; `tests/config-ui-xvfb.sh` runs ignored `tests/config_ui_xvfb.rs` on private Xvfb :150 verifying geometry, title, map state, non-uniform rendered pixels, and window destruction on close. Tray Configure… action added first in the menu; `tests/tray-xvfb.sh` now verifies it. Session opens/focuses/raises one window, ticks its fd, applies returned configs transactionally, and drops it on close. **Fixed 2027-01-01 (owner report: settings window did not appear under live Qtile):** `WM_NORMAL_HINTS` was written as a truncated 6-value property; Qtile's `get_wm_normal_hints()` indexes up to `atom_list[14]`, so managing the window raised and the window never appeared. `UiWindow::open` now writes a full 18-entry ICCCM `WmSizeHints` (min 680×520) plus `_NET_WM_PID`; the private-Xvfb smoke test asserts property format/length/flags/min dimensions and PID. Live Qtile re-test pending owner session.
- [ ] **R5.3** Implement all config controls: device selection/calibration, engine
      thresholds (incl. `gate_slop_mm`), visual pad-map zone editor (drag/resize/add/delete
      rectangles with percent fields and pad-map preview), bindings table with
      gesture/zone/gate/command validation, sequences editor (ordered steps, per-step
      matcher incl. gate fields, `window_ms`, command), axes editor (zone, axis, fingers,
      hold, mode, step, invert, label, overlay, command), docks/items editor, HUD
      theme/colours, advanced raw-TOML view; same validation rules as `check`; apply
      writes/reloads transactionally via the daemon.
      *Verify:* headless control-mapping tests for every field/editor action; Xvfb
      interactive edits/apply/reload tests.
      **Implemented, verification pending (not ticked):** pages cover Device & Pad (zone preview with drag-move/resize handles, add/delete/rename with reference updates, percentage fields), Engine, Bindings, Sequences, Axes, Docks, HUD Theme (geometry, colour picker + hex), Raw TOML (load-into-draft). Headless egui click tests cover sidebar navigation for every page and editor-button actions: binding add/delete, sequence add/delete + step add/remove, axis add/delete, dock add/delete + item add/remove, zone add/delete, and valid/invalid Raw TOML load; state tests cover rename/reference updates and roundtrip validation. Fixed layout bugs found by driving clicks (dock item remove off-screen; raw editor pushing Load below viewport). Private-Xvfb `tests/config-ui-edit-xvfb.sh` now drives real xdotool interactions through `TOUCHPAD_TOOLKIT_UI_TRACE=1`: open settings from tray Configure…, navigate Bindings, click Add binding, Save & Apply (writes binding-6 and applies to session), add a dirty binding, Reload → confirm discards it, Reset defaults restores 5 bindings without writing, dirty Close → confirm closes while daemon survives, tray Quit exit 0. This surfaced and fixed a settings-window repaint bug: state mutated after a frame's widget draw (e.g. row add/delete, dialog close) stayed invisible until the next input event; `ConfigUi::tick` now draws an immediate follow-up frame after click/key input. **Visual/theme update (owner request, 2027-01-01):** complete fountain-of-colors-inspired restyle: custom Catppuccin Mocha `Style`/`Visuals` with lavender accent `#b4befe`, 184px mantle sidebar with brand + active accent pill, 22×18 content margins with page headings and rounded `#24273a` cards, uppercase section labels, custom-painted primary/secondary/ghost/danger/DangerGhost buttons, custom toggle switches, inline footer confirmation, semantic status dot/pill + message, full-width 84px sticky footer; HUD Theme gains a draggable monitor placement preview plus horizontal/vertical percent fields for `pad_map_x`/`pad_map_y`; defaults/template/tray/HUD accent switched to lavender. `tests/hud-xvfb.sh`, `tests/tray-xvfb.sh`, `tests/config-ui-xvfb.sh`, `tests/config-ui-edit-xvfb.sh`, and `tests/daemon-xvfb.sh` all pass. **Axis naming fix 2027-01-01:** GUI axis card title now shows the axis `name` (not generic `Axis N`); new axes default popup `label = name`; editing Name auto-syncs the popup label when it was empty/old name/generic `Axis N`, while custom labels are preserved (`Popup label` field); stale generic labels migrate to name on render (`sync_axis_label` unit tests + add-axis assertion). **UX/text-input/repaint update (owner requests, 2027-01-01):** defaults now include active `left-edge`/`right-edge` zones and `Brightness`/`Volume` axes (`brightnessctl`/`pactl` absolute commands) in `config.toml`/`tests/cli.rs`/README. Repaint deadlines from `viewport_output[ROOT].repaint_delay` drive a daemon poll timeout and UI-on-timeout servicing, so ComboBox popup opacity animations/cursor blink play without continuous input (Xvfb frame-count check). Contrast audit: selected zone lists, active pad-preview zones/handles, selected labels, primary/danger buttons and checks use dark `crust` text on lavender/red fills; disabled/caption text raised to subtext; luminance contrast unit tests added. New binding/sequence/axis/dock/dock-item/zone name fields request focus and select all text when added. Real text input: second `libX11` connection + `XOpenIM`/`XCreateIC` (`XIMPreeditNothing|XIMStatusNothing`) + `Xutf8LookupString`/`XFilterEvent` XIM support (mozc/fcitx/ibus) with `XLookupString` fallback; Ctrl+A/C/X/V/Z/Y shortcuts; X11 `CLIPBOARD` ownership + TARGETS/UTF8_STRING/STRING SelectionRequest responses and async SelectionNotify paste. `tests/config-ui-edit-xvfb.sh` now types into auto-selected new names, pastes from an external C clipboard owner, verifies Ctrl+A/C/C/V round-trip, checks idle animation frames, and all Xvfb suites pass (59 lib + 2 CLI + 5 integration). **Follow-up fixes (owner reports, 2027-01-01):** default Volume command switched from unavailable `pactl` to `wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%` (user has PipeWire/wpctl, no pactl); default left/right zones inset to `y 12..88%` so they no longer overlap the top-edge dock corners. Pad-editor inactive zone fill is now an opaque dark lavender (`#353958`) so overlapping zones cannot stack lighter under light labels (contrast test added). Text input routing fixed: x11rb owns key delivery again and forwards events into XIM via synthesized `XKeyEvent`/`XFilterEvent`/`Xutf8LookupString`, with `XimResult::Unavailable` falling back to the x11rb keymap/Unicode path when lookup fails or when an IME filters keys without preedit/commit feedback (tested against live-profile fcitx5+mozc under private Xvfb; typing/paste/copy all pass), clipboard shortcuts bypassing XIM. **Relative-axis fix (owner clarification, 2027-01-01):** relative axes now maintain a persistent per-axis stored value (initialized 50%, survives gestures and pause/reset, reset on reload/Apply). `AxisOpened` reports the stored level; accumulated finger movement shifts it by whole `step_pct` steps clamped 0..100%, and `AxisChanged` emits the new stored `value`/`value_pct` with `steps`/`delta_steps`/`delta_pct`; `{value_pct}` commands such as `wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%` therefore apply the accumulated level without rewriting commands. Engine tests cover stored progression across gestures and existing replay fixture passes. Remaining: headless per-field typing/drag coverage and interactive Xvfb coverage for DragValues, combo boxes, colour picker, zone drag handles, and live mozc/fcitx IME verification.
- [x] **R5.4** Implement draft/action/status UX: Apply / Save & Apply / Reload from file /
      Reset defaults / Close, optional Auto save, dirty-state guards, inline validation
      errors, transactional restart of recognition/HUD on Apply, config write-back to the
      active path (explicit or XDG).
      *Verify:* tests for state transitions, file writes, invalid inputs keeping prior
      active config, no file writes without Save/Auto save; Xvfb script passes.
      **Verified 2027-01-01 (headless egui click flows + private Xvfb smoke):** traced footer/nav/confirm widgets are driven by simulated egui pointer events through `draw_ui` in headless tests: sidebar Engine/Device navigation; dirty Reload prompt with Keep-editing preserving the draft; Confirm discarding/reloading from file; Save & Apply writing canonical TOML and emitting Apply(640ms); Apply emitting Apply(700ms) without writing (dirty vs saved still tracked); Reset prompt → confirm loading defaults without changing applied config; Auto-save toggle writing a valid 710ms draft without applying it; dirty Close prompt → confirm closing. Combined with canonical-roundtrip validation tests, invalid auto-save/blocking tests, `tests/config-ui-xvfb.sh` window render/cleanup smoke (including a HUD + settings dual-EGL teardown regression asserting the settings window still paints the central content after the HUD context is dropped), and the xdotool `tests/config-ui-edit-xvfb.sh` flow (Save & Apply, dirty Reload/confirm, Reset, dirty Close/confirm, tray Quit). `tests/daemon-xvfb.sh` also clicks Save & Apply while the pad map is live and checks the settings window still repaints on navigation. Remaining QA beyond R5.4: per-field edit coverage and real-desktop QA (tracked under R5.3/R5.5).
- [ ] **R5.7** Native MPRIS2 media-seek axes and leave behavior (owner request 2027-01-01;
      PLAN §3, §5, §6.5.3, §7.3, §10.1): add `[media] player`, `action = "media_seek"`,
      relative `seek_step_ms`, `on_leave = continue|cancel|undo`, default active
      bottom-edge one-finger `Seek` axis with popup, zbus MPRIS worker/cache, seek
      throttling/coalescing and undo, media HUD popup, settings controls, mock-MPRIS
      integration tests, documentation. Real browser/VLC/mpv QA requires owner
      permission.
      **Implemented; private verification passing, real-app QA not run (unticked):**
      `src/media.rs` pure `MediaController` (timestamped position extrapolation, player
      selection playing > recent paused, explicit bus override, track/owner identity
      cancellation, 80 ms seek coalescing with one in-flight, release final commit,
      cancel/leave-undo restore, stale-ack handling) plus one zbus 6 worker thread with
      `eventfd` wakeup into the main poll loop (no Tokio; 1 s D-Bus method timeout;
      SetPosition then Seek fallback only on explicit FDO/MethodError). Config/engine/HUD/
      settings support `action = command|media_seek`, `[media] player`, `on_leave`,
      relative `seek_step_ms` (100..=60000, default 5000), media popup title/time/timeline,
      and `AxisClosed { committed }`/`AxisLeft { undo }`; default config has active
      bottom-edge one-finger `seek` with popup and undo. Verified: 71 lib tests (engine
      media absolute/relative + leave modes, config validation/roundtrip, pure media
      controller, HUD media model/time formatting), 2 CLI + 5 integration tests, clippy/fmt
      clean, private-session-bus mock MPRIS test (`tests/media-mpris.sh`: auto selection,
      SetPosition, Seeked snapshot update, explicit SetPosition failure -> Seek fallback),
      private-Xvfb `hud-xvfb` media card geometry (412x64) and paint/update pixels, and
      all config-ui/hud/tray/daemon Xvfb suites pass. Release rebuilt: 4,916,344 B
      (previous 4,006,904 B; +909,440 B from zbus 6.12/async stack). Real Firefox/Chromium
      YouTube, VLC, and mpv+`mpv-mpris` seek QA, active-media soak, and PSS/RSS/FD
      measurements on the desktop session are **not run — requires owner live-session
      permission and real media apps**. Keep unticked until those are done.
- [ ] **R5.8** Optional X11 pointer lock (owner request 2027-01-02; PLAN §1, §4.3,
      §5, §10.1): add `[engine] lock_pointer` (schema and template default true,
      including media-seek scrubs), `Engine::wants_pointer_lock` for axes/docks/pending controls/matching
      non-tap gesture candidates, `PointerLock` XGrabPointer confine window, session
      sync/unlock on pause/reload/apply/quit, engine + private-Xvfb tests, docs/AGENTS
      exception. No EVIOCGRAB.
      **Implemented; private verification passing (unticked):** engine tests cover
      locked idle/axis pending/open, dock open, 3-finger swipe count changes,
      zone-constrained start matching, gate-anchor matching, tap-only no-lock, and
      release on lift/leave; `PointerLock` confines the cursor under private Xvfb
      (`xdotool mousemove` stays at the grabbed position, moves after release); config
      default/template/roundtrip tests; daemon/config-ui smoke pass. Default changed to
      true on 2027-01-02 so media scrubs lock the pointer without extra config. Real touchpad/pointer QA on the desktop is **not run — requires
      owner live-session permission**; keep unticked until then.
- [ ] **R5.5** GUI QA/docs/budgets: private-Xvfb full flows, binary/memory/CPU impact
      measured, PLAN/README/ROADMAP/AGENTS synced, real-desktop QA (owner permission).
      *Verify:* evidence recorded; budgets met or owner-adjusted.

- [ ] **R5.6** Final X11 MVP sign-off against PLAN §11 covering Phases 1–5: Phase 5
      closed/open footprint measured and budgets locked, real-desktop QA including the
      config window recorded, README/PLAN/ROADMAP/AGENTS synced, known gaps listed.
      *Verify:* evidence summary in ROADMAP; local sign-off note (no tag required).

**Exit criteria:** owner can configure every MVP feature visually on X11 without editing
TOML by hand, with the same validation and no hidden config; all Phase 1–5 MVP checks
pass and are signed off; Phase 6+ work remains gated.

---

## Phase 6 — Exclusive capture and pointer/window dragging (post-MVP)

Goal: support features that need the toolkit to consume touches temporarily, first "four
finger drag moves the active floating window" plus related continuous pointer/window
drag actions. Normal gestures, combo combinations, axis controls, and the dock remain
passive. Requires a capture-safety spec approved before any code.

- [ ] **R6.1** Capture-safety and continuous-gesture spec in PLAN: which modes may grab,
      when grab/un-grab happens (avoid stale desktop touch state; never mid-gesture unless
      proven safe), activation/deactivation, error/crash release guarantees, pointer
      synthesis/EMWH/_NET_WM_MOVERESIZE or XTEST approach, interaction with global
      bindings and queue, tests/QA. New crates/features (e.g., `x11rb` xtest) require
      owner approval. No coding before approval.
- [ ] **R6.2** Implement capture/mode service with guaranteed `EVIOCGRAB` release on every
      exit path, forced re-sync of desktop pointer state, and tests proving no stuck
      buttons/touches (private Xvfb/XTEST where possible; real session QA owned).
- [ ] **R6.3** Implement continuous gesture stream/actions and first targets: four-finger
      drag moves the active floating window; four-finger tap remains the existing
      toggle-floating binding; optional pointer-drag action for scripts. Add engine/event
      tests and Xvfb/XTEST tests; real-desktop QA with owner permission. Document
      limitations and capture modes.
- [ ] **R6.4** Docs/performance/regression pass: passive default unchanged, idle budgets
      met, README/PLAN/ROADMAP synced; owner sign-off.

**Exit criteria:** capture is opt-in, safe, and fully cleaned up; four-finger drag moves
a floating window on the reference desktop while ordinary mode never grabs.

---

## Phase 7 — Layers, widgets, and numpad (post-MVP, low priority for numpad/LED)

Goal: general touchpad layouts and richer pad-driven overlays. Scope is direction only;
PLAN §9 must be expanded before opening.

- [ ] **R7.1** Specify layers/modes: named layers with toggled or momentary activation,
      binding scoping, HUD overlay binding, capture policy, priority vs default bindings/
      docks, state/reset on pause/reload; arbitrary concurrent gesture groups/multi-zone
      placement chords (beyond MVP gate-anchored gestures); update PLAN/config schema.
- [ ] **R7.2** Implement layer engine + tests (activation, layer activator/held gate
      semantics distinct from MVP gesture gate anchors, scoping, overlays, cleanup) and
      config/GUI support.
- [ ] **R7.3** Add pad-driven widgets: radial menu, command grid, generic labelled grid,
      multi-zone placement chords; optional clickable spawned overlay items if specified.
- [ ] **R7.4** Built-in numpad layer: 3×4 grid mapping digits/operators/Enter etc. to
      key events/commands, overlay display, activation gesture, capture/grab as needed;
      tests and real QA. Investigate the ASUS numpad dot LED separately as a hardware
      protocol task; do not block the software layer on LED control. Printed pad overlay
      remains always visible.
- [ ] **R7.5** Docs/QA/budgets for Phase 7.

**Exit criteria:** layers and pad-driven widgets are composable through TOML (and GUI),
numpad works without vendor drivers (LED optional/separate), and MVP behavior remains
green.

---

## Phase 8 — Wayland (backburner, unopened)

Goal: later backend support only after X11 priorities are settled; requires PLAN update
and owner-approved crates.

- [ ] **R8.1** Backend/spec decision: what Wayland compositors support HUD layer-shell,
      tray (StatusNotifier vs XEmbed), settings windows, and input reading; split input
      (evdev remains) from output/tray backends. GNOME/Mutter may remain unsupported for
      overlays.
- [ ] **R8.2** Implement isolated Wayland output/tray/window backends without regressing
      X11; tests on a real wlroots session only when available.
- [ ] **R8.3** QA/docs/budgets; record unsupported compositors honestly.

---

## Post-MVP backlog (unscheduled)

Polygon/circular zones; per-application/active-window conditions; multiple profiles;
HUD monitor selection; richer labels/fonts/icons; built-in Qtile/EWMH workspace helpers;
packaging (NixOS module, udev rule, systemd user unit, autostart); app packaging; user
documentation site/recipes; automated install script. None may be started without a PLAN
update and owner go-ahead.

---

## Change log

| Date | Change |
|---|---|
| 2026-12-31 | Fresh repository baseline: locked the program spec (libinput-gestures parity + zones + sequential/gate-anchored combinations + inline absolute/relative axes + adjustment popup + quick-actions dock + pad map + XEmbed tray), added tracked `config.toml` and the pinned Nix dev shell, and verified Phase 0 (R0.1–R0.2). History starts here. |
| 2026-12-31 | Owner decision: the graphical configuration editor (tray Configure…) is required in the MVP; moved Phase 5 into the MVP scope, added PLAN §7.6 and R5.6 final sign-off, updated Phase 4 to core pre-GUI sign-off. Removed `rust-toolchain.toml` (Nix flake is the single toolchain source); README rewritten as user-facing docs with architecture diagram. Phase 1 (R1.1–R1.8) implemented and verified. |
| 2026-12-31 | Phase 2 implemented and verified: evdev input adapter/list/selection, shell action executor/placeholders, replay engine+fixtures, headless daemon with poll loop/lock/signal self-pipe; CLI `list`/`replay`/`run --headless` live. Virtual-uinput/live-touchpad daemon smoke not run in this environment; real hardware QA deferred to Phase 4. |
| 2026-12-31 | Phase 3 HUD implemented: egui 0.29/X11/EGL GLES3 click-through ARGB HUD strip, quick-actions dock, optional axis slider popup, pad map, session integration + `--show-pad-map`, private-Xvfb `tests/hud-xvfb.sh` passing. R3.1–R3.4/R3.6 ticked; R3.5 session-level Xvfb lifecycle verification left open (no readable touchpad); Phases 4–5 remain gated. |
| 2026-12-31 | Phase 4 started: XEmbed tray + popup menu implemented and verified on private Xvfb (`tests/tray-xvfb.sh`), R4.1 ticked. Session pause/reload/pad-map tray action wiring and transactional reload implemented (R4.2 pending end-to-end Xvfb lifecycle verification). R3.5/R4.2 and R4.3–R4.6 remain open due to no readable touchpad/live-desktop access in this environment. Phase 5 not opened. |
| 2026-12-31 | Phase 5 settings window implemented: `src/config_ui.rs` managed X11/EGL egui window with all config pages, pad-map zone drag/resize preview, raw TOML load, canonical serialization, draft/apply/save/reload/reset/auto-save/dirty-confirm logic; tray Configure… added; session opens/focuses/applies/closes it. Private-Xvfb `tests/config-ui-xvfb.sh` passes window/render/cleanup smoke; unit tests cover state logic; R5.2 ticked, R5.1/R5.3–R5.6 remain open (interactive/budget/real QA). |
| 2027-01-01 | Full-daemon private-Xvfb lifecycle test added (`tests/daemon-xvfb.sh`): HUD+tray+settings window+real touchpad read passively; Show pad map, Configure, Pause/Resume, Reload with windows preserved, tray Quit exit 0 and cleanup all pass. R3.5 and R4.2 ticked. GUI gaps reduced: zone rename with reference updates, colour picker, Save/Apply/Auto-save/Reset unit tests. CLI default-XDG test made environment-safe (spawns dry-run, clean SIGTERM or permission failure). R5.3/R5.4 interactive Xvfb edit tests, R5.1/R5.5/R5.6, and R4.3–R4.6 real budgets/QA remain open. |
| 2027-01-01 | Bug fix (owner report): pad map spawned a full-width transparent ARGB strip that picom blurred/shadowed across the screen. HUD now uses two tight windows: top-centre popup exactly dock/axis size and top-right pad-map card exactly card size, both created 1x1 while hidden; session polls both X fds. PLAN §7.1 updated before implementation; hud layout/Xvfb tests updated to assert tight geometry ((744,16,432,44), (754,16,412,44), (1644,20,256,210)). |
| 2027-01-01 | R5.4 ticked: headless egui click-flow test drives sidebar navigation, dirty Reload/Keep-editing/Confirm reload, Save & Apply file write + action, Apply without write, Reset confirm, Auto-save write-without-apply, and dirty Close confirm. Widget tracing is test-only. R5.3 per-control edit tests, R5.1/R5.5/R5.6, and R4.3–R4.6 real budgets/QA remain open. |
| 2027-01-01 | R5.3 progress (still open): headless click test covers every page's editor buttons (bindings/sequences+steps/axes/docks+items/zones add-delete, Raw TOML valid/invalid load); fixed off-screen dock item remove button and raw editor height. Per-field typing/drag and xdotool interactive Xvfb edit-flow tests remain. |
| 2027-01-01 | Added opt-in `TOUCHPAD_TOOLKIT_UI_TRACE=1` rect logging and `tests/config-ui-edit-xvfb.sh` (private Xvfb, real xdotool): settings opened from tray Configure…, Bindings add, Save & Apply write+session apply, dirty Reload confirm discard, Reset defaults without file write, dirty Close confirm, daemon survives, tray Quit exit 0. Fixed settings-window post-mutation repaint bug (buttons/dialogs mutated state during draw but had no follow-up frame; now click/key input draws an immediate follow-up frame). PLAN §7.6/§10.1 updated; R5.3 remains open for per-field typing/drag and zone-drag coverage. |
| 2027-01-01 | Fix (owner report): settings window never spawned under Qtile. Root cause was truncated 6-entry `WM_NORMAL_HINTS`; Qtile parses up to entry 14 and fails window setup. Now uses full 18-entry `WmSizeHints` (min 680×520) and `_NET_WM_PID`; Xvfb smoke test asserts the property shape and PID. PLAN §7.6/§10.1 updated; live Qtile confirmation still needs owner re-run. |
| 2027-01-01 | Owner requests: settings UI redesign inspired by fountain-of-colors (Catppuccin Mocha + lavender accent), and movable pad map. Settings window restyled with custom palette/style, sidebar pills, cards, custom buttons/toggles, inline footer confirmation, semantic status; palette/style assertion added. HUD/tray/config defaults switched to lavender `#b4befe`. Added `[hud] pad_map_x/pad_map_y` (0..=1 defaults 1,0), draggable pad-map XShape input card with drag/clamping/normalization, atomic config persistence on release, and Theme-page draggable placement preview + percent fields. Xvfb & daemon tests updated (drag geometry, normalized position, persistence); 56 lib + 2 CLI + 5 integration tests and all Xvfb suites pass. Existing user configs keep their accent until changed/Reset defaults. |
| 2027-01-01 | Fix (owner report): Save & Apply froze the settings GUI. HUD and settings window share the EGL display but own separate contexts; destroying the old HUD's GL objects while the settings context was current deleted the settings window's program/VAO/buffers/textures (GL names are per-context). Both `HudGl::drop` and `ConfigUi::drop` now bind their own EGL context before destroying GL objects. Added private-Xvfb regression: HUD pad map live + settings open -> drop HUD -> click Engine -> assert central content repaints non-blank; daemon-xvfb Save & Apply while pad map visible + xwd pixel-change check. 56 lib tests + all Xvfb suites pass (release rebuilt). |
| 2027-01-01 | Fix (owner report): tray popup menu could appear behind newly opened windows. Root watcher now includes SubstructureNotify; while visible, map/configure/circulate events for other windows re-raise the override-redirect menu above them (plus explicit ABOVE on open). `tests/tray_xvfb.rs` maps an overlapping window and asserts menu stacking + click action. PLAN §7.5/§10.1 updated; all tests/Xvfb suites pass; release rebuilt. |
| 2027-01-01 | Fixes (owner reports): (1) GUI axis card title now reflects axis `name`; popup label auto-syncs from name (new axes label=name; stale generic `Axis N`/old-name/empty labels follow name; custom labels preserved, field renamed Popup label). (2) Tray menu/pad-map z-fighting fixed with `_TOUCHPAD_TOOLKIT_OVERLAY` property: HUD ignores app-overlay restack events, tray menu remains topmost above HUD (priority menu > pad map > normal windows), verified by new overlapping tray/HUD/overlay stacking test. PLAN §7.5/§7.6 updated; README already documents `pactl set-sink-volume @DEFAULT_SINK@ {value_pct}%`. |
| 2027-01-01 | Owner requests: default active left/right side bars for brightness/volume; fix GUI list animations stalling without input; contrast audit; select-all new item names; real text input fields (paste/clipboard history/IME mozc). Implemented repaint-deadline polling, Catppuccin contrast fixes/unit tests, focus+select-all on add, X11 CLIPBOARD copy/cut/paste + Ctrl shortcuts, libX11 XIM/UTF-8 keyboard bridge (`src/xim.rs`, owner-approved libX11 dependency), default zones/axes + README/config samples. Verified with external clipboard owner C helper, typed/copy-pasted settings flow, idle animation frame check, contrast/keysym tests; all Xvfb suites pass (release 3,994,616 B linked libX11). Live mozc/fcitx XIM confirmation still pending owner session. |
| 2027-01-01 | Owner follow-ups: default Volume uses `wpctl` (not `pactl`, which is absent on this PipeWire system); side-edge default zones inset away from top/bottom corners (`y=12..88%`); opaque dark inactive pad-editor zone fill eliminates white-on-light overlap contrast; input restored by keeping key events on x11rb and forwarding them to XIM with fallback when lookup is unavailable (clipboard shortcuts bypass XIM). All tests/Xvfb suites pass; release rebuilt. |
| 2027-01-01 | Verified full config-ui-edit flow with a private Xvfb fcitx5+mozc XIM server: XIM callbacks path kept but exercising the no-feedback fallback, full typing/paste/copy flow passes. Contrast uses opaque dark inactive zone fill; default wpctl/inset zones committed. |
| 2027-01-01 | Fix (owner report): relative axis mode appeared broken with default absolute commands. Auto-rewrite default brightness/volume commands when mode=relative (wpctl suffix-sign shell snippet / brightnessctl delta), show warning if relative command lacks delta/steps placeholders, document relative wpctl syntax; replay dry-run verifies command rendering. PLAN/README updated; 60 lib tests + all Xvfb suites pass. |
| 2027-01-01 | Owner clarification/fixes: relative axis mode is stateful per-axis (stored value starts 50%, persists across gestures/pause/reset, updated by accumulated steps; AxisOpened/AxisChanged report stored level so existing `{value_pct}` commands work); removed command rewriting/warning. Text input: real Xlib key-event path with XIM callbacks style, `XFilterEvent(None)` required for Xlib re-injection, original modifier-state memory, callbacks preedit support; verified fcitx5+mozc inactive typing/paste/copy and active Mozc commit (typed `a` + space committed Japanese `あ` into a binding field under private Xvfb). 59 lib tests + all Xvfb suites pass; release rebuilt. |
| 2027-01-01 | Owner request: add native media seeking on a bottom-aligned edge. Spec updated (PLAN §1/§3/§4/§5/§6.5.3/§7.3/§10.1): MPRIS2 backend via zbus 6 plain-Rust worker, per-axis `action = command|media_seek`, absolute/relative timeline scrub, optional media popup, `[media] player = auto|exact bus`, `on_leave = continue|cancel|undo`, one-finger default bottom-edge seek axis enabled in the default config. Added R5.7 for implementation/verification. |
| 2027-01-01 | Implemented R5.7 media seek (private verification): zbus 6 MPRIS worker + pure controller, media-seek axis action with absolute/relative timeline and undo/cancel on leaving the zone, one-finger default bottom-edge Seek axis with media popup, `[media] player` setting, GUI controls, mock private-bus MPRIS and HUD Xvfb tests, README updates. Release 4,916,344 B. Real browser/VLC/mpv QA and desktop budgets remain not run (owner permission); R5.7 unticked. |
| 2027-01-01 | Owner decision: stop self-rounding HUD outer window corners. Dock, axis/media popups, and pad-map card now paint square opaque full-bleed backgrounds/borders and let the compositor round the outer windows; `corner_radius` remains for inner controls. Updated PLAN §2.4/§7, README, config comment, and added HUD Xvfb regression asserting the outer corner pixel is painted. |
| 2027-01-01 | Fix HUD axis popup contrast (owner report): brightness/volume/axis slider text no longer draws light text over the lavender accent fill. The label and percentage now sit in a text row on the dark popup background above a separate inner track/fill; axis_metrics grows height if needed for larger fonts/padding. Media popup already kept text above its track. Updated PLAN §7.3; HUD tests pass. |
| 2027-01-02 | Owner correction: restore the single clean HUD axis bar (label/percentage inside the track, original item_height) and fix contrast by drawing the text per region—dark accent_text over the lavender fill, light text over the unfilled surface—rather than separating text into a row. Updated PLAN §7.3; HUD tests pass. |
| 2027-01-02 | Added optional `engine.lock_pointer` pointer lock (owner request): engine reports when an axis/dock/pending control or matching non-tap gesture candidate needs the pointer locked; session confines the X11 pointer with `XGrabPointer` to a 1x1 window (no EVIOCGRAB) and releases on lift/cancel/pause/reload/quit. Default schema false, tracked template true; private-Xvfb pointer confinement test and engine tests pass. AGENTS/PLAN/README updated; R5.8 unticked for real-session QA. |
| 2027-01-02 | Owner follow-up: `engine.lock_pointer` now defaults to true for all configs including media-seek scrub axes (set `false` to disable). Updated PLAN/README/tests; media scrub locks pointer by default. |
| 2027-01-02 | Owner request: make all toolkit UI square. Removed all egui/Frame/custom-painter rounding from settings UI (square cards, buttons, nav, toggles with square knob, zone/pad previews, swatches, status dot), all HUD inner elements (dock items, axis/media tracks/fills, pad map regions), and squared the tray icon glyph. `corner_radius` default set 0 and now legacy/ignored (hidden from Theme page); HUD outer window remains full-bleed and only compositor may round it. Style test asserts all egui roundings are zero; all tests/Xvfb suites pass. |
| 2027-01-02 | Owner request: align settings parameters and make nav accent bar full height. Adopted a consistent single-column form grid (170px left labels, 170+8px control axis, limited widths 280/320 text, 180 combo, 140 numeric, 90 short) across Device, Engine, Bindings, Sequences, Axes, Docks, HUD Theme; collection cards and nested step/item cards use the same rows with header title/delete rows; helper text sits in the control column; added missing Lock pointer control; selected nav accent bar now spans full 34px row height. Verified with screenshots on private Xvfb and full test/Xvfb suites. |
| 2027-01-02 | Fix media seek popup title/time overlap (owner report): measure the right-aligned time galley first and single-line ellipsize the title into the remaining width with a 10px gap. Updated PLAN §7.3; HUD tests pass. |
| 2027-01-02 | Owner requests: compact two-kind settings layout and dark selected text. Reduced margins/card padding/row gaps/footer height (min width 800×520, footer 70px), gave text fields/combos/numbers/buttons one 30px height and dark-on-lavender selected glyphs via a selection-aware egui layouter (highlight stays lavender); text fields stretched to card right edge, fixed 124px controls including buttons right-aligned, commands became auto-growing monospace multiline areas, Raw TOML taller. Updated PLAN/README and added height/width equality test; screenshots and all tests/Xvfb suites pass. |
| 2027-01-02 | Owner follow-up: further density/categorization and combo/footer polish. Paired related short controls in two-column groups across Engine/Theme/Axes/Bindings/Docks to cut empty middle space; added category headings inside collection cards; replaced egui ComboBox triggers with fixed square custom combos whose selected text is horizontally+vertically centered and ellipsized (no box growth); single-row 48px footer with 9px padding showing status left and five fixed buttons right; moved Auto save above Raw TOML in sidebar. Updated PLAN/README; height/width tests, screenshots, and all suites pass. |
