//! Phase 2 headless daemon: poll loop, signal self-pipe, single-instance lock, devices.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::RawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Instant;

use crate::actions::{Executor, commands_for_output};
use crate::config::{AxisAction, Config, load_config};
use crate::config_ui::{ConfigUi, UiAction};
use crate::engine::{Contact, Engine, Output};
use crate::hud::{Hud, PadMapData};
use crate::input;
use crate::input::OpenTouchpad;
use crate::media::{MediaController, MediaService};
use crate::pointer::PointerLock;
use crate::tray::{Tray, TrayAction};

static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);
static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn signal_handler(sig: libc::c_int) {
    if sig == libc::SIGINT || sig == libc::SIGTERM {
        SHUTDOWN.store(true, Ordering::SeqCst);
    }
    let fd = SIGNAL_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = sig as u8;
        unsafe {
            libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
        }
    }
}

struct SignalPipe {
    read_fd: RawFd,
    write_fd: RawFd,
}

impl SignalPipe {
    fn install() -> Result<Self, String> {
        let mut fds = [0 as libc::c_int; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
            return Err(format!(
                "cannot create signal pipe: {}",
                io::Error::last_os_error()
            ));
        }
        SHUTDOWN.store(false, Ordering::SeqCst);
        SIGNAL_WRITE_FD.store(fds[1], Ordering::SeqCst);
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = signal_handler as *const () as usize;
            libc::sigemptyset(&mut sa.sa_mask);
            sa.sa_flags = 0;
            for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGCHLD] {
                if libc::sigaction(sig, &sa, std::ptr::null_mut()) != 0 {
                    libc::close(fds[0]);
                    libc::close(fds[1]);
                    SIGNAL_WRITE_FD.store(-1, Ordering::SeqCst);
                    return Err(format!(
                        "cannot install signal handler: {}",
                        io::Error::last_os_error()
                    ));
                }
            }
        }
        Ok(Self {
            read_fd: fds[0],
            write_fd: fds[1],
        })
    }

    fn drain(&self) -> Vec<u8> {
        let mut buf = [0u8; 64];
        let mut out = Vec::new();
        loop {
            let n = unsafe {
                libc::read(
                    self.read_fd,
                    buf.as_mut_ptr() as *mut libc::c_void,
                    buf.len(),
                )
            };
            if n > 0 {
                out.extend_from_slice(&buf[..n as usize]);
            } else {
                break;
            }
        }
        out
    }
}

impl Drop for SignalPipe {
    fn drop(&mut self) {
        SIGNAL_WRITE_FD.store(-1, Ordering::SeqCst);
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            libc::signal(libc::SIGCHLD, libc::SIG_DFL);
            libc::close(self.read_fd);
            libc::close(self.write_fd);
        }
    }
}

/// Advisory single-instance lock; released automatically when the File is dropped/closed.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

fn lock_file_at(path: &Path) -> Result<InstanceLock, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| format!("cannot open lock file {}: {e}", path.display()))?;
    let rc = unsafe {
        libc::flock(
            std::os::fd::AsRawFd::as_raw_fd(&file),
            libc::LOCK_EX | libc::LOCK_NB,
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::WouldBlock || err.raw_os_error() == Some(libc::EWOULDBLOCK)
        {
            return Err("another touchpad-toolkit instance is already running".into());
        }
        return Err(format!("cannot lock {}: {err}", path.display()));
    }
    Ok(InstanceLock { _file: file })
}

/// Acquire the daemon instance lock in `$XDG_RUNTIME_DIR` (fallback: temp dir).
pub fn acquire_instance_lock() -> Result<InstanceLock, String> {
    if let Ok(rt) = std::env::var("XDG_RUNTIME_DIR")
        && !rt.is_empty()
        && Path::new(&rt).is_dir()
        && let Ok(lock) = lock_file_at(&Path::new(&rt).join("touchpad-toolkit.lock"))
    {
        return Ok(lock);
    }
    let path = std::env::temp_dir().join(format!("touchpad-toolkit-{}.lock", unsafe {
        libc::getuid()
    }));
    lock_file_at(&path)
}

fn now_ms(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

fn dispatch_outputs(outputs: Vec<Output>, config: &Config, executor: &mut Executor, verbose: bool) {
    for out in &outputs {
        if verbose {
            match out {
                Output::BindingFired { binding, .. } => eprintln!(
                    "touchpad-toolkit: binding {} fired",
                    config.bindings[*binding].name
                ),
                Output::SequenceFired { sequence, .. } => eprintln!(
                    "touchpad-toolkit: sequence {} fired",
                    config.sequences[*sequence].name
                ),
                Output::DockOpened { dock, .. } => {
                    eprintln!("touchpad-toolkit: dock {} opened", config.docks[*dock].name)
                }
                Output::DockSelectionChanged { dock, item } => eprintln!(
                    "touchpad-toolkit: dock {} selection {item}",
                    config.docks[*dock].name
                ),
                Output::DockCommitted { dock, item } => {
                    eprintln!(
                        "touchpad-toolkit: dock {} committed item {item}",
                        config.docks[*dock].name
                    )
                }
                Output::DockClosed { dock, committed } => eprintln!(
                    "touchpad-toolkit: dock {} closed (committed={committed})",
                    config.docks[*dock].name
                ),
                Output::AxisOpened {
                    axis, value_pct, ..
                } => eprintln!(
                    "touchpad-toolkit: axis {} opened at {value_pct:.2}%",
                    config.axes[*axis].name
                ),
                Output::AxisChanged { axis, update } => eprintln!(
                    "touchpad-toolkit: axis {} update value={:.2}% steps={} delta_steps={} delta={:.2}%",
                    config.axes[*axis].name,
                    update.value_pct,
                    update.steps,
                    update.delta_steps,
                    update.delta_pct
                ),
                Output::AxisClosed { axis, committed } => eprintln!(
                    "touchpad-toolkit: axis {} closed (committed={})",
                    config.axes[*axis].name, committed
                ),
                Output::AxisLeft { axis, undo } => eprintln!(
                    "touchpad-toolkit: axis {} left zone (undo={})",
                    config.axes[*axis].name, undo
                ),
            }
        }
        for cmd in commands_for_output(out, config) {
            if let Err(e) = executor.dispatch(&cmd) {
                eprintln!("touchpad-toolkit: cannot spawn command: {e}");
            }
        }
    }
}

struct DeviceRuntime {
    open: OpenTouchpad,
    engine: Engine,
    contacts: Vec<Contact>,
}

fn apply_hud_outputs(hud: &mut Option<Hud>, outs: &[Output], config: &Config) {
    if let Some(h) = hud.as_mut() {
        h.apply_outputs(outs, config);
    }
}

struct MediaRuntime {
    service: MediaService,
    controller: MediaController,
}

fn has_media_axes(config: &Config) -> bool {
    config
        .axes
        .iter()
        .any(|a| a.action == AxisAction::MediaSeek)
}

fn start_media(config: &Config, dry_run: bool, verbose: bool) -> Option<MediaRuntime> {
    if dry_run || !has_media_axes(config) {
        return None;
    }
    match MediaService::start(config.media.player.clone()) {
        Ok(service) => {
            if verbose {
                eprintln!(
                    "touchpad-toolkit: media backend started (player={})",
                    config.media.player
                );
            }
            Some(MediaRuntime {
                service,
                controller: MediaController::new(),
            })
        }
        Err(e) => {
            eprintln!("touchpad-toolkit: media backend unavailable: {e}");
            None
        }
    }
}

fn flush_media_commands(media: &mut Option<MediaRuntime>, now: u64, verbose: bool) -> bool {
    let Some(m) = media.as_mut() else {
        return false;
    };
    let mut sent = false;
    while let Some(cmd) = m.controller.advance(now) {
        if verbose {
            eprintln!(
                "touchpad-toolkit: media seek {} target={} us (fallback offset {} us)",
                cmd.bus_name, cmd.target_us, cmd.fallback_offset_us
            );
        }
        if m.service.send_seek(cmd) {
            sent = true;
        }
    }
    sent
}

fn sync_media_popup(media: &mut Option<MediaRuntime>, hud: &mut Option<Hud>) {
    let popup = media.as_ref().and_then(|m| m.controller.popup());
    if let Some(h) = hud.as_mut() {
        h.set_media_popup(popup);
    }
}

/// Feed media events/timers and route engine axis outputs to the media controller.
fn pump_media(media: &mut Option<MediaRuntime>, hud: &mut Option<Hud>, now: u64, verbose: bool) {
    let events = match media.as_mut() {
        Some(m) => m.service.poll_events(),
        None => return,
    };
    if let Some(m) = media.as_mut() {
        for event in events {
            match event {
                crate::media::MediaEvent::Player(snapshot) => {
                    m.controller.on_player(snapshot, now);
                }
                crate::media::MediaEvent::SeekDone { command_id, ok } => {
                    if verbose && !ok {
                        eprintln!("touchpad-toolkit: media seek {command_id} failed");
                    }
                    m.controller.on_seek_done(command_id, ok, now);
                }
            }
        }
    }
    flush_media_commands(media, now, verbose);
    sync_media_popup(media, hud);
}

fn handle_outputs(
    outs: Vec<Output>,
    config: &Config,
    hud: &mut Option<Hud>,
    media: &mut Option<MediaRuntime>,
    executor: &mut Executor,
    verbose: bool,
    now: u64,
) {
    if let Some(m) = media.as_mut() {
        for out in &outs {
            match out {
                Output::AxisOpened { axis, overlay, .. } => {
                    if let Some(a) = config.axes.get(*axis)
                        && a.action == AxisAction::MediaSeek
                    {
                        m.controller.open(
                            *axis,
                            *overlay,
                            a.mode,
                            a.seek_step_ms.unwrap_or(5000),
                            &a.label,
                            now,
                        );
                    }
                }
                Output::AxisChanged { axis, update } => {
                    if let Some(a) = config.axes.get(*axis)
                        && a.action == AxisAction::MediaSeek
                    {
                        m.controller.on_axis_update(a.mode, update, now);
                    }
                }
                Output::AxisClosed { axis, committed } => {
                    if let Some(a) = config.axes.get(*axis)
                        && a.action == AxisAction::MediaSeek
                    {
                        m.controller.on_close(*committed, now);
                    }
                }
                Output::AxisLeft { axis, undo } => {
                    if let Some(a) = config.axes.get(*axis)
                        && a.action == AxisAction::MediaSeek
                    {
                        m.controller.on_leave(*undo, now);
                    }
                }
                _ => {}
            }
        }
    }
    flush_media_commands(media, now, verbose);
    apply_hud_outputs(hud, &outs, config);
    sync_media_popup(media, hud);
    dispatch_outputs(outs, config, executor, verbose);
}

fn reconfigure_media(
    media: &mut Option<MediaRuntime>,
    config: &Config,
    dry_run: bool,
    verbose: bool,
) {
    if let Some(mut old) = media.take() {
        old.controller.cancel_scrub();
        old.service.shutdown();
    }
    *media = start_media(config, dry_run, verbose);
}

fn init_pointer_lock(
    pointer_lock: &mut Option<PointerLock>,
    config: &Config,
    headless: bool,
    verbose: bool,
) {
    if headless || !config.engine.lock_pointer {
        if let Some(mut old) = pointer_lock.take() {
            old.set_locked(false, verbose);
        }
        return;
    }
    if pointer_lock.is_none() {
        match PointerLock::new() {
            Ok(lock) => {
                if verbose {
                    eprintln!("touchpad-toolkit: pointer lock ready");
                }
                *pointer_lock = Some(lock);
            }
            Err(e) => eprintln!("touchpad-toolkit: pointer lock unavailable: {e}"),
        }
    }
}

fn sync_pointer_lock(
    pointer_lock: &mut Option<PointerLock>,
    runtimes: &[DeviceRuntime],
    config: &Config,
    paused: bool,
    verbose: bool,
) {
    let want = !paused
        && config.engine.lock_pointer
        && runtimes.iter().any(|rt| rt.engine.wants_pointer_lock());
    if let Some(lock) = pointer_lock.as_mut() {
        lock.set_locked(want, verbose);
    }
}

fn pad_map_data(runtimes: &[DeviceRuntime], config: &Config, paused: bool) -> Option<PadMapData> {
    let rt = runtimes.first()?;
    Some(PadMapData {
        device: rt.open.name.clone(),
        width_mm: rt.open.geometry().width_mm,
        height_mm: rt.open.geometry().height_mm,
        zones: config.zones.clone(),
        contacts: rt.contacts.iter().map(|c| (c.x, c.y)).collect(),
        paused,
    })
}

fn persist_pad_map_position(config_path: &Path, config: &Config) {
    let Ok(text) = config.to_toml_string() else {
        eprintln!("touchpad-toolkit: cannot serialize pad map position");
        return;
    };
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");
    let tmp = config_path.with_file_name(format!(".{file_name}.tmp"));
    if let Err(e) = fs::write(&tmp, text).and_then(|()| fs::rename(&tmp, config_path)) {
        let _ = fs::remove_file(&tmp);
        eprintln!("touchpad-toolkit: cannot save pad map position: {e}");
    } else {
        eprintln!("touchpad-toolkit: pad map position saved");
    }
}

fn sync_hud(
    hud: &mut Option<Hud>,
    runtimes: &[DeviceRuntime],
    config: &mut Config,
    config_path: &Path,
    show_pad_map: bool,
    paused: bool,
) {
    let mut disable = None;
    if let Some(h) = hud.as_mut() {
        h.set_pad_map(if show_pad_map {
            pad_map_data(runtimes, config, paused)
        } else {
            None
        });
        h.process_events();
        match h.sync() {
            Ok(()) => {
                if let Some((nx, ny)) = h.take_map_settled() {
                    config.hud.pad_map_x = nx;
                    config.hud.pad_map_y = ny;
                    persist_pad_map_position(config_path, config);
                }
            }
            Err(e) => disable = Some(e),
        }
    }
    if let Some(e) = disable {
        eprintln!("touchpad-toolkit: HUD disabled: {e}");
        *hud = None;
    }
}

fn build_runtimes(devices: Vec<OpenTouchpad>, config: &Config) -> Vec<DeviceRuntime> {
    devices
        .into_iter()
        .map(|open| {
            let engine = Engine::new(
                config.clone(),
                open.geometry().width_mm,
                open.geometry().height_mm,
            );
            DeviceRuntime {
                open,
                engine,
                contacts: Vec::new(),
            }
        })
        .collect()
}

fn reset_engines(runtimes: &mut [DeviceRuntime]) {
    for rt in runtimes {
        let _ = rt.engine.reset();
    }
}

/// Transactionally install an already validated config: open new devices and build the
/// new HUD before swapping; any failure leaves the running session untouched.
fn apply_config(
    new_cfg: Config,
    config: &mut Config,
    runtimes: &mut Vec<DeviceRuntime>,
    hud: &mut Option<Hud>,
    headless: bool,
    paused: bool,
    show_pad_map: bool,
) -> Result<(), String> {
    let devices = input::select_and_open(&new_cfg.device)?;
    let mut new_rts = build_runtimes(devices, &new_cfg);
    if paused {
        reset_engines(&mut new_rts);
    }
    let new_hud = if headless {
        None
    } else {
        let mut h = Hud::new(new_cfg.hud.clone())?;
        if show_pad_map {
            h.set_pad_map(pad_map_data(&new_rts, &new_cfg, paused));
        }
        Some(h)
    };
    *config = new_cfg;
    *runtimes = new_rts;
    *hud = new_hud;
    Ok(())
}

/// Transactionally reload from disk: validate, open new devices, build new HUD, then swap.
fn try_reload(
    config_path: &Path,
    config: &mut Config,
    runtimes: &mut Vec<DeviceRuntime>,
    hud: &mut Option<Hud>,
    headless: bool,
    paused: bool,
    show_pad_map: bool,
) -> Result<(), String> {
    let new_cfg = load_config(config_path).map_err(|e| e.to_string())?;
    apply_config(
        new_cfg,
        config,
        runtimes,
        hud,
        headless,
        paused,
        show_pad_map,
    )
}

/// Run the daemon (headless or with X11 HUD/tray) until SIGINT/SIGTERM, tray Quit,
/// device loss, or an error. Headless needs no X11/tray. For non-headless, failure to
/// create the HUD is a startup error; tray absence is non-fatal and retried on tray
/// manager announcements. A failure while initializing/painting GL disables the HUD with
/// a warning and keeps gestures/actions running.
pub fn run_daemon(
    config_path: &Path,
    initial_config: &Config,
    dry_run: bool,
    verbose: bool,
    headless: bool,
    mut show_pad_map: bool,
) -> Result<(), String> {
    let _lock = acquire_instance_lock()?;
    let mut config = initial_config.clone();
    let config_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut executor = Executor::new(config_dir, dry_run, verbose);
    let mut media = start_media(&config, dry_run, verbose);
    let mut runtimes = build_runtimes(input::select_and_open(&config.device)?, &config);
    let mut pointer_lock: Option<PointerLock> = None;
    init_pointer_lock(&mut pointer_lock, &config, headless, verbose);
    let mut paused = false;
    let mut hud: Option<Hud> = if headless {
        None
    } else {
        let mut h = Hud::new(config.hud.clone())?;
        if show_pad_map {
            h.set_pad_map(pad_map_data(&runtimes, &config, paused));
        }
        Some(h)
    };
    let mut tray: Option<Tray> = if headless {
        None
    } else {
        match Tray::new() {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("touchpad-toolkit: tray unavailable (continuing without icon): {e}");
                None
            }
        }
    };
    let mut config_ui: Option<ConfigUi> = None;
    let signals = SignalPipe::install()?;
    let start = Instant::now();
    eprintln!(
        "touchpad-toolkit: running {}{} with {} device(s){}",
        if headless { "headless" } else { "with X11 HUD" },
        if !headless && show_pad_map {
            " (pad map shown)"
        } else {
            ""
        },
        runtimes.len(),
        if dry_run { " (dry-run)" } else { "" }
    );

    loop {
        let now = now_ms(start);
        if !paused {
            for rt in &mut runtimes {
                let outs = rt.engine.advance(now);
                handle_outputs(
                    outs,
                    &config,
                    &mut hud,
                    &mut media,
                    &mut executor,
                    verbose,
                    now,
                );
            }
        }
        sync_pointer_lock(&mut pointer_lock, &runtimes, &config, paused, verbose);
        sync_hud(
            &mut hud,
            &runtimes,
            &mut config,
            config_path,
            show_pad_map,
            paused,
        );
        if let Some(t) = tray.as_mut() {
            t.set_state(paused, show_pad_map);
        }
        let next_deadline = if paused {
            None
        } else {
            runtimes
                .iter()
                .filter_map(|r| r.engine.next_deadline_ms())
                .min()
        };
        let engine_timeout = match next_deadline {
            Some(deadline) if deadline <= now => Some(0),
            Some(deadline) => Some((deadline - now).min(i32::MAX as u64) as i32),
            None => None,
        };
        let media_timeout = media.as_ref().and_then(|m| {
            m.controller.next_deadline_ms().map(|deadline| {
                if deadline <= now {
                    0
                } else {
                    (deadline - now).min(i32::MAX as u64) as i32
                }
            })
        });
        let ui_timeout = config_ui
            .as_ref()
            .and_then(|ui| ui.next_repaint_deadline())
            .map(|deadline| {
                let now_instant = Instant::now();
                if deadline <= now_instant {
                    0
                } else {
                    deadline
                        .saturating_duration_since(now_instant)
                        .as_millis()
                        .min(i32::MAX as u128) as i32
                }
            });
        let mut timeout: Option<i32> = match (engine_timeout, ui_timeout) {
            (Some(engine), Some(ui)) => Some(engine.min(ui)),
            (Some(engine), None) => Some(engine),
            (None, Some(ui)) => Some(ui),
            (None, None) => None,
        };
        if let Some(mt) = media_timeout {
            timeout = Some(timeout.map_or(mt, |t| t.min(mt)));
        }
        let timeout = timeout.unwrap_or(-1);
        let mut pfds: Vec<libc::pollfd> = runtimes
            .iter()
            .map(|r| libc::pollfd {
                fd: r.open.raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        if let Some(m) = media.as_ref() {
            pfds.push(libc::pollfd {
                fd: m.service.event_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let signal_idx = pfds.len();
        pfds.push(libc::pollfd {
            fd: signals.read_fd,
            events: libc::POLLIN,
            revents: 0,
        });
        if let Some(h) = hud.as_ref() {
            for fd in h.raw_fds() {
                pfds.push(libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
        }
        let tray_idx = tray.as_ref().and_then(|t| t.borrowed_fd()).map(|fd| {
            pfds.push(libc::pollfd {
                fd: std::os::fd::AsRawFd::as_raw_fd(&fd),
                events: libc::POLLIN,
                revents: 0,
            });
            pfds.len() - 1
        });
        if let Some(ui) = config_ui.as_ref() {
            for fd in ui.raw_fds() {
                pfds.push(libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
        }
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("poll failed: {err}"));
        }
        // Poll timeouts still fall through to the settings-window tick below so egui
        // animation/repaint deadlines are serviced without new input events.
        if rc > 0 {
            if pfds[signal_idx].revents & libc::POLLIN != 0 {
                let bytes = signals.drain();
                if !bytes.is_empty() {
                    executor.reap_ready();
                }
                if SHUTDOWN.load(Ordering::SeqCst) {
                    eprintln!("touchpad-toolkit: shutting down");
                    return Ok(());
                }
            }
            for (i, rt) in runtimes.iter_mut().enumerate() {
                let rev = pfds[i].revents;
                if rev & libc::POLLIN != 0 {
                    let now = now_ms(start);
                    match rt.open.drain_frames() {
                        Ok(frames) => {
                            for frame in frames {
                                rt.contacts = frame.clone();
                                if paused {
                                    // Keep engines synchronized with all-up frames so resume is
                                    // gated on an all-contacts-up observation only when needed.
                                    if frame.is_empty() {
                                        let _ = rt.engine.on_frame(now, &[]);
                                    }
                                } else {
                                    let outs = rt.engine.on_frame(now, &frame);
                                    handle_outputs(
                                        outs,
                                        &config,
                                        &mut hud,
                                        &mut media,
                                        &mut executor,
                                        verbose,
                                        now,
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            return Err(format!("touchpad {} error: {e}", rt.open.path.display()));
                        }
                    }
                } else if rev & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    return Err(format!("touchpad {} disconnected", rt.open.path.display()));
                }
            }
            sync_pointer_lock(&mut pointer_lock, &runtimes, &config, paused, verbose);
            if let Some(idx) = tray_idx
                && pfds[idx].revents & libc::POLLIN != 0
            {
                loop {
                    let action = tray.as_mut().and_then(|t| t.poll_action());
                    let Some(action) = action else { break };
                    match action {
                        TrayAction::Configure => {
                            if let Some(ui) = config_ui.as_mut() {
                                ui.raise();
                            } else {
                                match ConfigUi::open(config_path, &config) {
                                    Ok(ui) => {
                                        ui.raise();
                                        config_ui = Some(ui);
                                        eprintln!("touchpad-toolkit: settings window opened");
                                    }
                                    Err(e) => {
                                        eprintln!(
                                            "touchpad-toolkit: cannot open settings window: {e}"
                                        )
                                    }
                                }
                            }
                        }
                        TrayAction::TogglePause => {
                            paused = !paused;
                            if paused {
                                reset_engines(&mut runtimes);
                                if let Some(m) = media.as_mut() {
                                    m.controller.cancel_scrub();
                                }
                                sync_pointer_lock(
                                    &mut pointer_lock,
                                    &runtimes,
                                    &config,
                                    paused,
                                    verbose,
                                );
                                if let Some(h) = hud.as_mut() {
                                    h.clear_popup();
                                }
                            }
                            sync_hud(
                                &mut hud,
                                &runtimes,
                                &mut config,
                                config_path,
                                show_pad_map,
                                paused,
                            );
                            if let Some(t) = tray.as_mut() {
                                t.set_state(paused, show_pad_map);
                            }
                            eprintln!(
                                "touchpad-toolkit: gestures {}",
                                if paused { "paused" } else { "resumed" }
                            );
                        }
                        TrayAction::TogglePadMap => {
                            show_pad_map = !show_pad_map;
                            sync_hud(
                                &mut hud,
                                &runtimes,
                                &mut config,
                                config_path,
                                show_pad_map,
                                paused,
                            );
                            if let Some(t) = tray.as_mut() {
                                t.set_state(paused, show_pad_map);
                            }
                            eprintln!(
                                "touchpad-toolkit: pad map {}",
                                if show_pad_map { "shown" } else { "hidden" }
                            );
                        }
                        TrayAction::ReloadConfig => match try_reload(
                            config_path,
                            &mut config,
                            &mut runtimes,
                            &mut hud,
                            headless,
                            paused,
                            show_pad_map,
                        ) {
                            Ok(()) => {
                                reconfigure_media(&mut media, &config, dry_run, verbose);
                                init_pointer_lock(&mut pointer_lock, &config, headless, verbose);
                                sync_pointer_lock(
                                    &mut pointer_lock,
                                    &runtimes,
                                    &config,
                                    paused,
                                    verbose,
                                );
                                eprintln!("touchpad-toolkit: config reloaded");
                            }
                            Err(e) => eprintln!(
                                "touchpad-toolkit: reload failed (keeping previous config): {e}"
                            ),
                        },
                        TrayAction::Quit => {
                            eprintln!("touchpad-toolkit: quitting from tray");
                            return Ok(());
                        }
                    }
                }
            }
        }
        let loop_now = now_ms(start);
        pump_media(&mut media, &mut hud, loop_now, verbose);
        if let Some(ui) = config_ui.as_mut() {
            let actions = ui.tick();
            let mut close_ui = false;
            for action in actions {
                match action {
                    UiAction::Apply(new_cfg) => {
                        match apply_config(
                            *new_cfg,
                            &mut config,
                            &mut runtimes,
                            &mut hud,
                            headless,
                            paused,
                            show_pad_map,
                        ) {
                            Ok(()) => {
                                reconfigure_media(&mut media, &config, dry_run, verbose);
                                init_pointer_lock(&mut pointer_lock, &config, headless, verbose);
                                sync_pointer_lock(
                                    &mut pointer_lock,
                                    &runtimes,
                                    &config,
                                    paused,
                                    verbose,
                                );
                                eprintln!(
                                    "touchpad-toolkit: configuration applied from settings window"
                                );
                            }
                            Err(e) => eprintln!(
                                "touchpad-toolkit: apply failed (keeping previous config): {e}"
                            ),
                        }
                    }
                    UiAction::Close => close_ui = true,
                }
            }
            if close_ui {
                config_ui = None;
                eprintln!("touchpad-toolkit: settings window closed");
            }
        }
        sync_pointer_lock(&mut pointer_lock, &runtimes, &config, paused, verbose);
        sync_hud(
            &mut hud,
            &runtimes,
            &mut config,
            config_path,
            show_pad_map,
            paused,
        );
        executor.reap_ready();
    }
}

/// Run the Phase 2 headless path (wrapper kept for tests and callers).
pub fn run_headless(
    config_path: &Path,
    config: &Config,
    dry_run: bool,
    verbose: bool,
) -> Result<(), String> {
    run_daemon(config_path, config, dry_run, verbose, true, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tpt-session-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lock_contention_is_rejected_and_released_on_drop() {
        let dir = temp_dir("lock");
        let path = dir.join("x.lock");
        let first = lock_file_at(&path).unwrap();
        let err = lock_file_at(&path).unwrap_err();
        assert!(
            err.contains("another touchpad-toolkit instance is already running"),
            "{err}"
        );
        drop(first);
        let second = lock_file_at(&path).unwrap();
        drop(second);
        std::fs::remove_dir_all(&dir).unwrap();
        let _ = Duration::from_millis(0);
    }

    fn wait_for_bytes(pipe: &SignalPipe) -> Vec<u8> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut got = Vec::new();
        while Instant::now() < deadline && got.is_empty() {
            got = pipe.drain();
            if got.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        got
    }

    #[test]
    fn signal_pipe_installs_and_records_sigchld_then_sigterm() {
        // Single test touching process-wide signal state; no other test relies on signals.
        let pipe = SignalPipe::install().unwrap();
        unsafe {
            libc::kill(libc::getpid(), libc::SIGCHLD);
        }
        let got = wait_for_bytes(&pipe);
        assert!(!got.is_empty(), "signal self-pipe should wake on SIGCHLD");
        assert!(!SHUTDOWN.load(Ordering::SeqCst));
        unsafe {
            libc::kill(libc::getpid(), libc::SIGTERM);
        }
        let got = wait_for_bytes(&pipe);
        assert!(
            got.contains(&(libc::SIGTERM as u8)),
            "SIGTERM byte should be written"
        );
        assert!(SHUTDOWN.load(Ordering::SeqCst));
        drop(pipe);
    }
}
