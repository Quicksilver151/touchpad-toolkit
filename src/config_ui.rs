//! Graphical configuration editor (tray Configure…): managed X11/EGL window with
//! direct egui 0.29.1. No eframe/GTK/winit/extra event loop.

use std::collections::BTreeMap;
use std::fs;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::time::Instant;

use egui::{
    Align2, Color32, Context, Event as EguiEvent, FullOutput, Key, Modifiers, MouseWheelUnit,
    PointerButton, Pos2, RawInput, Rect, Vec2, ViewportId,
};
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event::*;
use x11rb::protocol::xproto::{
    self, ConnectionExt as _, CreateWindowAux, EventMask, KeyButMask, PropMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::config::{Axis, AxisKind, AxisMode, Binding, Config, Dock, DockItem, Sequence, Trigger};
use crate::gesture::{Direction, GateConstraint, Gesture, GestureKind, PinchMotion, parse_gesture};
use crate::gl::egl::EglContext;
use crate::hud::painter::{EguiPainter, parse_hex_color};
use crate::zones::Zone;

const TITLE: &str = "Touchpad Toolkit Settings";
const WM_CLASS_VALUE: &[u8] = b"touchpad-toolkit\0TouchpadToolkit\0";
const DEFAULT_W: u16 = 820;
const DEFAULT_H: u16 = 640;
const MIN_W: i32 = 680;
const MIN_H: i32 = 520;

#[derive(Debug, Clone)]
pub enum UiAction {
    Apply(Box<Config>),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Device,
    Engine,
    Bindings,
    Sequences,
    Axes,
    Docks,
    Theme,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Reload,
    Reset,
    Close,
}

struct UiState {
    path: PathBuf,
    draft: Config,
    applied: Config,
    saved_toml: String,
    raw_text: String,
    page: Page,
    last_page: Page,
    active_zone: Option<String>,
    rename_buf: String,
    auto_save: bool,
    status: Option<(String, bool)>,
    confirm: Option<Confirm>,
    close: bool,
    request_close: bool,
}

impl UiState {
    fn new(path: &Path, active: &Config) -> Self {
        let canonical = active.to_toml_string().unwrap_or_default();
        Self {
            path: path.to_path_buf(),
            draft: active.clone(),
            applied: active.clone(),
            saved_toml: canonical.clone(),
            raw_text: canonical,
            page: Page::Device,
            last_page: Page::Device,
            active_zone: None,
            rename_buf: String::new(),
            auto_save: false,
            status: None,
            confirm: None,
            close: false,
            request_close: false,
        }
    }

    fn draft_toml(&self) -> String {
        self.draft.to_toml_string().unwrap_or_default()
    }

    fn applied_toml(&self) -> String {
        self.applied.to_toml_string().unwrap_or_default()
    }

    fn validated(&self) -> Result<Config, String> {
        let text = self.draft.to_toml_string().map_err(|e| e.to_string())?;
        Config::parse(&text).map_err(|e| e.to_string())
    }

    fn dirty(&self) -> bool {
        self.draft_toml() != self.saved_toml
    }

    fn apply_enabled(&self) -> bool {
        self.draft_toml() != self.applied_toml()
    }

    fn save_and_apply(&mut self) -> Result<Config, String> {
        let cfg = self.validated()?;
        let text = cfg.to_toml_string().map_err(|e| e.to_string())?;
        fs::write(&self.path, &text).map_err(|e| format!("Save failed: {e}"))?;
        self.saved_toml = text;
        self.draft = cfg.clone();
        self.applied = cfg.clone();
        self.raw_text = self.draft_toml();
        self.status = Some(("Saved and applied".into(), true));
        Ok(cfg)
    }

    fn apply_draft(&mut self) -> Result<Config, String> {
        let cfg = self.validated()?;
        self.applied = cfg.clone();
        self.draft = cfg.clone();
        self.raw_text = self.draft_toml();
        self.status = Some(("Applied to running session (not saved)".into(), true));
        Ok(cfg)
    }

    fn auto_save_if_enabled(&mut self) {
        if !self.auto_save || self.confirm.is_some() {
            return;
        }
        let valid = self.validated().is_ok();
        let dirty = self.dirty();
        if valid && dirty {
            let text = self.draft_toml();
            match fs::write(&self.path, &text) {
                Ok(()) => {
                    self.saved_toml = text;
                    self.status = Some(("Auto-saved (not applied)".into(), true));
                }
                Err(e) => self.status = Some((format!("Auto-save failed: {e}"), false)),
            }
        }
    }

    fn request_close(&mut self) {
        if self.dirty() {
            self.confirm = Some(Confirm::Close);
        } else {
            self.close = true;
        }
    }

    fn do_reload(&mut self) {
        match fs::read_to_string(&self.path)
            .map_err(|e| format!("cannot read config {}: {e}", self.path.display()))
            .and_then(|t| Config::parse(&t).map_err(|e| e.to_string()))
        {
            Ok(cfg) => {
                let canonical = cfg.to_toml_string().unwrap_or_default();
                self.draft = cfg.clone();
                self.saved_toml = canonical.clone();
                self.raw_text = canonical;
                self.status = Some(("Reloaded from file (not applied)".into(), true));
            }
            Err(e) => self.status = Some((format!("Reload failed: {e}"), false)),
        }
    }

    fn do_reset(&mut self) {
        match Config::template().parse_dummy() {
            Ok(cfg) => {
                self.draft = cfg;
                self.raw_text = self.draft_toml();
                self.status = Some(("Defaults loaded (not applied)".into(), true));
            }
            Err(e) => self.status = Some((format!("Defaults failed: {e}"), false)),
        }
    }
}

trait ParseDummy: Sized {
    fn parse_dummy(self) -> Result<Config, String>;
}
impl ParseDummy for &str {
    fn parse_dummy(self) -> Result<Config, String> {
        Config::parse(self).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------
// Managed X11 window + keymap + event conversion (adapted from fountain-of-colors)
// ---------------------------------------------------------------------------

struct Keymap {
    min_keycode: u8,
    keysyms_per_keycode: usize,
    keysyms: Vec<u32>,
}

impl Keymap {
    fn load(conn: &RustConnection) -> Self {
        let setup = conn.setup();
        let min_keycode = setup.min_keycode;
        let max_keycode = setup.max_keycode;
        let count = max_keycode.saturating_sub(min_keycode).saturating_add(1);
        match conn
            .get_keyboard_mapping(min_keycode, count)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(reply) => Self {
                min_keycode,
                keysyms_per_keycode: usize::from(reply.keysyms_per_keycode),
                keysyms: reply.keysyms,
            },
            None => Self {
                min_keycode,
                keysyms_per_keycode: 0,
                keysyms: Vec::new(),
            },
        }
    }
    fn keysym(&self, keycode: u8, shift: bool) -> u32 {
        if self.keysyms_per_keycode == 0 || keycode < self.min_keycode {
            return 0;
        }
        let index = usize::from(keycode - self.min_keycode);
        let start = index * self.keysyms_per_keycode;
        if start + self.keysyms_per_keycode > self.keysyms.len() {
            return 0;
        }
        let row = &self.keysyms[start..start + self.keysyms_per_keycode];
        if shift && row.get(1).copied().unwrap_or(0) != 0 {
            return row[1];
        }
        row.first().copied().unwrap_or(0)
    }
}

fn keysym_to_char(keysym: u32) -> Option<char> {
    if (0x20..=0x7e).contains(&keysym) || (0xa0..=0xff).contains(&keysym) {
        char::from_u32(keysym)
    } else {
        None
    }
}

fn keysym_to_egui_key(keysym: u32) -> Option<Key> {
    match keysym {
        0xff08 => Some(Key::Backspace),
        0xff09 => Some(Key::Tab),
        0xff0d => Some(Key::Enter),
        0xff1b => Some(Key::Escape),
        0xff50 => Some(Key::Home),
        0xff51 => Some(Key::ArrowLeft),
        0xff52 => Some(Key::ArrowUp),
        0xff53 => Some(Key::ArrowRight),
        0xff54 => Some(Key::ArrowDown),
        0xff55 => Some(Key::PageUp),
        0xff56 => Some(Key::PageDown),
        0xff57 => Some(Key::End),
        0xff63 => Some(Key::Insert),
        0xff9f => Some(Key::Delete),
        _ => {
            let ch = keysym_to_char(keysym)?;
            let text = if ch == ' ' {
                " ".to_string()
            } else {
                ch.to_ascii_lowercase().to_string()
            };
            Key::from_name(&text)
        }
    }
}

fn modifiers_from_state(state: KeyButMask) -> Modifiers {
    let shift = state.contains(KeyButMask::SHIFT);
    let ctrl = state.contains(KeyButMask::CONTROL);
    let alt = state.contains(KeyButMask::MOD1);
    Modifiers {
        alt,
        ctrl,
        shift,
        mac_cmd: false,
        command: ctrl,
    }
}

fn conn_err<E: std::fmt::Display>(e: E) -> String {
    format!("X11: {e}")
}

fn intern_atom(conn: &RustConnection, name: &[u8]) -> Result<xproto::Atom, String> {
    conn.intern_atom(false, name)
        .map_err(conn_err)?
        .reply()
        .map(|r| r.atom)
        .map_err(conn_err)
}

fn find_argb_visual(screen: &xproto::Screen) -> Option<&xproto::Visualtype> {
    screen
        .allowed_depths
        .iter()
        .find(|d| d.depth == 32)?
        .visuals
        .iter()
        .find(|v| {
            v.class == xproto::VisualClass::TRUE_COLOR
                && v.red_mask == 0x00ff0000
                && v.green_mask == 0x0000ff00
                && v.blue_mask == 0x000000ff
        })
        .or_else(|| {
            screen
                .allowed_depths
                .iter()
                .find(|d| d.depth == 32)?
                .visuals
                .iter()
                .find(|v| v.class == xproto::VisualClass::TRUE_COLOR)
        })
}

struct UiWindow {
    conn: RustConnection,
    window: xproto::Window,
    colormap: xproto::Colormap,
    visual_id: u32,
    wm_delete: xproto::Atom,
    wm_protocols: xproto::Atom,
    closed: bool,
}

impl UiWindow {
    fn open() -> Result<Self, String> {
        let (conn, screen_num) = RustConnection::connect(None).map_err(conn_err)?;
        let screen = conn
            .setup()
            .roots
            .get(screen_num)
            .cloned()
            .ok_or("missing X11 screen")?;
        let visual = find_argb_visual(&screen).ok_or("X11 display has no 32-bit ARGB visual")?;
        let depth = screen
            .allowed_depths
            .iter()
            .find(|d| d.visuals.iter().any(|v| v.visual_id == visual.visual_id))
            .map(|d| d.depth)
            .unwrap_or(32);
        let colormap = conn.generate_id().map_err(conn_err)?;
        conn.create_colormap(
            xproto::ColormapAlloc::NONE,
            colormap,
            screen.root,
            visual.visual_id,
        )
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        let window = conn.generate_id().map_err(conn_err)?;
        let aux = CreateWindowAux::new()
            .background_pixel(0x1e1e2e)
            .border_pixel(0)
            .override_redirect(0u32)
            .colormap(colormap)
            .event_mask(
                EventMask::EXPOSURE
                    | EventMask::STRUCTURE_NOTIFY
                    | EventMask::KEY_PRESS
                    | EventMask::KEY_RELEASE
                    | EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION
                    | EventMask::ENTER_WINDOW
                    | EventMask::LEAVE_WINDOW
                    | EventMask::FOCUS_CHANGE
                    | EventMask::PROPERTY_CHANGE
                    | EventMask::VISIBILITY_CHANGE,
            );
        conn.create_window(
            depth,
            window,
            screen.root,
            80,
            80,
            DEFAULT_W,
            DEFAULT_H,
            0,
            WindowClass::INPUT_OUTPUT,
            visual.visual_id,
            &aux,
        )
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        let wm_protocols = intern_atom(&conn, b"WM_PROTOCOLS")?;
        let wm_delete = intern_atom(&conn, b"WM_DELETE_WINDOW")?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            wm_protocols,
            xproto::AtomEnum::ATOM,
            &[wm_delete],
        )
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        let title_atom = intern_atom(&conn, b"_NET_WM_NAME")?;
        let utf8 = intern_atom(&conn, b"UTF8_STRING")?;
        conn.change_property8(
            PropMode::REPLACE,
            window,
            xproto::AtomEnum::WM_NAME,
            xproto::AtomEnum::STRING,
            TITLE.as_bytes(),
        )
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        conn.change_property8(
            PropMode::REPLACE,
            window,
            title_atom,
            utf8,
            TITLE.as_bytes(),
        )
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        conn.change_property8(
            PropMode::REPLACE,
            window,
            xproto::AtomEnum::WM_CLASS,
            xproto::AtomEnum::STRING,
            WM_CLASS_VALUE,
        )
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        let normal = intern_atom(&conn, b"_NET_WM_WINDOW_TYPE_NORMAL")?;
        let wtype = intern_atom(&conn, b"_NET_WM_WINDOW_TYPE")?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            wtype,
            xproto::AtomEnum::ATOM,
            &[normal],
        )
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        let net_pid = intern_atom(&conn, b"_NET_WM_PID")?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            net_pid,
            xproto::AtomEnum::CARDINAL,
            &[std::process::id()],
        )
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        // Full ICCCM WM_NORMAL_HINTS (18 CARD32 entries). Truncating this to just
        // the min-size fields makes WMs like Qtile fail to parse and manage the window.
        WmSizeHints {
            min_size: Some((MIN_W, MIN_H)),
            ..WmSizeHints::default()
        }
        .set_normal_hints(&conn, window)
        .map_err(conn_err)?
        .check()
        .map_err(conn_err)?;
        conn.map_window(window)
            .map_err(conn_err)?
            .check()
            .map_err(conn_err)?;
        conn.sync().map_err(conn_err)?;
        Ok(Self {
            conn,
            window,
            colormap,
            visual_id: visual.visual_id,
            wm_delete,
            wm_protocols,
            closed: false,
        })
    }

    fn raw_fd(&self) -> RawFd {
        self.conn.stream().as_raw_fd()
    }

    fn raise(&self) {
        let _ = self.conn.map_window(self.window);
        let _ = self.conn.configure_window(
            self.window,
            &xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE),
        );
        let _ = self.conn.flush();
    }

    fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let _ = self.conn.unmap_window(self.window);
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.free_colormap(self.colormap);
        let _ = self.conn.sync();
    }
}

impl Drop for UiWindow {
    fn drop(&mut self) {
        self.close();
    }
}

pub struct ConfigUi {
    window: UiWindow,
    egl: EglContext,
    gl: glow::Context,
    painter: EguiPainter,
    egui_ctx: Context,
    keymap: Keymap,
    modifiers: Modifiers,
    pointer: Pos2,
    events: Vec<EguiEvent>,
    focused: bool,
    width: u16,
    height: u16,
    start: Instant,
    force_redraw: bool,
    state: UiState,
}

impl ConfigUi {
    pub fn open(config_path: &Path, active_config: &Config) -> Result<Self, String> {
        let window = UiWindow::open()?;
        let egl = EglContext::new(window.window, window.visual_id, false)?;
        // Software GL is test-only, same opt-in as the HUD.
        let ptr = egl.proc_address("glGetString");
        let renderer = unsafe {
            if ptr.is_null() {
                String::new()
            } else {
                type F = unsafe extern "system" fn(u32) -> *const i8;
                let f: F = std::mem::transmute(ptr);
                let p = f(glow::RENDERER);
                if p.is_null() {
                    String::new()
                } else {
                    std::ffi::CStr::from_ptr(p)
                        .to_string_lossy()
                        .to_ascii_lowercase()
                }
            }
        };
        let allow_sw = std::env::var("TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL")
            .ok()
            .as_deref()
            == Some("1");
        if (renderer.contains("llvmpipe")
            || renderer.contains("softpipe")
            || renderer.contains("swrast"))
            && !allow_sw
        {
            return Err("software GL renderer rejected for settings window (set TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1 only for tests)".into());
        }
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                let c = std::ffi::CString::new(name).map_err(|_| ()).unwrap();
                egl.proc_address(c.to_str().unwrap_or("")) as *const _
            })
        };
        let painter = unsafe { EguiPainter::new(&gl)? };
        let egui_ctx = Context::default();
        egui_ctx.set_visuals(egui::Visuals::dark());
        let keymap = Keymap::load(&window.conn);
        let state = UiState::new(config_path, active_config);
        Ok(Self {
            window,
            egl,
            gl,
            painter,
            egui_ctx,
            keymap,
            modifiers: Modifiers::NONE,
            pointer: Pos2::ZERO,
            events: Vec::new(),
            focused: true,
            width: DEFAULT_W,
            height: DEFAULT_H,
            start: Instant::now(),
            force_redraw: true,
            state,
        })
    }

    pub fn raw_fd(&self) -> RawFd {
        self.window.raw_fd()
    }
    pub fn window_id(&self) -> u32 {
        self.window.window
    }
    pub fn raise(&self) {
        self.window.raise();
    }
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    fn pump_events(&mut self) {
        while let Ok(Some(ev)) = self.window.conn.poll_for_event() {
            match ev {
                Expose(e) if e.window == self.window.window => self.force_redraw = true,
                ConfigureNotify(e) if e.window == self.window.window => {
                    if e.width != self.width || e.height != self.height {
                        self.width = e.width.max(1);
                        self.height = e.height.max(1);
                        self.force_redraw = true;
                    }
                }
                ClientMessage(e)
                    if e.window == self.window.window
                        && e.type_ == self.window.wm_protocols
                        && e.data.as_data32()[0] == self.window.wm_delete =>
                {
                    self.state.request_close();
                    self.force_redraw = true;
                }
                DestroyNotify(e) if e.window == self.window.window => self.state.close = true,
                FocusIn(e) if e.event == self.window.window => {
                    self.focused = true;
                    self.force_redraw = true;
                }
                FocusOut(e) if e.event == self.window.window => {
                    self.focused = false;
                    self.force_redraw = true;
                }
                MotionNotify(e) if e.event == self.window.window => {
                    self.modifiers = modifiers_from_state(e.state);
                    let pos = Pos2::new(f32::from(e.event_x), f32::from(e.event_y));
                    self.pointer = pos;
                    self.events.push(EguiEvent::PointerMoved(pos));
                }
                EnterNotify(e) if e.event == self.window.window => {
                    self.modifiers = modifiers_from_state(e.state);
                    let pos = Pos2::new(f32::from(e.event_x), f32::from(e.event_y));
                    self.pointer = pos;
                    self.events.push(EguiEvent::PointerMoved(pos));
                }
                LeaveNotify(e) if e.event == self.window.window => {
                    self.events.push(EguiEvent::PointerGone)
                }
                ButtonPress(e) if e.event == self.window.window => {
                    self.modifiers = modifiers_from_state(e.state);
                    let pos = Pos2::new(f32::from(e.event_x), f32::from(e.event_y));
                    self.pointer = pos;
                    match e.detail {
                        4 => self.events.push(EguiEvent::MouseWheel {
                            unit: MouseWheelUnit::Line,
                            delta: Vec2::new(0.0, 1.0),
                            modifiers: self.modifiers,
                        }),
                        5 => self.events.push(EguiEvent::MouseWheel {
                            unit: MouseWheelUnit::Line,
                            delta: Vec2::new(0.0, -1.0),
                            modifiers: self.modifiers,
                        }),
                        1..=3 => {
                            let button = match e.detail {
                                1 => PointerButton::Primary,
                                2 => PointerButton::Middle,
                                _ => PointerButton::Secondary,
                            };
                            self.events.push(EguiEvent::PointerButton {
                                pos,
                                button,
                                pressed: true,
                                modifiers: self.modifiers,
                            });
                        }
                        _ => {}
                    }
                    self.force_redraw = true;
                }
                ButtonRelease(e) if e.event == self.window.window => {
                    self.modifiers = modifiers_from_state(e.state);
                    if (1..=3).contains(&e.detail) {
                        let pos = Pos2::new(f32::from(e.event_x), f32::from(e.event_y));
                        let button = match e.detail {
                            1 => PointerButton::Primary,
                            2 => PointerButton::Middle,
                            _ => PointerButton::Secondary,
                        };
                        self.events.push(EguiEvent::PointerButton {
                            pos,
                            button,
                            pressed: false,
                            modifiers: self.modifiers,
                        });
                    }
                }
                KeyPress(e) if e.event == self.window.window => {
                    self.modifiers = modifiers_from_state(e.state);
                    let shift = e.state.contains(KeyButMask::SHIFT);
                    let keysym = self.keymap.keysym(e.detail, shift);
                    if let Some(key) = keysym_to_egui_key(keysym) {
                        self.events.push(EguiEvent::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: self.modifiers,
                        });
                    }
                    if !self.modifiers.ctrl
                        && !self.modifiers.alt
                        && !self.modifiers.command
                        && let Some(ch) = keysym_to_char(keysym)
                        && !ch.is_control()
                    {
                        self.events.push(EguiEvent::Text(ch.to_string()));
                    }
                    self.force_redraw = true;
                }
                KeyRelease(e) if e.event == self.window.window => {
                    self.modifiers = modifiers_from_state(e.state);
                    let shift = e.state.contains(KeyButMask::SHIFT);
                    let keysym = self.keymap.keysym(e.detail, shift);
                    if let Some(key) = keysym_to_egui_key(keysym) {
                        self.events.push(EguiEvent::Key {
                            key,
                            physical_key: None,
                            pressed: false,
                            repeat: false,
                            modifiers: self.modifiers,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    /// Pump X11 events and paint when needed. Returns actions for the session (Apply/Close).
    pub fn tick(&mut self) -> Vec<UiAction> {
        self.pump_events();
        if self.state.request_close {
            self.state.request_close = false;
            self.state.request_close();
            self.force_redraw = true;
        }
        if self.state.close {
            return vec![UiAction::Close];
        }
        if !self.force_redraw && self.events.is_empty() {
            return Vec::new();
        }
        if self.egl.make_current().is_err() {
            return Vec::new();
        }
        // A click or key event can mutate the draft while widgets are being drawn
        // (e.g. add/remove rows after the row loop, dialog close, status text).
        // Render one follow-up frame immediately so the mutation is visible even
        // when no further X event arrives.
        let followup = self.events.iter().any(|e| {
            matches!(
                e,
                EguiEvent::PointerButton { pressed: false, .. }
                    | EguiEvent::Key { .. }
                    | EguiEvent::Text(_)
            )
        });
        let passes = if followup { 2 } else { 1 };
        let (w, h) = (f32::from(self.width), f32::from(self.height));
        let mut actions = Vec::new();
        for pass in 0..passes {
            let events = if pass == 0 {
                std::mem::take(&mut self.events)
            } else {
                Vec::new()
            };
            let raw = RawInput {
                viewport_id: ViewportId::ROOT,
                viewports: std::iter::once((
                    ViewportId::ROOT,
                    egui::ViewportInfo {
                        native_pixels_per_point: Some(1.0),
                        inner_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                        ..Default::default()
                    },
                ))
                .collect(),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                max_texture_side: Some(2048),
                time: Some(self.start.elapsed().as_secs_f64()),
                predicted_dt: 1.0 / 60.0,
                modifiers: self.modifiers,
                events,
                hovered_files: Vec::new(),
                dropped_files: Vec::new(),
                focused: self.focused,
                system_theme: Some(egui::Theme::Dark),
            };
            let state = &mut self.state;
            let egui_ctx = &self.egui_ctx;
            let full = egui_ctx.run(raw, |ctx| {
                actions.extend(draw_ui(ctx, state));
            });
            let FullOutput {
                shapes,
                textures_delta,
                pixels_per_point,
                ..
            } = full;
            let primitives = self.egui_ctx.tessellate(shapes, pixels_per_point);
            unsafe {
                self.painter.paint(
                    &self.gl,
                    [u32::from(self.width), u32::from(self.height)],
                    pixels_per_point,
                    &primitives,
                    &textures_delta,
                );
            }
            let _ = self.egl.swap_buffers();
        }
        self.force_redraw = false;
        if self.state.close {
            actions.push(UiAction::Close);
        }
        actions
    }
}

impl Drop for ConfigUi {
    fn drop(&mut self) {
        unsafe {
            self.painter.destroy(&self.gl);
        }
        self.egl.close();
    }
}

// ---------------------------------------------------------------------------
// Editor UI
// ---------------------------------------------------------------------------

fn zone_options(zones: &BTreeMap<String, Zone>) -> Vec<String> {
    zones.keys().cloned().collect()
}

fn optional_zone_combo(ui: &mut egui::Ui, id: &str, value: &mut Option<String>, zones: &[String]) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.clone().unwrap_or_else(|| "(any)".into()))
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, "(any)");
            for z in zones {
                ui.selectable_value(value, Some(z.clone()), z);
            }
        });
}

fn required_zone_combo(ui: &mut egui::Ui, id: &str, value: &mut String, zones: &[String]) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.clone())
        .show_ui(ui, |ui| {
            for z in zones {
                ui.selectable_value(value, z.clone(), z);
            }
        });
}

fn direction_from_name(s: &str) -> Direction {
    Direction::ALL
        .iter()
        .copied()
        .find(|d| d.name() == s)
        .unwrap_or(Direction::Right)
}
fn pinch_from_name(s: &str) -> PinchMotion {
    [
        PinchMotion::In,
        PinchMotion::Out,
        PinchMotion::Clockwise,
        PinchMotion::Anticlockwise,
    ]
    .into_iter()
    .find(|p| p.name() == s)
    .unwrap_or(PinchMotion::In)
}

fn gesture_controls(ui: &mut egui::Ui, id: &str, g: &mut Gesture) {
    let mut fingers_opt: u8 = g.fingers.unwrap_or(0); // 0 = any
    let mut kind_idx = match g.kind {
        GestureKind::Swipe(_) => 0,
        GestureKind::Pinch(_) => 1,
        GestureKind::Hold { .. } => 2,
        GestureKind::Tap => 3,
    };
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt(format!("{id}-fingers"))
            .selected_text(if fingers_opt == 0 {
                "any fingers".into()
            } else {
                format!("{fingers_opt} fingers")
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut fingers_opt, 0, "any fingers");
                for n in 1..=5u8 {
                    ui.selectable_value(&mut fingers_opt, n, format!("{n} fingers"));
                }
            });
        egui::ComboBox::from_id_salt(format!("{id}-kind"))
            .selected_text(["swipe", "pinch", "hold", "tap"][kind_idx])
            .show_ui(ui, |ui| {
                for (i, name) in ["swipe", "pinch", "hold", "tap"].iter().enumerate() {
                    if ui.selectable_value(&mut kind_idx, i, *name).clicked() {
                        // reset motion to a sensible default
                    }
                }
            });
        let new_kind = match (kind_idx, g.kind) {
            (0, GestureKind::Swipe(d)) => GestureKind::Swipe(d),
            (0, _) => GestureKind::Swipe(Direction::Right),
            (1, GestureKind::Pinch(p)) => GestureKind::Pinch(p),
            (1, _) => GestureKind::Pinch(PinchMotion::In),
            (2, GestureKind::Hold { delay_ms }) => GestureKind::Hold { delay_ms },
            (2, _) => GestureKind::Hold { delay_ms: 0 },
            (3, _) => GestureKind::Tap,
            _ => GestureKind::Tap,
        };
        match new_kind {
            GestureKind::Swipe(cur) => {
                let mut sel = cur.name().to_string();
                egui::ComboBox::from_id_salt(format!("{id}-motion"))
                    .selected_text(sel.clone())
                    .show_ui(ui, |ui| {
                        for d in Direction::ALL {
                            ui.selectable_value(&mut sel, d.name().to_string(), d.name());
                        }
                    });
                g.kind = GestureKind::Swipe(direction_from_name(&sel));
            }
            GestureKind::Pinch(cur) => {
                let mut sel = cur.name().to_string();
                egui::ComboBox::from_id_salt(format!("{id}-motion"))
                    .selected_text(sel.clone())
                    .show_ui(ui, |ui| {
                        for p in [
                            PinchMotion::In,
                            PinchMotion::Out,
                            PinchMotion::Clockwise,
                            PinchMotion::Anticlockwise,
                        ] {
                            ui.selectable_value(&mut sel, p.name().to_string(), p.name());
                        }
                    });
                g.kind = GestureKind::Pinch(pinch_from_name(&sel));
            }
            GestureKind::Hold { mut delay_ms } => {
                ui.label("extra delay ms");
                ui.add(
                    egui::DragValue::new(&mut delay_ms)
                        .range(0..=60000)
                        .speed(10),
                );
                g.kind = GestureKind::Hold { delay_ms };
            }
            GestureKind::Tap => g.kind = GestureKind::Tap,
        }
    });
    let min_f = if matches!(g.kind, GestureKind::Hold { .. }) {
        1
    } else {
        2
    };
    let f = if fingers_opt == 0 {
        None
    } else {
        Some(fingers_opt.clamp(min_f, 5))
    };
    g.fingers = f;
}

fn trigger_controls(ui: &mut egui::Ui, id: &str, t: &mut Trigger, zones: &[String]) {
    ui.horizontal(|ui| {
        ui.label("Gesture:");
        gesture_controls(ui, id, &mut t.gesture);
    });
    ui.horizontal(|ui| {
        ui.label("Start zone:");
        optional_zone_combo(ui, &format!("{id}-zone"), &mut t.zone, zones);
        ui.label("End zone:");
        optional_zone_combo(ui, &format!("{id}-endzone"), &mut t.end_zone, zones);
    });
    ui.horizontal(|ui| {
        ui.label("Gate zone:");
        let mut gate_zone = t.gate.as_ref().map(|g| g.zone.clone());
        let prev = gate_zone.clone();
        optional_zone_combo(ui, &format!("{id}-gatezone"), &mut gate_zone, zones);
        if gate_zone != prev {
            t.gate = gate_zone.map(|zone| GateConstraint { zone, fingers: 1 });
        }
        if let Some(g) = t.gate.as_mut() {
            ui.label("anchor fingers:");
            ui.add(egui::DragValue::new(&mut g.fingers).range(1..=3));
        }
    });
}

fn color_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.label(label);
        let c = parse_hex_color(value);
        let mut rgb = [c.r(), c.g(), c.b()];
        if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() {
            *value = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
        }
        ui.add(egui::TextEdit::singleline(value).desired_width(90.0));
    });
}

fn rename_zone(cfg: &mut Config, old: &str, new: &str) -> Result<(), String> {
    if old == new {
        return Ok(());
    }
    let valid = !new.is_empty()
        && new.len() <= 64
        && new
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !valid {
        return Err("Zone names must match [A-Za-z0-9_-]+ and be at most 64 characters".into());
    }
    if cfg.zones.contains_key(new) {
        return Err(format!("Zone {new:?} already exists"));
    }
    let Some(mut zone) = cfg.zones.remove(old) else {
        return Err(format!("Zone {old:?} does not exist"));
    };
    zone.name = new.to_string();
    cfg.zones.insert(new.to_string(), zone);
    let rename_refs = |r: &mut Option<String>| {
        if r.as_deref() == Some(old) {
            *r = Some(new.to_string());
        }
    };
    for b in &mut cfg.bindings {
        rename_refs(&mut b.trigger.zone);
        rename_refs(&mut b.trigger.end_zone);
        if let Some(g) = b.trigger.gate.as_mut()
            && g.zone == old
        {
            g.zone = new.to_string();
        }
    }
    for sq in &mut cfg.sequences {
        for st in &mut sq.steps {
            rename_refs(&mut st.zone);
            rename_refs(&mut st.end_zone);
            if let Some(g) = st.gate.as_mut()
                && g.zone == old
            {
                g.zone = new.to_string();
            }
        }
    }
    for a in &mut cfg.axes {
        if a.zone == old {
            a.zone = new.to_string();
        }
    }
    for d in &mut cfg.docks {
        if d.zone == old {
            d.zone = new.to_string();
        }
    }
    Ok(())
}

fn zone_preview(ui: &mut egui::Ui, state: &mut UiState) {
    let (w_mm, h_mm) = (state.draft.device.width_mm, state.draft.device.height_mm);
    let aspect = (h_mm / w_mm.max(1.0)) as f32;
    let w = 300.0f32;
    let h = (w * aspect).clamp(120.0, 230.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, Color32::from_rgb(0x18, 0x18, 0x25));
    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.0_f32, Color32::from_rgb(0x45, 0x47, 0x5a)),
    );
    let names: Vec<String> = state.draft.zones.keys().cloned().collect();
    let mut select: Option<String> = None;
    for name in &names {
        let Some(zone) = state.draft.zones.get(name).cloned() else {
            continue;
        };
        let zr = Rect::from_min_size(
            Pos2::new(
                rect.min.x + zone.x as f32 * rect.width(),
                rect.min.y + zone.y as f32 * rect.height(),
            ),
            Vec2::new(
                (zone.w as f32 * rect.width()).max(4.0),
                (zone.h as f32 * rect.height()).max(4.0),
            ),
        );
        let active = state.active_zone.as_deref() == Some(name.as_str());
        painter.rect_filled(
            zr,
            2.0,
            Color32::from_rgba_unmultiplied(0x89, 0xb4, 0xfa, if active { 90 } else { 45 }),
        );
        painter.rect_stroke(
            zr,
            2.0,
            egui::Stroke::new(
                if active { 2.0_f32 } else { 1.0_f32 },
                Color32::from_rgb(0x89, 0xb4, 0xfa),
            ),
        );
        painter.text(
            zr.min + Vec2::new(3.0, 2.0),
            Align2::LEFT_TOP,
            name,
            egui::FontId::proportional(10.0),
            Color32::from_rgb(0xcd, 0xd6, 0xf4),
        );
        let body = ui.interact(
            zr.shrink2(Vec2::new(4.0, 4.0)),
            ui.id().with(("zone-body", name)),
            egui::Sense::click_and_drag(),
        );
        if body.dragged() {
            let d = body.drag_delta();
            if let Some(z) = state.draft.zones.get_mut(name) {
                z.x = (z.x + f64::from(d.x) / f64::from(rect.width()))
                    .clamp(0.0, (1.0 - z.w).max(0.0));
                z.y = (z.y + f64::from(d.y) / f64::from(rect.height()))
                    .clamp(0.0, (1.0 - z.h).max(0.0));
            }
        }
        if body.clicked() {
            select = Some(name.clone());
        }
        let handle = Rect::from_min_size(
            Pos2::new(zr.max.x - 9.0, zr.max.y - 9.0),
            Vec2::new(9.0, 9.0),
        );
        painter.rect_filled(handle, 2.0, Color32::from_rgb(0xb4, 0xbe, 0xfe));
        let hr = ui.interact(
            handle,
            ui.id().with(("zone-handle", name)),
            egui::Sense::drag(),
        );
        if hr.dragged() {
            let d = hr.drag_delta();
            if let Some(z) = state.draft.zones.get_mut(name) {
                z.w = (z.w + f64::from(d.x) / f64::from(rect.width())).clamp(0.01, 1.0 - z.x);
                z.h = (z.h + f64::from(d.y) / f64::from(rect.height())).clamp(0.01, 1.0 - z.y);
            }
        }
    }
    if let Some(s) = select {
        state.rename_buf = s.clone();
        state.active_zone = Some(s);
    }
}

fn page_device(ui: &mut egui::Ui, state: &mut UiState) {
    let zones = zone_options(&state.draft.zones);
    ui.heading("Device & Pad");
    ui.label("Select the touchpad and calibrate its coordinates.");
    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Selection mode:");
        let mut mode = state.draft.device.mode;
        egui::ComboBox::from_id_salt("dev-mode")
            .selected_text(match mode {
                crate::config::DeviceMode::Auto => "auto",
                crate::config::DeviceMode::All => "all",
                crate::config::DeviceMode::Name => "name",
                crate::config::DeviceMode::Path => "path",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut mode, crate::config::DeviceMode::Auto, "auto");
                ui.selectable_value(&mut mode, crate::config::DeviceMode::All, "all");
                ui.selectable_value(&mut mode, crate::config::DeviceMode::Name, "name");
                ui.selectable_value(&mut mode, crate::config::DeviceMode::Path, "path");
            });
        state.draft.device.mode = mode;
    });
    ui.horizontal(|ui| {
        ui.label("Name:");
        ui.add(egui::TextEdit::singleline(&mut state.draft.device.name).desired_width(360.0));
    });
    ui.horizontal(|ui| {
        ui.label("Path:");
        ui.add(egui::TextEdit::singleline(&mut state.draft.device.path).desired_width(360.0));
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut state.draft.device.swap_xy, "Swap XY");
        ui.checkbox(&mut state.draft.device.invert_x, "Invert X");
        ui.checkbox(&mut state.draft.device.invert_y, "Invert Y");
    });
    ui.horizontal(|ui| {
        ui.label("Fallback width mm:");
        ui.add(
            egui::DragValue::new(&mut state.draft.device.width_mm)
                .range(10.0..=500.0)
                .speed(1.0),
        );
        ui.label("height mm:");
        ui.add(
            egui::DragValue::new(&mut state.draft.device.height_mm)
                .range(10.0..=500.0)
                .speed(1.0),
        );
    });
    ui.separator();
    ui.heading("Pad map / zones");
    ui.label(
        "Drag a zone to move it; drag the bottom-right handle to resize. Percent fields are exact.",
    );
    ui.horizontal_top(|ui| {
        zone_preview(ui, state);
        ui.vertical(|ui| {
            ui.label("Zones");
            let names: Vec<String> = state.draft.zones.keys().cloned().collect();
            for name in &names {
                ui.horizontal(|ui| {
                    let active = state.active_zone.as_deref() == Some(name.as_str());
                    if ui.selectable_label(active, name).clicked() {
                        state.active_zone = Some(name.clone());
                        state.rename_buf = name.clone();
                    }
                    if traced_button(ui, &format!("delete-zone-{name}"), true, "delete") {
                        state.draft.zones.remove(name);
                        if state.active_zone.as_deref() == Some(name.as_str()) {
                            state.active_zone = None;
                        }
                    }
                });
                if state.active_zone.as_deref() == Some(name.as_str()) {
                    let mut commit_rename = false;
                    ui.horizontal(|ui| {
                        ui.label("Name:");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut state.rename_buf).desired_width(110.0),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            commit_rename = true;
                        }
                        if traced_button(ui, "rename-zone", true, "Rename") {
                            commit_rename = true;
                        }
                    });
                    if commit_rename && state.rename_buf != *name {
                        let new_name = state.rename_buf.trim().to_string();
                        match rename_zone(&mut state.draft, name, &new_name) {
                            Ok(()) => {
                                state.active_zone = Some(new_name.clone());
                                state.rename_buf = new_name;
                                state.status = Some(("Zone renamed".into(), true));
                            }
                            Err(e) => state.status = Some((e, false)),
                        }
                    }
                }
                if state.active_zone.as_deref() == Some(name.as_str())
                    && let Some(z) = state.draft.zones.get_mut(name)
                {
                    ui.horizontal(|ui| {
                        ui.label("x%");
                        ui.add(
                            egui::DragValue::new(&mut z.x)
                                .range(0.0..=1.0)
                                .speed(0.005)
                                .custom_formatter(|v, _| format!("{:.1}", v * 100.0)),
                        );
                        ui.label("y%");
                        ui.add(
                            egui::DragValue::new(&mut z.y)
                                .range(0.0..=1.0)
                                .speed(0.005)
                                .custom_formatter(|v, _| format!("{:.1}", v * 100.0)),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("w%");
                        ui.add(
                            egui::DragValue::new(&mut z.w)
                                .range(0.01..=1.0)
                                .speed(0.005)
                                .custom_formatter(|v, _| format!("{:.1}", v * 100.0)),
                        );
                        ui.label("h%");
                        ui.add(
                            egui::DragValue::new(&mut z.h)
                                .range(0.01..=1.0)
                                .speed(0.005)
                                .custom_formatter(|v, _| format!("{:.1}", v * 100.0)),
                        );
                    });
                }
            }
            if traced_button(ui, "add-zone", true, "Add zone") {
                let mut n = 1;
                let name = loop {
                    let c = format!("zone-{n}");
                    if !state.draft.zones.contains_key(&c) {
                        break c;
                    }
                    n += 1;
                };
                state.draft.zones.insert(
                    name.clone(),
                    Zone {
                        name: name.clone(),
                        x: 0.05,
                        y: 0.05,
                        w: 0.25,
                        h: 0.2,
                    },
                );
                state.rename_buf = name.clone();
                state.active_zone = Some(name);
            }
        });
    });
    let _ = zones;
}

fn page_engine(ui: &mut egui::Ui, state: &mut UiState) {
    ui.heading("Engine");
    ui.label("Recognition thresholds (millimetres, degrees, milliseconds).");
    ui.separator();
    let e = &mut state.draft.engine;
    egui::Grid::new("engine-grid")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label("Swipe threshold mm");
            ui.add(
                egui::DragValue::new(&mut e.swipe_threshold_mm)
                    .range(1.0..=200.0)
                    .speed(0.5),
            );
            ui.end_row();
            ui.label("Pinch threshold mm");
            ui.add(
                egui::DragValue::new(&mut e.pinch_threshold_mm)
                    .range(1.0..=100.0)
                    .speed(0.5),
            );
            ui.end_row();
            ui.label("Rotate threshold deg");
            ui.add(
                egui::DragValue::new(&mut e.rotate_threshold_deg)
                    .range(1.0..=180.0)
                    .speed(0.5),
            );
            ui.end_row();
            ui.label("Tap max ms");
            ui.add(egui::DragValue::new(&mut e.tap_max_ms).range(20..=2000));
            ui.end_row();
            ui.label("Tap slop mm");
            ui.add(
                egui::DragValue::new(&mut e.tap_slop_mm)
                    .range(0.5..=50.0)
                    .speed(0.1),
            );
            ui.end_row();
            ui.label("Hold ms");
            ui.add(
                egui::DragValue::new(&mut e.hold_ms)
                    .range(50..=5000)
                    .speed(10),
            );
            ui.end_row();
            ui.label("Hold slop mm");
            ui.add(
                egui::DragValue::new(&mut e.hold_slop_mm)
                    .range(0.5..=50.0)
                    .speed(0.1),
            );
            ui.end_row();
            ui.label("Gate anchor slop mm");
            ui.add(
                egui::DragValue::new(&mut e.gate_slop_mm)
                    .range(0.5..=50.0)
                    .speed(0.1),
            );
            ui.end_row();
            ui.label("Timeout ms (0 = off)");
            ui.add(
                egui::DragValue::new(&mut e.timeout_ms)
                    .range(0..=60000)
                    .speed(10),
            );
            ui.end_row();
        });
}

fn page_bindings(ui: &mut egui::Ui, state: &mut UiState) {
    ui.heading("Bindings");
    ui.label("A gesture that completes runs its shell command. Exact finger count beats wildcard; zones beat unconstrained.");
    ui.separator();
    let zones = zone_options(&state.draft.zones);
    let mut remove: Option<usize> = None;
    for (i, b) in state.draft.bindings.iter_mut().enumerate() {
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("Binding {}", i + 1));
                ui.label("Name:");
                ui.add(egui::TextEdit::singleline(&mut b.name).desired_width(160.0));
                if traced_button(ui, &format!("delete-binding-{i}"), true, "delete") {
                    remove = Some(i);
                }
            });
            trigger_controls(ui, &format!("bind-{i}"), &mut b.trigger, &zones);
            ui.horizontal(|ui| {
                ui.label("Command:");
                ui.add(
                    egui::TextEdit::singleline(&mut b.command)
                        .desired_width(560.0)
                        .code_editor(),
                );
            });
        });
    }
    if let Some(i) = remove {
        state.draft.bindings.remove(i);
    }
    if traced_button(ui, "add-binding", true, "Add binding") {
        let n = state.draft.bindings.len() + 1;
        state.draft.bindings.push(Binding {
            name: format!("binding-{n}"),
            trigger: Trigger {
                gesture: parse_gesture("3-finger-swipe-left").unwrap(),
                zone: None,
                end_zone: None,
                gate: None,
            },
            command: "true".into(),
        });
    }
}

fn page_sequences(ui: &mut egui::Ui, state: &mut UiState) {
    ui.heading("Sequences");
    ui.label("Two to six gestures performed in order. The next step must complete within window_ms of the previous one.");
    ui.separator();
    let zones = zone_options(&state.draft.zones);
    let mut remove_seq: Option<usize> = None;
    for (i, sq) in state.draft.sequences.iter_mut().enumerate() {
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("Sequence {}", i + 1));
                ui.label("Name:");
                ui.add(egui::TextEdit::singleline(&mut sq.name).desired_width(140.0));
                ui.label("Window ms:");
                ui.add(
                    egui::DragValue::new(&mut sq.window_ms)
                        .range(50..=10000)
                        .speed(10),
                );
                if traced_button(ui, &format!("delete-sequence-{i}"), true, "delete") {
                    remove_seq = Some(i);
                }
            });
            let mut remove_step: Option<usize> = None;
            let can_remove_step = sq.steps.len() > 2;
            for (j, st) in sq.steps.iter_mut().enumerate() {
                ui.horizontal_top(|ui| {
                    ui.label(format!("Step {}:", j + 1));
                    ui.vertical(|ui| {
                        trigger_controls(ui, &format!("seq-{i}-step-{j}"), st, &zones);
                    });
                    if can_remove_step
                        && traced_button(ui, &format!("remove-step-{i}-{j}"), true, "remove")
                    {
                        remove_step = Some(j);
                    }
                });
            }
            if let Some(j) = remove_step {
                sq.steps.remove(j);
            }
            if sq.steps.len() < 6 && traced_button(ui, &format!("add-step-{i}"), true, "Add step") {
                sq.steps.push(Trigger {
                    gesture: parse_gesture("4-finger-tap").unwrap(),
                    zone: None,
                    end_zone: None,
                    gate: None,
                });
            }
            ui.horizontal(|ui| {
                ui.label("Command:");
                ui.add(
                    egui::TextEdit::singleline(&mut sq.command)
                        .desired_width(500.0)
                        .code_editor(),
                );
            });
        });
    }
    if let Some(i) = remove_seq {
        state.draft.sequences.remove(i);
    }
    if traced_button(ui, "add-sequence", true, "Add sequence") {
        let n = state.draft.sequences.len() + 1;
        state.draft.sequences.push(Sequence {
            name: format!("sequence-{n}"),
            window_ms: 900,
            steps: vec![
                Trigger {
                    gesture: parse_gesture("4-finger-tap").unwrap(),
                    zone: None,
                    end_zone: None,
                    gate: None,
                },
                Trigger {
                    gesture: parse_gesture("3-finger-swipe-left").unwrap(),
                    zone: None,
                    end_zone: None,
                    gate: None,
                },
            ],
            command: "true".into(),
        });
    }
}

fn page_axes(ui: &mut egui::Ui, state: &mut UiState) {
    ui.heading("Axes");
    ui.label(
        "Continuous zone controls: absolute (position = value) or relative (movement = steps).",
    );
    ui.separator();
    let zones = zone_options(&state.draft.zones);
    let mut remove: Option<usize> = None;
    for (i, a) in state.draft.axes.iter_mut().enumerate() {
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("Axis {}", i + 1));
                ui.label("Name:");
                ui.add(egui::TextEdit::singleline(&mut a.name).desired_width(120.0));
                ui.label("Zone:");
                required_zone_combo(ui, &format!("axis-{i}-zone"), &mut a.zone, &zones);
                if traced_button(ui, &format!("delete-axis-{i}"), true, "delete") {
                    remove = Some(i);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Axis:");
                egui::ComboBox::from_id_salt(format!("axis-{i}-axis"))
                    .selected_text(a.axis.as_str())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut a.axis, AxisKind::X, "x");
                        ui.selectable_value(&mut a.axis, AxisKind::Y, "y");
                    });
                ui.label("Mode:");
                egui::ComboBox::from_id_salt(format!("axis-{i}-mode"))
                    .selected_text(a.mode.as_str())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut a.mode, AxisMode::Absolute, "absolute");
                        ui.selectable_value(&mut a.mode, AxisMode::Relative, "relative");
                    });
                ui.label("Fingers:");
                ui.add(egui::DragValue::new(&mut a.fingers).range(1..=5));
                ui.label("Hold ms:");
                ui.add(
                    egui::DragValue::new(&mut a.hold_ms)
                        .range(0..=5000)
                        .speed(10),
                );
            });
            ui.horizontal(|ui| {
                ui.label("Step %:");
                ui.add(
                    egui::DragValue::new(&mut a.step_pct)
                        .range(0.1..=50.0)
                        .speed(0.1),
                );
                ui.checkbox(&mut a.invert, "Invert");
                ui.checkbox(&mut a.overlay, "Show popup");
                ui.label("Label:");
                ui.add(egui::TextEdit::singleline(&mut a.label).desired_width(130.0));
            });
            ui.horizontal(|ui| {
                ui.label("Command:");
                ui.add(
                    egui::TextEdit::singleline(&mut a.command)
                        .desired_width(560.0)
                        .code_editor(),
                );
            });
        });
    }
    if let Some(i) = remove {
        state.draft.axes.remove(i);
    }
    if traced_button(ui, "add-axis", true, "Add axis") && !zones.is_empty() {
        let n = state.draft.axes.len() + 1;
        state.draft.axes.push(Axis {
            name: format!("axis-{n}"),
            zone: zones[0].clone(),
            axis: AxisKind::X,
            fingers: 1,
            hold_ms: 0,
            mode: AxisMode::Absolute,
            step_pct: 1.0,
            invert: false,
            label: format!("Axis {n}"),
            overlay: true,
            command: "true".into(),
        });
    }
}

fn page_docks(ui: &mut egui::Ui, state: &mut UiState) {
    ui.heading("Docks");
    ui.label("Pad-driven quick-actions dock: equal horizontal pad segments select items; full lift commits.");
    ui.separator();
    let zones = zone_options(&state.draft.zones);
    let mut remove: Option<usize> = None;
    for (i, d) in state.draft.docks.iter_mut().enumerate() {
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("Dock {}", i + 1));
                ui.label("Name:");
                ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(130.0));
                ui.label("Zone:");
                required_zone_combo(ui, &format!("dock-{i}-zone"), &mut d.zone, &zones);
                ui.label("Fingers:");
                ui.add(egui::DragValue::new(&mut d.fingers).range(1..=5));
                ui.label("Hold ms:");
                ui.add(
                    egui::DragValue::new(&mut d.hold_ms)
                        .range(0..=5000)
                        .speed(10),
                );
                if traced_button(ui, &format!("delete-dock-{i}"), true, "delete") {
                    remove = Some(i);
                }
            });
            let mut rm_item: Option<usize> = None;
            let can_remove_item = d.items.len() > 1;
            for (j, it) in d.items.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    if can_remove_item
                        && traced_button(ui, &format!("remove-item-{i}-{j}"), true, "remove")
                    {
                        rm_item = Some(j);
                    }
                    ui.label(format!("Item {}:", j + 1));
                    ui.label("Label:");
                    ui.add(egui::TextEdit::singleline(&mut it.label).desired_width(90.0));
                    ui.label("Command:");
                    ui.add(
                        egui::TextEdit::singleline(&mut it.command)
                            .desired_width(240.0)
                            .code_editor(),
                    );
                });
            }
            if let Some(j) = rm_item {
                d.items.remove(j);
            }
            if d.items.len() < 12 && traced_button(ui, &format!("add-item-{i}"), true, "Add item") {
                d.items.push(DockItem {
                    label: format!("Item {}", d.items.len() + 1),
                    command: "true".into(),
                });
            }
        });
    }
    if let Some(i) = remove {
        state.draft.docks.remove(i);
    }
    if traced_button(ui, "add-dock", true, "Add dock") && !zones.is_empty() {
        let n = state.draft.docks.len() + 1;
        state.draft.docks.push(Dock {
            name: format!("dock-{n}"),
            zone: zones[0].clone(),
            fingers: 3,
            hold_ms: 0,
            items: vec![DockItem {
                label: "Action".into(),
                command: "true".into(),
            }],
        });
    }
}

fn page_theme(ui: &mut egui::Ui, state: &mut UiState) {
    ui.heading("HUD Theme");
    ui.label("Quick-actions dock, axis popup, and pad map geometry and colours.");
    ui.separator();
    let h = &mut state.draft.hud;
    egui::Grid::new("hud-grid")
        .num_columns(2)
        .spacing([16.0, 6.0])
        .show(ui, |ui| {
            ui.label("Item width px");
            ui.add(
                egui::DragValue::new(&mut h.item_width)
                    .range(48.0..=400.0)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label("Item height px");
            ui.add(
                egui::DragValue::new(&mut h.item_height)
                    .range(24.0..=120.0)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label("Item gap px");
            ui.add(
                egui::DragValue::new(&mut h.item_gap)
                    .range(0.0..=64.0)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label("Padding px");
            ui.add(
                egui::DragValue::new(&mut h.padding)
                    .range(0.0..=64.0)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label("Margin top px");
            ui.add(
                egui::DragValue::new(&mut h.margin_top)
                    .range(0.0..=400.0)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label("Corner radius px");
            ui.add(
                egui::DragValue::new(&mut h.corner_radius)
                    .range(0.0..=64.0)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label("Font size px");
            ui.add(
                egui::DragValue::new(&mut h.font_size)
                    .range(9.0..=48.0)
                    .speed(1.0),
            );
            ui.end_row();
        });
    ui.separator();
    color_row(ui, "Background", &mut h.background);
    color_row(ui, "Surface", &mut h.surface);
    color_row(ui, "Border", &mut h.border);
    color_row(ui, "Text", &mut h.text);
    color_row(ui, "Accent", &mut h.accent);
    color_row(ui, "Accent text", &mut h.accent_text);
}

fn page_raw(ui: &mut egui::Ui, state: &mut UiState) {
    ui.heading("Raw TOML");
    ui.label("Effective canonical TOML for the current draft. Edit and load to replace the draft; Apply/Save validates with the normal parser.");
    ui.separator();
    egui::ScrollArea::vertical()
        .max_height(380.0)
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut state.raw_text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(18),
            );
        });
    if traced_button(ui, "raw-load", true, "Load raw TOML into draft") {
        match Config::parse(&state.raw_text) {
            Ok(cfg) => {
                state.draft = cfg;
                state.raw_text = state.draft_toml();
                state.status = Some(("Raw TOML loaded into draft".into(), true));
            }
            Err(e) => state.status = Some((format!("Raw TOML error: {e}"), false)),
        }
    }
}

fn perform_confirm(state: &mut UiState, action: Confirm, actions: &mut Vec<UiAction>) {
    match action {
        Confirm::Reload => state.do_reload(),
        Confirm::Reset => state.do_reset(),
        Confirm::Close => state.close = true,
    }
    state.confirm = None;
    let _ = actions;
}

#[cfg(test)]
mod test_support {
    use egui::Rect;
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static RECTS: RefCell<HashMap<String, Rect>> = RefCell::new(HashMap::new());
    }
    pub(super) fn clear() {
        RECTS.with(|r| r.borrow_mut().clear());
    }
    pub(super) fn record(name: &str, rect: Rect) {
        RECTS.with(|r| {
            r.borrow_mut().insert(name.to_string(), rect);
        });
    }
    pub(super) fn get(name: &str) -> Option<Rect> {
        RECTS.with(|r| r.borrow().get(name).copied())
    }
}

fn trace(name: &str, rect: egui::Rect) {
    #[cfg(test)]
    test_support::record(name, rect);
    // QA-only hook: inert unless explicitly enabled for private-Xvfb/xdotool tests.
    if std::env::var_os("TOUCHPAD_TOOLKIT_UI_TRACE").is_some() {
        eprintln!(
            "UI_RECT {} {:.1} {:.1} {:.1} {:.1}",
            name,
            rect.min.x,
            rect.min.y,
            rect.width(),
            rect.height()
        );
    }
}

fn traced_button(ui: &mut egui::Ui, name: &str, enabled: bool, text: &str) -> bool {
    let resp = ui.add_enabled(enabled, egui::Button::new(text));
    trace(name, resp.rect);
    resp.clicked()
}

fn draw_ui(ctx: &Context, state: &mut UiState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    // Refresh raw view when entering the Raw page.
    if state.page == Page::Raw && state.last_page != Page::Raw {
        state.raw_text = state.draft_toml();
    }
    state.last_page = state.page;

    egui::SidePanel::left("nav")
        .exact_width(170.0)
        .resizable(false)
        .show(ctx, |ui| {
            ui.add_space(10.0);
            ui.heading("Touchpad Toolkit");
            ui.label("Settings");
            ui.add_space(10.0);
            for (p, name, label) in [
                (Page::Device, "nav-device", "Device & Pad"),
                (Page::Engine, "nav-engine", "Engine"),
                (Page::Bindings, "nav-bindings", "Bindings"),
                (Page::Sequences, "nav-sequences", "Sequences"),
                (Page::Axes, "nav-axes", "Axes"),
                (Page::Docks, "nav-docks", "Docks"),
                (Page::Theme, "nav-theme", "HUD Theme"),
                (Page::Raw, "nav-raw", "Raw TOML"),
            ] {
                let resp = ui.selectable_label(state.page == p, label);
                trace(name, resp.rect);
                if resp.clicked() {
                    state.page = p;
                }
            }
            ui.add_space(12.0);
            ui.label(format!("Config:\n{}", state.path.display()));
        });

    let draft_toml = state.draft_toml();
    let draft_valid = Config::parse(&draft_toml);
    let dirty = draft_toml != state.saved_toml;
    let apply_enabled = state.apply_enabled();
    let valid = draft_valid.is_ok();

    egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let pill = if dirty {
                "Unsaved changes"
            } else if apply_enabled {
                "Saved, not applied"
            } else {
                "No unsaved changes"
            };
            ui.label(
                egui::RichText::new(pill)
                    .strong()
                    .color(if dirty || apply_enabled {
                        Color32::from_rgb(0xf9, 0xe2, 0xaf)
                    } else {
                        Color32::from_rgb(0xa6, 0xe3, 0xa1)
                    }),
            );
            if let Some((msg, ok)) = &state.status {
                ui.separator();
                ui.label(egui::RichText::new(msg).color(if *ok {
                    Color32::from_rgb(0xa6, 0xe3, 0xa1)
                } else {
                    Color32::from_rgb(0xf3, 0x8b, 0xa8)
                }));
            } else if let Err(e) = &draft_valid {
                ui.separator();
                ui.label(
                    egui::RichText::new(format!("Invalid: {e}"))
                        .color(Color32::from_rgb(0xf3, 0x8b, 0xa8)),
                );
            }
        });
        ui.horizontal(|ui| {
            let save_apply = ui.add_enabled(
                valid,
                egui::Button::new("Save & Apply").fill(Color32::from_rgb(0x89, 0xb4, 0xfa)),
            );
            trace("save-apply", save_apply.rect);
            if save_apply.clicked() {
                match state.save_and_apply() {
                    Ok(cfg) => actions.push(UiAction::Apply(Box::new(cfg))),
                    Err(e) => state.status = Some((e, false)),
                }
            }
            let apply_resp = ui.add_enabled(valid && apply_enabled, egui::Button::new("Apply"));
            trace("apply", apply_resp.rect);
            if apply_resp.clicked() {
                match state.apply_draft() {
                    Ok(cfg) => actions.push(UiAction::Apply(Box::new(cfg))),
                    Err(e) => state.status = Some((e, false)),
                }
            }
            if traced_button(ui, "close", true, "Close") {
                state.confirm = if state.dirty() {
                    Some(Confirm::Close)
                } else {
                    state.close = true;
                    None
                };
            }
            if traced_button(ui, "reload", true, "Reload from file") {
                if state.dirty() {
                    state.confirm = Some(Confirm::Reload);
                } else {
                    state.do_reload();
                }
            }
            if traced_button(ui, "reset", true, "Reset defaults") {
                if state.dirty() {
                    state.confirm = Some(Confirm::Reset);
                } else {
                    state.do_reset();
                }
            }
            let auto_resp = ui.checkbox(&mut state.auto_save, "Auto save");
            trace("auto-save", auto_resp.rect);
        });
    });

    egui::CentralPanel::default().show(ctx, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match state.page {
                Page::Device => page_device(ui, state),
                Page::Engine => page_engine(ui, state),
                Page::Bindings => page_bindings(ui, state),
                Page::Sequences => page_sequences(ui, state),
                Page::Axes => page_axes(ui, state),
                Page::Docks => page_docks(ui, state),
                Page::Theme => page_theme(ui, state),
                Page::Raw => page_raw(ui, state),
            });
    });

    if let Some(confirm) = state.confirm {
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("You have unsaved changes to the configuration.");
                ui.horizontal(|ui| {
                    if traced_button(ui, "keep-editing", true, "Keep editing") {
                        state.confirm = None;
                    }
                    let label = match confirm {
                        Confirm::Reload => "Discard and reload",
                        Confirm::Reset => "Discard and reset",
                        Confirm::Close => "Discard and close",
                    };
                    if traced_button(ui, "confirm", true, label) {
                        perform_confirm(state, confirm, &mut actions);
                    }
                });
            });
    }

    // Auto-save valid, dirty drafts without applying them to the running session.
    state.auto_save_if_enabled();
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keysym_mapping_covers_text_and_navigation() {
        assert_eq!(keysym_to_char(0x20), Some(' '));
        assert_eq!(keysym_to_char(b'#'.into()), Some('#'));
        assert_eq!(keysym_to_egui_key(0xff08), Some(Key::Backspace));
        assert_eq!(keysym_to_egui_key(0xff0d), Some(Key::Enter));
        assert_eq!(keysym_to_egui_key(0xff1b), Some(Key::Escape));
        assert_eq!(keysym_to_egui_key(0xff51), Some(Key::ArrowLeft));
        assert_eq!(keysym_to_egui_key(0xff9f), Some(Key::Delete));
        assert_eq!(keysym_to_egui_key(0x61), Key::from_name("a"));
    }

    #[test]
    fn state_reload_reset_apply_and_confirm_semantics() {
        let dir = std::env::temp_dir().join(format!(
            "tpt-ui-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config::parse(Config::template()).unwrap();
        fs::write(&path, cfg.to_toml_string().unwrap()).unwrap();
        let mut st = UiState::new(&path, &cfg);
        assert!(!st.dirty() && !st.apply_enabled());
        // Edit a field → dirty, apply enabled, validation passes.
        st.draft.engine.hold_ms = 600;
        assert!(st.dirty() && st.apply_enabled() && st.validated().is_ok());
        // Close request with dirty draft asks for confirmation.
        st.request_close();
        assert_eq!(st.confirm, Some(Confirm::Close));
        assert!(!st.close);
        st.confirm = None;
        // Reload from file discards draft.
        st.do_reload();
        assert_eq!(st.draft.engine.hold_ms, 500);
        assert!(!st.dirty() && !st.apply_enabled());
        // Reset defaults loads template.
        st.draft.engine.hold_ms = 900;
        st.do_reset();
        assert_eq!(st.draft.engine.hold_ms, 500);
        assert!(!st.dirty());
        // Invalid draft roundtrip fails (empty command).
        st.draft.bindings[0].command = "   ".into();
        assert!(st.validated().is_err());
        assert!(st.apply_enabled());
        // Restoring validity.
        st.do_reset();
        assert!(st.validated().is_ok());
        // Confirm close when clean does not ask; direct close.
        st.request_close();
        assert!(st.close);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn zone_rename_updates_references_and_rejects_bad_names() {
        let mut cfg = Config::parse(Config::template()).unwrap();
        cfg.axes.push(Axis {
            name: "a".into(),
            zone: "top-edge".into(),
            axis: AxisKind::X,
            fingers: 1,
            hold_ms: 0,
            mode: AxisMode::Absolute,
            step_pct: 1.0,
            invert: false,
            label: "A".into(),
            overlay: false,
            command: "true".into(),
        });
        cfg.sequences.push(Sequence {
            name: "s".into(),
            window_ms: 500,
            command: "true".into(),
            steps: vec![
                Trigger {
                    gesture: parse_gesture("4-finger-tap").unwrap(),
                    zone: Some("top-edge".into()),
                    end_zone: None,
                    gate: None,
                },
                Trigger {
                    gesture: parse_gesture("3-finger-swipe-left").unwrap(),
                    zone: None,
                    end_zone: None,
                    gate: Some(GateConstraint {
                        zone: "top-edge".into(),
                        fingers: 1,
                    }),
                },
            ],
        });
        rename_zone(&mut cfg, "top-edge", "edge-top").unwrap();
        assert!(!cfg.zones.contains_key("top-edge"));
        let z = &cfg.zones["edge-top"];
        assert_eq!(z.name, "edge-top");
        assert_eq!(cfg.docks[0].zone, "edge-top");
        assert_eq!(cfg.axes[0].zone, "edge-top");
        assert_eq!(cfg.sequences[0].steps[0].zone.as_deref(), Some("edge-top"));
        assert_eq!(
            cfg.sequences[0].steps[1].gate.as_ref().unwrap().zone,
            "edge-top"
        );
        // Cycles back through roundtrip validation.
        assert!(cfg.validated_for_test());
        assert!(rename_zone(&mut cfg, "edge-top", "bad name").is_err());
        assert!(rename_zone(&mut cfg, "edge-top", "edge-top").is_ok());
        rename_zone(&mut cfg, "top-edge", "x").unwrap_err();
    }

    trait ValidateForTest {
        fn validated_for_test(&self) -> bool;
    }
    impl ValidateForTest for Config {
        fn validated_for_test(&self) -> bool {
            self.validate_roundtrip().is_ok()
        }
    }

    #[test]
    fn save_apply_autosave_and_reset_file_semantics() {
        let dir = std::env::temp_dir().join(format!(
            "tpt-ui-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config::parse(Config::template()).unwrap();
        fs::write(&path, cfg.to_toml_string().unwrap()).unwrap();
        let mut st = UiState::new(&path, &cfg);
        // Apply without save: updates applied/draft, does not write file or change saved snapshot.
        st.draft.engine.hold_ms = 650;
        let applied = st.apply_draft().unwrap();
        assert_eq!(applied.engine.hold_ms, 650);
        assert!(!st.apply_enabled() && st.draft.engine.hold_ms == st.applied.engine.hold_ms);
        assert!(!st.apply_enabled());
        assert!(st.dirty());
        assert!(fs::read_to_string(&path).unwrap().contains("hold_ms = 500"));
        // Save & Apply writes canonical TOML and clears dirty/apply.
        let _ = st.save_and_apply().unwrap();
        assert!(!st.dirty() && !st.apply_enabled());
        let on_disk = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(on_disk.engine.hold_ms, 650);
        // Auto save writes valid edits without applying them.
        st.auto_save = true;
        st.draft.engine.hold_ms = 700;
        st.auto_save_if_enabled();
        assert!(!st.dirty(), "auto-save should mark saved");
        assert!(st.apply_enabled(), "auto-save must not apply");
        assert_eq!(st.applied.engine.hold_ms, 650);
        let on_disk = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(on_disk.engine.hold_ms, 700);
        // Invalid drafts block auto-save and leave the file unchanged.
        st.draft.bindings[0].command = " ".into();
        st.auto_save_if_enabled();
        assert!(st.dirty());
        let on_disk = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(on_disk.engine.hold_ms, 700);
        // Reset loads template into draft, not applied (auto-save writes defaults when enabled).
        st.auto_save = false;
        st.do_reset();
        assert_eq!(st.draft.engine.hold_ms, 500);
        assert_eq!(st.applied.engine.hold_ms, 650);
        assert!(st.apply_enabled());
        fs::remove_dir_all(&dir).unwrap();
    }

    fn raw_input(events: Vec<EguiEvent>, time: f64) -> RawInput {
        let size = Vec2::new(820.0, 640.0);
        RawInput {
            viewport_id: ViewportId::ROOT,
            viewports: std::iter::once((
                ViewportId::ROOT,
                egui::ViewportInfo {
                    native_pixels_per_point: Some(1.0),
                    inner_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                },
            ))
            .collect(),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            max_texture_side: Some(2048),
            time: Some(time),
            predicted_dt: 1.0 / 60.0,
            modifiers: Modifiers::NONE,
            events,
            hovered_files: Vec::new(),
            dropped_files: Vec::new(),
            focused: true,
            system_theme: Some(egui::Theme::Dark),
        }
    }

    fn frame(
        ctx: &Context,
        state: &mut UiState,
        events: Vec<EguiEvent>,
        time: f64,
    ) -> Vec<UiAction> {
        test_support::clear();
        let mut actions = Vec::new();
        let _ = ctx.run(raw_input(events, time), |ctx| {
            actions = draw_ui(ctx, state);
        });
        actions
    }

    fn click_named(
        ctx: &Context,
        state: &mut UiState,
        time: &mut f64,
        name: &str,
    ) -> Vec<UiAction> {
        frame(ctx, state, vec![], *time);
        let rect =
            test_support::get(name).unwrap_or_else(|| panic!("widget {name:?} not recorded"));
        let pos = rect.center();
        *time += 0.02;
        let _ = frame(ctx, state, vec![EguiEvent::PointerMoved(pos)], *time);
        *time += 0.02;
        let _ = frame(
            ctx,
            state,
            vec![EguiEvent::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
            *time,
        );
        *time += 0.02;
        frame(
            ctx,
            state,
            vec![EguiEvent::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            *time,
        )
    }

    #[test]
    fn headless_ui_click_flows_nav_reload_save_apply_reset_autosave_close() {
        let dir = std::env::temp_dir().join(format!(
            "tpt-ui-clicks-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config::parse(Config::template()).unwrap();
        fs::write(&path, cfg.to_toml_string().unwrap()).unwrap();
        let mut st = UiState::new(&path, &cfg);
        let ctx = Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        let mut t = 0.0f64;
        let _ = frame(&ctx, &mut st, vec![], t);

        // Sidebar page navigation.
        let _ = click_named(&ctx, &mut st, &mut t, "nav-engine");
        assert_eq!(st.page, Page::Engine);
        let _ = click_named(&ctx, &mut st, &mut t, "nav-device");
        assert_eq!(st.page, Page::Device);

        // Dirty Reload prompts; Keep editing preserves draft.
        st.draft.engine.hold_ms = 640;
        let _ = click_named(&ctx, &mut st, &mut t, "reload");
        assert_eq!(st.confirm, Some(Confirm::Reload));
        let _ = click_named(&ctx, &mut st, &mut t, "keep-editing");
        assert_eq!(st.confirm, None);
        assert_eq!(st.draft.engine.hold_ms, 640);
        // Confirm discard+reload reads file.
        let _ = click_named(&ctx, &mut st, &mut t, "reload");
        let _ = click_named(&ctx, &mut st, &mut t, "confirm");
        assert_eq!(st.draft.engine.hold_ms, 500);
        assert!(!st.dirty());

        // Save & Apply click writes file and emits Apply action.
        st.draft.engine.hold_ms = 640;
        let acts = click_named(&ctx, &mut st, &mut t, "save-apply");
        assert!(
            matches!(acts.as_slice(), [UiAction::Apply(cfg)] if cfg.engine.hold_ms == 640),
            "{acts:?}"
        );
        assert_eq!(
            Config::parse(&fs::read_to_string(&path).unwrap())
                .unwrap()
                .engine
                .hold_ms,
            640
        );
        assert!(!st.dirty() && !st.apply_enabled());

        // Apply click emits Apply but does not write.
        st.draft.engine.hold_ms = 700;
        let acts = click_named(&ctx, &mut st, &mut t, "apply");
        assert!(matches!(acts.as_slice(), [UiAction::Apply(cfg)] if cfg.engine.hold_ms == 700));
        assert_eq!(
            Config::parse(&fs::read_to_string(&path).unwrap())
                .unwrap()
                .engine
                .hold_ms,
            640
        );
        assert!(st.dirty() && !st.apply_enabled());

        // Reset (draft/applied 700 vs saved 640 -> dirty) prompts; confirm loads defaults.
        let _ = click_named(&ctx, &mut st, &mut t, "reset");
        assert_eq!(st.confirm, Some(Confirm::Reset));
        let _ = click_named(&ctx, &mut st, &mut t, "confirm");
        assert_eq!(st.draft.engine.hold_ms, 500);
        assert_eq!(st.applied.engine.hold_ms, 700);

        // Auto save toggle writes valid edit without applying.
        st.draft.engine.hold_ms = 710;
        let _ = click_named(&ctx, &mut st, &mut t, "auto-save");
        assert!(st.auto_save);
        let _ = frame(&ctx, &mut st, vec![], t);
        assert_eq!(
            Config::parse(&fs::read_to_string(&path).unwrap())
                .unwrap()
                .engine
                .hold_ms,
            710
        );
        assert_eq!(st.applied.engine.hold_ms, 700, "auto-save must not apply");
        assert!(st.apply_enabled());

        // Dirty Close asks for confirmation; confirm emits Close.
        st.auto_save = false;
        st.draft.engine.hold_ms = 720;
        let _ = click_named(&ctx, &mut st, &mut t, "close");
        assert_eq!(st.confirm, Some(Confirm::Close));
        assert!(!st.close);
        let _ = click_named(&ctx, &mut st, &mut t, "confirm");
        assert!(st.close);
        assert_eq!(st.confirm, None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn headless_ui_edit_buttons_for_every_page_and_raw_load() {
        let dir = std::env::temp_dir().join(format!(
            "tpt-ui-pages-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config::parse("[zones]\ntop-edge = { rect = [0, 0, 100, 12] }\n").unwrap();
        fs::write(&path, cfg.to_toml_string().unwrap()).unwrap();
        let mut st = UiState::new(&path, &cfg);
        let ctx = Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        let mut t = 0.0f64;
        let _ = frame(&ctx, &mut st, vec![], t);

        // Bindings add/delete.
        let _ = click_named(&ctx, &mut st, &mut t, "nav-bindings");
        assert_eq!(st.page, Page::Bindings);
        let _ = click_named(&ctx, &mut st, &mut t, "add-binding");
        assert_eq!(st.draft.bindings.len(), 1);
        assert_eq!(st.draft.bindings[0].name, "binding-1");
        let _ = click_named(&ctx, &mut st, &mut t, "delete-binding-0");
        assert!(st.draft.bindings.is_empty());

        // Sequences add/delete + steps add/remove.
        let _ = click_named(&ctx, &mut st, &mut t, "nav-sequences");
        assert_eq!(st.page, Page::Sequences);
        let _ = click_named(&ctx, &mut st, &mut t, "add-sequence");
        assert_eq!(st.draft.sequences.len(), 1);
        assert_eq!(st.draft.sequences[0].steps.len(), 2);
        let _ = click_named(&ctx, &mut st, &mut t, "add-step-0");
        assert_eq!(st.draft.sequences[0].steps.len(), 3);
        let _ = click_named(&ctx, &mut st, &mut t, "remove-step-0-2");
        assert_eq!(st.draft.sequences[0].steps.len(), 2);
        let _ = click_named(&ctx, &mut st, &mut t, "delete-sequence-0");
        assert!(st.draft.sequences.is_empty());

        // Axes add/delete (uses existing zone).
        let _ = click_named(&ctx, &mut st, &mut t, "nav-axes");
        assert_eq!(st.page, Page::Axes);
        let _ = click_named(&ctx, &mut st, &mut t, "add-axis");
        assert_eq!(st.draft.axes.len(), 1);
        assert_eq!(st.draft.axes[0].zone, "top-edge");
        let _ = click_named(&ctx, &mut st, &mut t, "delete-axis-0");
        assert!(st.draft.axes.is_empty());

        // Docks add/delete, items add/remove.
        let _ = click_named(&ctx, &mut st, &mut t, "nav-docks");
        assert_eq!(st.page, Page::Docks);
        let _ = click_named(&ctx, &mut st, &mut t, "add-dock");
        assert_eq!(st.draft.docks.len(), 1);
        assert_eq!(st.draft.docks[0].items.len(), 1);
        let _ = click_named(&ctx, &mut st, &mut t, "add-item-0");
        assert_eq!(st.draft.docks[0].items.len(), 2);
        let _ = click_named(&ctx, &mut st, &mut t, "remove-item-0-1");
        assert_eq!(st.draft.docks[0].items.len(), 1);
        let _ = click_named(&ctx, &mut st, &mut t, "delete-dock-0");
        assert!(st.draft.docks.is_empty());

        // Device zones add/delete via pad-map page.
        let _ = click_named(&ctx, &mut st, &mut t, "nav-device");
        assert_eq!(st.page, Page::Device);
        let _ = click_named(&ctx, &mut st, &mut t, "add-zone");
        assert_eq!(st.draft.zones.len(), 2);
        assert!(st.draft.zones.contains_key("zone-1"));
        let _ = click_named(&ctx, &mut st, &mut t, "delete-zone-zone-1");
        assert_eq!(st.draft.zones.len(), 1);
        assert!(!st.draft.zones.contains_key("zone-1"));

        // Raw TOML page: load valid draft, reject invalid without touching draft.
        let _ = click_named(&ctx, &mut st, &mut t, "nav-raw");
        assert_eq!(st.page, Page::Raw);
        // One layout frame lets the Raw page refresh its text from the draft before editing.
        let _ = frame(&ctx, &mut st, vec![], t);
        let mut edited = st.draft.clone();
        edited.engine.hold_ms = 777;
        st.raw_text = edited.to_toml_string().unwrap();
        let _ = click_named(&ctx, &mut st, &mut t, "raw-load");
        assert_eq!(st.draft.engine.hold_ms, 777);
        let before = st.draft.clone();
        st.raw_text = "not = valid = toml".into();
        let _ = click_named(&ctx, &mut st, &mut t, "raw-load");
        assert_eq!(st.draft, before);
        assert!(
            st.status
                .as_ref()
                .is_some_and(|(m, ok)| !*ok && m.contains("Raw TOML error"))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn config_roundtrip_serialization_is_stable() {
        let cfg = Config::parse(Config::template()).unwrap();
        let text = cfg.to_toml_string().unwrap();
        let back = Config::parse(&text).unwrap();
        assert_eq!(back, cfg);
        assert_eq!(back.to_toml_string().unwrap(), text);
    }
}
