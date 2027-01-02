//! Graphical configuration editor (tray Configure…): managed X11/EGL window with
//! direct egui 0.29.1. No eframe/GTK/winit/extra event loop.

use std::collections::BTreeMap;
use std::fs;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::widgets::text_edit::TextEditState;
use egui::{
    Align2, Color32, Context, Event as EguiEvent, FontFamily, FontId, FullOutput, Id, ImeEvent,
    Key, Layout, Margin, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, Response,
    RichText, Sense, Stroke, TextStyle, Ui, Vec2, ViewportId,
};
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event::*;
use x11rb::protocol::xproto::{
    self, ConnectionExt as _, CreateWindowAux, EventMask, KeyButMask, PropMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use crate::config::{
    Axis, AxisAction, AxisKind, AxisMode, AxisOnLeave, Binding, Config, Dock, DockItem, Sequence,
    Trigger,
};
use crate::gesture::{Direction, GateConstraint, Gesture, GestureKind, PinchMotion, parse_gesture};
use crate::gl::egl::EglContext;
use crate::hud::painter::{EguiPainter, parse_hex_color};
use crate::xim::{KeyInput, XimClient};
use crate::zones::Zone;

const TITLE: &str = "Touchpad Toolkit Settings";
const WM_CLASS_VALUE: &[u8] = b"touchpad-toolkit\0TouchpadToolkit\0";
const DEFAULT_W: u16 = 820;
const DEFAULT_H: u16 = 640;
const MIN_W: i32 = 800;
const MIN_H: i32 = 520;
const SIDEBAR_W: f32 = 184.0;
// Compact form grid: left label column; text fields stretch to the right edge,
// while fixed controls (combos/numbers/buttons) use one width and are right-aligned.
const FORM_LABEL_W: f32 = 150.0;
const CONTROL_H: f32 = 30.0;
const FIXED_W: f32 = 124.0;
const ROW_GAP: f32 = 4.0;
const FOOTER_H: f32 = 48.0;

// Catppuccin Mocha palette with lavender accent (matches HUD/tray defaults).
const COL_BASE: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x2e);
const COL_MANTLE: Color32 = Color32::from_rgb(0x18, 0x18, 0x25);
const COL_CARD: Color32 = Color32::from_rgb(0x24, 0x27, 0x3a);
const COL_SURFACE0: Color32 = Color32::from_rgb(0x31, 0x32, 0x44);
const COL_SURFACE1: Color32 = Color32::from_rgb(0x45, 0x47, 0x5a);
const COL_TEXT: Color32 = Color32::from_rgb(0xcd, 0xd6, 0xf4);
const COL_SUBTEXT: Color32 = Color32::from_rgb(0xa6, 0xad, 0xc8);
const COL_ACCENT: Color32 = Color32::from_rgb(0xb4, 0xbe, 0xfe);
const COL_ACCENT_HOVER: Color32 = Color32::from_rgb(0xc6, 0xcf, 0xf5);
const COL_GREEN: Color32 = Color32::from_rgb(0xa6, 0xe3, 0xa1);
const COL_YELLOW: Color32 = Color32::from_rgb(0xf9, 0xe2, 0xaf);
const COL_RED: Color32 = Color32::from_rgb(0xf3, 0x8b, 0xa8);
const COL_CRUST: Color32 = Color32::from_rgb(0x11, 0x11, 0x1b);
// Opaque dark lavender fill for inactive zones in the pad editor: overlapping
// translucent fills used to stack lighter and wash out light labels.
const COL_ZONE_IDLE: Color32 = Color32::from_rgb(0x35, 0x39, 0x58);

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

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::Device => "Device & Pad",
            Self::Engine => "Engine",
            Self::Bindings => "Bindings",
            Self::Sequences => "Sequences",
            Self::Axes => "Axes",
            Self::Docks => "Docks",
            Self::Theme => "HUD Theme",
            Self::Raw => "Raw TOML",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Engine => "engine",
            Self::Bindings => "bindings",
            Self::Sequences => "sequences",
            Self::Axes => "axes",
            Self::Docks => "docks",
            Self::Theme => "theme",
            Self::Raw => "raw",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Device => {
                "Select the touchpad, calibrate its coordinates, and shape touch zones on a live pad map."
            }
            Self::Engine => {
                "Recognition thresholds and timing. Distances are millimetres, angles degrees, times milliseconds."
            }
            Self::Bindings => {
                "One completed gesture runs one shell command. Exact finger counts beat wildcards; zones beat unconstrained triggers."
            }
            Self::Sequences => {
                "Chain two to six gestures in order within a time window; the final step's command runs once."
            }
            Self::Axes => {
                "Continuous zone controls that dispatch shell commands with value placeholders."
            }
            Self::Docks => {
                "Pad-driven quick-actions dock: pad position selects an item; lifting all fingers commits it."
            }
            Self::Theme => {
                "HUD geometry, pad-map placement, and Catppuccin Mocha colours with lavender accent."
            }
            Self::Raw => {
                "Edit canonical TOML directly, then load it into the draft. Apply/Save validates with the normal parser."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Reload,
    Reset,
    Close,
}

impl Confirm {
    fn prompt(self) -> &'static str {
        match self {
            Self::Reload => "Reload from file and discard draft changes?",
            Self::Reset => "Replace the draft with defaults?",
            Self::Close => "Close without applying unsaved changes?",
        }
    }

    fn confirm_label(self) -> &'static str {
        match self {
            Self::Reload => "Discard & reload",
            Self::Reset => "Reset defaults",
            Self::Close => "Discard & close",
        }
    }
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
    focus_text: Option<Id>,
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
            focus_text: None,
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

fn ui_style() -> egui::Style {
    let mut style = egui::Style::default();
    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.override_text_color = None;
    visuals.window_fill = COL_BASE;
    visuals.window_stroke = Stroke::new(1.0_f32, COL_SURFACE1);
    visuals.window_rounding = 0.0.into();
    visuals.menu_rounding = 0.0.into();
    visuals.panel_fill = COL_BASE;
    visuals.extreme_bg_color = COL_CRUST;
    visuals.faint_bg_color = COL_CARD;
    visuals.code_bg_color = COL_CRUST;
    visuals.hyperlink_color = COL_ACCENT;
    visuals.warn_fg_color = COL_YELLOW;
    visuals.error_fg_color = COL_RED;
    visuals.selection.bg_fill = COL_ACCENT;
    visuals.selection.stroke = Stroke::new(1.0_f32, COL_CRUST);
    visuals.widgets.noninteractive.bg_fill = COL_BASE;
    visuals.widgets.noninteractive.weak_bg_fill = COL_BASE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, COL_SURFACE1);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, COL_TEXT);
    visuals.widgets.noninteractive.rounding = 0.0.into();
    visuals.widgets.inactive.bg_fill = COL_SURFACE0;
    visuals.widgets.inactive.weak_bg_fill = COL_SURFACE0;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, COL_SURFACE1);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, COL_TEXT);
    visuals.widgets.inactive.rounding = 0.0.into();
    visuals.widgets.hovered.bg_fill = COL_SURFACE1;
    visuals.widgets.hovered.weak_bg_fill = COL_SURFACE1;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, COL_ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, COL_TEXT);
    visuals.widgets.hovered.rounding = 0.0.into();
    visuals.widgets.active.bg_fill = COL_ACCENT;
    visuals.widgets.active.weak_bg_fill = COL_ACCENT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, COL_ACCENT_HOVER);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, COL_CRUST);
    visuals.widgets.active.rounding = 0.0.into();
    visuals.widgets.open.bg_fill = COL_SURFACE1;
    visuals.widgets.open.weak_bg_fill = COL_SURFACE1;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, COL_ACCENT);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, COL_TEXT);
    visuals.widgets.open.rounding = 0.0.into();
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(8.0, 4.0);
    style.spacing.button_padding = Vec2::new(8.0, 4.0);
    style.spacing.interact_size = Vec2::new(FIXED_W, CONTROL_H);
    style.spacing.icon_width = 16.0;
    style.spacing.icon_width_inner = 10.0;
    style.spacing.icon_spacing = 8.0;
    style.spacing.slider_width = 132.0;
    style.spacing.slider_rail_height = 6.0;
    style.spacing.combo_width = 120.0;
    style.spacing.text_edit_width = 210.0;
    style.spacing.window_margin = Margin::same(16.0);
    style.spacing.menu_margin = Margin::same(8.0);
    style.animation_time = 0.12;
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(21.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.0, FontFamily::Monospace),
    );
    style
}

fn apply_ui_theme(ctx: &Context) {
    ctx.set_style(ui_style());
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
    } else if (0x0100_0000..=0x0110_ffff).contains(&keysym) {
        char::from_u32(keysym & 0x00ff_ffff)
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

fn modifiers_from_xlib_state(state: u32) -> Modifiers {
    let shift = state & (1 << 0) != 0;
    let ctrl = state & (1 << 2) != 0;
    let alt = state & (1 << 3) != 0;
    Modifiers {
        alt,
        ctrl,
        shift,
        mac_cmd: false,
        command: ctrl,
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

fn xlib_state_from_keybutmask(state: KeyButMask) -> u32 {
    let mut out = 0u32;
    if state.contains(KeyButMask::SHIFT) {
        out |= 1 << 0;
    }
    if state.contains(KeyButMask::CONTROL) {
        out |= 1 << 2;
    }
    if state.contains(KeyButMask::MOD1) {
        out |= 1 << 3;
    }
    out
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
        let event_mask = EventMask::EXPOSURE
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
            | EventMask::VISIBILITY_CHANGE;
        let aux = CreateWindowAux::new()
            .background_pixel(0x1e1e2e)
            .border_pixel(0)
            .override_redirect(0u32)
            .colormap(colormap)
            .event_mask(event_mask);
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
    repaint_at: Option<Instant>,
    xim: Option<XimClient>,
    clipboard_atom: xproto::Atom,
    utf8_atom: xproto::Atom,
    targets_atom: xproto::Atom,
    text_atom: xproto::Atom,
    paste_property: xproto::Atom,
    clipboard_text: String,
    paste_pending: bool,
    ime_composing: bool,
    state: UiState,
}

impl ConfigUi {
    pub fn open(config_path: &Path, active_config: &Config) -> Result<Self, String> {
        let mut xim = XimClient::open();
        let window = UiWindow::open()?;
        if let Some(client) = xim.as_mut() {
            client.attach(window.window);
            client.set_focus(true);
        }
        let clipboard_atom = intern_atom(&window.conn, b"CLIPBOARD")?;
        let utf8_atom = intern_atom(&window.conn, b"UTF8_STRING")?;
        let targets_atom = intern_atom(&window.conn, b"TARGETS")?;
        let text_atom = intern_atom(&window.conn, b"TEXT")?;
        let paste_property = intern_atom(&window.conn, b"_TOUCHPAD_TOOLKIT_PASTE")?;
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
        apply_ui_theme(&egui_ctx);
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
            repaint_at: None,
            xim,
            clipboard_atom,
            utf8_atom,
            targets_atom,
            text_atom,
            paste_property,
            clipboard_text: String::new(),
            paste_pending: false,
            ime_composing: false,
            state,
        })
    }

    pub fn raw_fds(&self) -> Vec<RawFd> {
        let mut fds = vec![self.window.raw_fd()];
        if let Some(xim) = &self.xim {
            fds.push(xim.fd());
        }
        fds
    }

    pub fn next_repaint_deadline(&self) -> Option<Instant> {
        self.repaint_at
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

    fn process_keymap_input(&mut self, e: &xproto::KeyPressEvent, press: bool) {
        let shift = e.state.contains(KeyButMask::SHIFT);
        let keysym = self.keymap.keysym(e.detail, shift);
        let modifiers = modifiers_from_state(e.state);
        let text = if press && !modifiers.ctrl && !modifiers.alt && !modifiers.command {
            keysym_to_char(keysym).map(String::from).unwrap_or_default()
        } else {
            String::new()
        };
        self.process_key_input(KeyInput {
            press,
            keysym,
            text,
            state: xlib_state_from_keybutmask(e.state),
        });
    }

    fn pump_xim_events(&mut self) {
        let (keys, preedit) = match self.xim.as_mut() {
            Some(xim) => {
                let keys = xim.drain_keys();
                (keys, xim.take_preedit())
            }
            None => return,
        };
        if let Some(text) = preedit {
            self.ime_composing = !text.is_empty();
            self.events.push(EguiEvent::Ime(ImeEvent::Preedit(text)));
            self.force_redraw = true;
        }
        for key in keys {
            if key.press && !key.text.is_empty() && self.ime_composing {
                self.ime_composing = false;
                self.events.push(EguiEvent::Ime(ImeEvent::Commit(key.text)));
            } else {
                self.process_key_input(key);
            }
            self.force_redraw = true;
        }
    }

    fn process_key_input(&mut self, key: KeyInput) {
        let modifiers = modifiers_from_xlib_state(key.state);
        self.modifiers = modifiers;
        if key.press && modifiers.ctrl && !modifiers.alt {
            let upper = key.keysym;
            let lower = if (0x41..=0x5a).contains(&upper) {
                upper + 0x20
            } else {
                upper
            };
            match lower {
                0x63 => {
                    self.events.push(EguiEvent::Copy);
                    self.force_redraw = true;
                    return;
                }
                0x78 => {
                    self.events.push(EguiEvent::Cut);
                    self.force_redraw = true;
                    return;
                }
                0x76 => {
                    self.request_clipboard_paste();
                    return;
                }
                _ => {}
            }
        }
        if let Some(egui_key) = keysym_to_egui_key(key.keysym) {
            self.events.push(EguiEvent::Key {
                key: egui_key,
                physical_key: None,
                pressed: key.press,
                repeat: false,
                modifiers,
            });
        }
        if key.press && !modifiers.ctrl && !modifiers.alt && !modifiers.command {
            let text = if !key.text.is_empty() {
                key.text
            } else {
                keysym_to_char(key.keysym)
                    .map(String::from)
                    .unwrap_or_default()
            };
            let filtered: String = text
                .chars()
                .filter(|ch| !ch.is_control() || *ch == '\n')
                .collect();
            if !filtered.is_empty() && filtered.chars().any(|ch| !ch.is_control()) {
                self.events.push(EguiEvent::Text(filtered));
            }
        }
        self.force_redraw = true;
    }

    fn request_clipboard_paste(&mut self) {
        let owner = self
            .window
            .conn
            .get_selection_owner(self.clipboard_atom)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.owner)
            .unwrap_or(NONE);
        if owner == self.window.window {
            if !self.clipboard_text.is_empty() {
                self.events
                    .push(EguiEvent::Paste(self.clipboard_text.clone()));
                self.force_redraw = true;
            }
            return;
        }
        if owner == NONE {
            return;
        }
        self.paste_pending = true;
        let _ = self.window.conn.convert_selection(
            self.window.window,
            self.clipboard_atom,
            self.utf8_atom,
            self.paste_property,
            CURRENT_TIME,
        );
        let _ = self.window.conn.flush();
    }

    fn publish_clipboard(&mut self, text: String) {
        self.clipboard_text = text;
        let _ = self.window.conn.set_selection_owner(
            self.window.window,
            self.clipboard_atom,
            CURRENT_TIME,
        );
        let _ = self.window.conn.flush();
    }

    fn handle_selection_request(&mut self, event: &xproto::SelectionRequestEvent) {
        let property = if event.property == NONE {
            event.target
        } else {
            event.property
        };
        let string_atom: xproto::Atom = xproto::AtomEnum::STRING.into();
        let mut served = false;
        if property != NONE {
            if event.target == self.targets_atom {
                let targets = [
                    self.targets_atom,
                    self.utf8_atom,
                    string_atom,
                    self.text_atom,
                ];
                served = self
                    .window
                    .conn
                    .change_property32(
                        PropMode::REPLACE,
                        event.requestor,
                        property,
                        xproto::AtomEnum::ATOM,
                        &targets,
                    )
                    .is_ok();
            } else if event.target == self.utf8_atom
                || event.target == self.text_atom
                || event.target == string_atom
            {
                let type_ = if event.target == self.utf8_atom {
                    self.utf8_atom
                } else {
                    string_atom
                };
                served = self
                    .window
                    .conn
                    .change_property8(
                        PropMode::REPLACE,
                        event.requestor,
                        property,
                        type_,
                        self.clipboard_text.as_bytes(),
                    )
                    .is_ok();
            }
        }
        let notify = xproto::SelectionNotifyEvent {
            response_type: 31,
            sequence: 0,
            time: event.time,
            requestor: event.requestor,
            selection: event.selection,
            target: event.target,
            property: if served { property } else { NONE },
        };
        let _ = self
            .window
            .conn
            .send_event(false, event.requestor, EventMask::NO_EVENT, notify);
        let _ = self.window.conn.flush();
    }

    fn handle_selection_notify(&mut self, event: &xproto::SelectionNotifyEvent) {
        if !self.paste_pending || event.requestor != self.window.window {
            return;
        }
        self.paste_pending = false;
        if event.property == NONE {
            return;
        }
        let reply = self
            .window
            .conn
            .get_property(
                true,
                self.window.window,
                event.property,
                xproto::AtomEnum::ANY,
                0,
                1 << 20,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        if let Some(reply) = reply {
            let mut data = reply.value;
            while data.last() == Some(&0) {
                data.pop();
            }
            if !data.is_empty() {
                let text = String::from_utf8_lossy(&data).into_owned();
                self.events.push(EguiEvent::Paste(text));
                self.force_redraw = true;
            }
        }
    }

    fn pump_events(&mut self) {
        self.pump_xim_events();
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
                    if let Some(xim) = self.xim.as_mut() {
                        xim.set_focus(true);
                    }
                    self.force_redraw = true;
                }
                FocusOut(e) if e.event == self.window.window => {
                    self.focused = false;
                    if let Some(xim) = self.xim.as_mut() {
                        xim.set_focus(false);
                    }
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
                    if self.xim.is_none() {
                        self.modifiers = modifiers_from_state(e.state);
                        self.process_keymap_input(&e, true);
                        self.force_redraw = true;
                    }
                }
                KeyRelease(e) if e.event == self.window.window => {
                    if self.xim.is_none() {
                        self.modifiers = modifiers_from_state(e.state);
                        self.process_keymap_input(&e, false);
                    }
                }
                SelectionRequest(e) if e.owner == self.window.window => {
                    self.handle_selection_request(&e);
                }
                SelectionNotify(e)
                    if e.requestor == self.window.window && e.selection == self.clipboard_atom =>
                {
                    self.handle_selection_notify(&e);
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
        let due = self.force_redraw
            || !self.events.is_empty()
            || self
                .repaint_at
                .is_some_and(|deadline| Instant::now() >= deadline);
        if !due {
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
                EguiEvent::PointerButton { .. }
                    | EguiEvent::PointerMoved(_)
                    | EguiEvent::Key { .. }
                    | EguiEvent::Text(_)
                    | EguiEvent::Paste(_)
                    | EguiEvent::Copy
                    | EguiEvent::Cut
                    | EguiEvent::Ime(_)
            )
        });
        let passes = if followup { 2 } else { 1 };
        let (w, h) = (f32::from(self.width), f32::from(self.height));
        let mut actions = Vec::new();
        let mut repaint_delay = Duration::MAX;
        let mut copied_text = String::new();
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
                viewport_output,
                platform_output,
                ..
            } = full;
            if let Some(output) = viewport_output.get(&ViewportId::ROOT) {
                repaint_delay = repaint_delay.min(output.repaint_delay);
            }
            if !platform_output.copied_text.is_empty() {
                copied_text = platform_output.copied_text;
            }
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
        if !copied_text.is_empty() {
            self.publish_clipboard(copied_text);
        }
        self.force_redraw = false;
        self.repaint_at =
            if repaint_delay == Duration::MAX || repaint_delay > Duration::from_secs(10) {
                None
            } else {
                Some(Instant::now() + repaint_delay)
            };
        if self.state.close {
            actions.push(UiAction::Close);
        }
        actions
    }
}

impl Drop for ConfigUi {
    fn drop(&mut self) {
        // Another EGL context may be current on this thread (e.g. the settings window
        // when Apply tears down the HUD, or the HUD when the settings window closes).
        // GL object names are per-context, so bind our own context before destroying.
        if self.egl.make_current().is_ok() {
            unsafe {
                self.painter.destroy(&self.gl);
            }
        }
        self.egl.close();
    }
}

// ---------------------------------------------------------------------------
// Editor UI
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
    DangerGhost,
}

fn char_byte_index(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(text.len())
}

fn selected_layouter(
    ui: &Ui,
    id: Id,
    text: &str,
    wrap_width: f32,
    font: FontId,
    multiline: bool,
) -> Arc<egui::Galley> {
    let selected = TextEditState::load(ui.ctx(), id)
        .and_then(|state| state.cursor.char_range())
        .filter(|range| range.primary.index != range.secondary.index)
        .map(|range| {
            let sorted = range.sorted();
            sorted[0].index..sorted[1].index
        });
    let mut job = LayoutJob::default();
    job.wrap.max_width = if multiline { wrap_width } else { f32::INFINITY };
    job.break_on_newline = multiline;
    let format = |color: Color32| TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    };
    if let Some(range) = selected {
        let chars = text.chars().count();
        let start = range.start.min(chars);
        let end = range.end.min(chars).max(start);
        let sb = char_byte_index(text, start);
        let eb = char_byte_index(text, end);
        if sb > 0 {
            job.append(&text[..sb], 0.0, format(COL_TEXT));
        }
        if eb > sb {
            // Selected text remains dark on the lavender selection highlight.
            job.append(&text[sb..eb], 0.0, format(COL_CRUST));
        }
        if eb < text.len() {
            job.append(&text[eb..], 0.0, format(COL_TEXT));
        }
    } else if !text.is_empty() {
        job.append(text, 0.0, format(COL_TEXT));
    }
    ui.fonts(|fonts| fonts.layout_job(job))
}

fn singleline_edit(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    width: f32,
) -> egui::widgets::text_edit::TextEditOutput {
    singleline_edit_font(ui, id, value, width, FontId::proportional(13.0))
}

fn singleline_edit_font(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    width: f32,
    font: FontId,
) -> egui::widgets::text_edit::TextEditOutput {
    let mut layouter = |ui: &Ui, text: &str, _wrap_width: f32| {
        selected_layouter(ui, id, text, width, font.clone(), false)
    };
    egui::TextEdit::singleline(value)
        .id(id)
        .font(font.clone())
        .text_color(COL_TEXT)
        .margin(Margin::symmetric(8.0, 0.0))
        .min_size(Vec2::new(width, CONTROL_H))
        .desired_width((width - 16.0).max(24.0))
        .vertical_align(egui::Align::Center)
        .layouter(&mut layouter)
        .show(ui)
}

fn text_field(ui: &mut Ui, id: Id, value: &mut String) -> Response {
    let width = ui.available_width().max(120.0);
    singleline_edit(ui, id, value, width).response
}

fn multiline_edit(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    width: f32,
    min_rows: usize,
) -> Response {
    let font = FontId::monospace(12.5);
    let mut layouter = |ui: &Ui, text: &str, wrap_width: f32| {
        selected_layouter(ui, id, text, wrap_width, font.clone(), true)
    };
    egui::TextEdit::multiline(value)
        .id(id)
        .font(font.clone())
        .text_color(COL_TEXT)
        .margin(Margin::symmetric(8.0, 6.0))
        .desired_width((width - 16.0).max(24.0))
        .desired_rows(min_rows)
        .layouter(&mut layouter)
        .show(ui)
        .response
}

fn name_edit(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    desired_width: f32,
    focus_text: &mut Option<Id>,
) -> Response {
    let take_focus = *focus_text == Some(id);
    if take_focus {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    let output = singleline_edit(ui, id, value, desired_width);
    let response = output.response;
    if take_focus {
        *focus_text = None;
        let mut state = output.state;
        let chars = value.chars().count();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(chars),
        )));
        state.store(ui.ctx(), id);
        response.request_focus();
        ui.ctx().request_repaint();
    }
    response
}

fn panel_heading(ui: &mut Ui, title: &str, description: &str) {
    ui.label(RichText::new(title).size(21.0).color(COL_TEXT));
    ui.add_space(2.0);
    ui.label(RichText::new(description).size(12.5).color(COL_SUBTEXT));
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(8.0);
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let outer = ui.available_width();
    egui::Frame::none()
        .fill(COL_CARD)
        .stroke(Stroke::new(1.0_f32, COL_SURFACE1))
        .rounding(0.0)
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.set_min_width((outer - 24.0).max(120.0));
            add(ui);
        });
    ui.add_space(6.0);
}

fn section_heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.5).color(COL_SUBTEXT));
    ui.add_space(4.0);
}

fn setting_row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            Vec2::new(FORM_LABEL_W, CONTROL_H),
            Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(FORM_LABEL_W);
                ui.label(RichText::new(label).size(13.0).color(COL_TEXT));
            },
        );
        ui.add_space(8.0);
        let control_w = ui.available_width();
        ui.allocate_ui_with_layout(
            Vec2::new(control_w, CONTROL_H),
            Layout::left_to_right(egui::Align::Center),
            add,
        );
    });
    ui.add_space(ROW_GAP);
}

fn fixed_row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            Vec2::new(FORM_LABEL_W, CONTROL_H),
            Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(FORM_LABEL_W);
                ui.label(RichText::new(label).size(13.0).color(COL_TEXT));
            },
        );
        ui.add_space(8.0);
        let control_w = ui.available_width();
        ui.allocate_ui_with_layout(
            Vec2::new(control_w, CONTROL_H),
            Layout::right_to_left(egui::Align::Center),
            add,
        );
    });
    ui.add_space(ROW_GAP);
}

fn centered_combo<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    selected: &str,
    trace_name: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let id = ui.make_persistent_id(("combo", id_salt));
    let popup_id = id.with("popup");
    let is_open = ui.memory(|m| m.is_popup_open(popup_id));
    let enabled = ui.is_enabled();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(FIXED_W, CONTROL_H), sense);
    if enabled && response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }
    let hovered = enabled && response.hovered();
    let visuals = if !enabled {
        &ui.visuals().widgets.noninteractive
    } else if is_open {
        &ui.visuals().widgets.open
    } else if hovered {
        &ui.visuals().widgets.hovered
    } else {
        &ui.visuals().widgets.inactive
    };
    let bg = visuals.bg_fill;
    let stroke = visuals.bg_stroke;
    let text_color = visuals.text_color();
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, bg);
    painter.rect_stroke(rect, 0.0, stroke);
    // Selected text is centered and single-line ellipsized; the arrow stays right-aligned.
    let arrow_w = 14.0;
    let pad = 8.0;
    let max_w = (rect.width() - 2.0 * pad - arrow_w).max(20.0);
    let font = FontId::proportional(13.0);
    let mut job = LayoutJob::simple_singleline(selected.to_string(), font, text_color);
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = painter.layout_job(job);
    let text_rect = Rect::from_min_size(
        rect.min,
        Vec2::new((rect.width() - arrow_w).max(1.0), rect.height()),
    );
    let pos = Align2::CENTER_CENTER
        .align_size_within_rect(galley.size(), text_rect)
        .min;
    painter.galley(pos, galley, text_color);
    let ax = rect.right() - 10.0;
    let ay = rect.center().y;
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(ax - 4.0, ay - 2.0),
            Pos2::new(ax + 4.0, ay - 2.0),
            Pos2::new(ax, ay + 3.0),
        ],
        text_color,
        Stroke::NONE,
    ));
    if let Some(name) = trace_name {
        trace(name, rect);
    }
    if !enabled {
        return None;
    }
    egui::containers::popup::popup_below_widget(
        ui,
        popup_id,
        &response,
        egui::containers::popup::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            egui::ScrollArea::vertical()
                .max_height(ui.spacing().combo_height)
                .show(ui, add_contents)
                .inner
        },
    )
}

fn right_aligned_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(egui::Align::Center), add);
    });
}

fn fixed_pair_row(
    ui: &mut Ui,
    l_label: &str,
    l_add: impl FnOnce(&mut Ui),
    r_label: &str,
    r_add: impl FnOnce(&mut Ui),
) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let gap = 12.0;
        let col_w = ((ui.available_width() - gap) / 2.0).max(180.0);
        let label_w = (col_w - FIXED_W - 8.0).max(40.0);
        ui.allocate_ui_with_layout(
            Vec2::new(col_w, CONTROL_H),
            Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(label_w, CONTROL_H),
                    Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(label_w);
                        ui.label(RichText::new(l_label).size(13.0).color(COL_TEXT));
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(FIXED_W, CONTROL_H),
                    Layout::right_to_left(egui::Align::Center),
                    l_add,
                );
            },
        );
        ui.add_space(gap);
        ui.allocate_ui_with_layout(
            Vec2::new(col_w, CONTROL_H),
            Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(label_w, CONTROL_H),
                    Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(label_w);
                        ui.label(RichText::new(r_label).size(13.0).color(COL_TEXT));
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(FIXED_W, CONTROL_H),
                    Layout::right_to_left(egui::Align::Center),
                    r_add,
                );
            },
        );
    });
    ui.add_space(ROW_GAP);
}

fn group_heading(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(text).size(10.5).color(COL_SUBTEXT));
    ui.add_space(2.0);
}

fn fixed_row_group(ui: &mut Ui, label: &str, group_w: f32, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            Vec2::new(FORM_LABEL_W, CONTROL_H),
            Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(FORM_LABEL_W);
                ui.label(RichText::new(label).size(13.0).color(COL_TEXT));
            },
        );
        ui.add_space(8.0);
        let avail = ui.available_width();
        ui.add_space((avail - group_w).max(0.0));
        ui.allocate_ui_with_layout(
            Vec2::new(group_w, CONTROL_H),
            Layout::left_to_right(egui::Align::Center),
            add,
        );
    });
    ui.add_space(ROW_GAP);
}

fn form_hint(ui: &mut Ui, text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(FORM_LABEL_W + 8.0);
        ui.add(
            egui::Label::new(RichText::new(text).size(11.5).color(COL_SUBTEXT))
                .wrap()
                .halign(egui::Align::LEFT),
        );
    });
    ui.add_space(ROW_GAP);
}

fn command_row(ui: &mut Ui, id: Id, command: &mut String) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            Vec2::new(FORM_LABEL_W, CONTROL_H),
            Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(FORM_LABEL_W);
                ui.label(RichText::new("Command").size(13.0).color(COL_TEXT));
            },
        );
        ui.add_space(8.0);
        let width = ui.available_width().max(120.0);
        ui.vertical(|ui| {
            ui.set_width(width);
            multiline_edit(ui, id, command, width, 2);
        });
    });
    ui.add_space(ROW_GAP);
}

fn action_button(
    ui: &mut Ui,
    name: Option<&str>,
    label: &str,
    kind: ButtonKind,
    enabled: bool,
) -> Response {
    paint_button(ui, name, label, kind, enabled)
}

fn compact_button(
    ui: &mut Ui,
    name: Option<&str>,
    label: &str,
    kind: ButtonKind,
    enabled: bool,
) -> Response {
    paint_button(ui, name, label, kind, enabled)
}

fn paint_button(
    ui: &mut Ui,
    name: Option<&str>,
    label: &str,
    kind: ButtonKind,
    enabled: bool,
) -> Response {
    let font = FontId::new(13.0, FontFamily::Proportional);
    let size = Vec2::new(FIXED_W, CONTROL_H);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let (fill, stroke, text) = if !enabled {
            (
                COL_SURFACE0,
                Stroke::new(1.0_f32, COL_SURFACE1),
                COL_SUBTEXT,
            )
        } else {
            match kind {
                ButtonKind::Primary => {
                    let fill = if pressed {
                        Color32::from_rgb(0x9d, 0xa8, 0xe8)
                    } else if hovered {
                        COL_ACCENT_HOVER
                    } else {
                        COL_ACCENT
                    };
                    (fill, Stroke::new(1.0_f32, COL_ACCENT_HOVER), COL_CRUST)
                }
                ButtonKind::Secondary => (
                    if hovered { COL_SURFACE1 } else { COL_SURFACE0 },
                    Stroke::new(1.0_f32, if hovered { COL_ACCENT } else { COL_SURFACE1 }),
                    COL_TEXT,
                ),
                ButtonKind::Ghost => (
                    if hovered || pressed {
                        COL_SURFACE0
                    } else {
                        Color32::TRANSPARENT
                    },
                    Stroke::NONE,
                    if hovered { COL_TEXT } else { COL_SUBTEXT },
                ),
                ButtonKind::Danger => (
                    if pressed {
                        Color32::from_rgb(0xe6, 0x7a, 0x98)
                    } else if hovered {
                        Color32::from_rgb(0xff, 0xa0, 0xba)
                    } else {
                        COL_RED
                    },
                    Stroke::new(1.0_f32, COL_RED),
                    COL_CRUST,
                ),
                ButtonKind::DangerGhost => (
                    if hovered || pressed {
                        Color32::from_rgba_unmultiplied(0xf3, 0x8b, 0xa8, 36)
                    } else {
                        Color32::TRANSPARENT
                    },
                    if hovered {
                        Stroke::new(1.0_f32, COL_RED)
                    } else {
                        Stroke::NONE
                    },
                    if hovered { COL_TEXT } else { COL_RED },
                ),
            }
        };
        let painter = ui.painter();
        if fill != Color32::TRANSPARENT {
            painter.rect_filled(rect, 0.0, fill);
        }
        if stroke != Stroke::NONE {
            painter.rect_stroke(rect, 0.0, stroke);
        }
        if response.has_focus() {
            painter.rect_stroke(rect.expand(2.0), 0.0, Stroke::new(1.5_f32, COL_ACCENT));
        }
        painter.text(rect.center(), Align2::CENTER_CENTER, label, font, text);
    }
    if let Some(n) = name {
        trace(n, rect);
    }
    response
}

fn toggle_switch(ui: &mut Ui, name: Option<&str>, checked: &mut bool) -> Response {
    let enabled = ui.is_enabled();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(40.0, 22.0), sense);
    if enabled && response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    if enabled
        && response.has_focus()
        && ui.input(|input| input.key_pressed(Key::Space) || input.key_pressed(Key::Enter))
    {
        *checked = !*checked;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let track = if !enabled {
            COL_SURFACE0
        } else if *checked {
            if hovered {
                COL_ACCENT_HOVER
            } else {
                COL_ACCENT
            }
        } else if hovered {
            COL_SURFACE1
        } else {
            COL_SURFACE0
        };
        let stroke = if !enabled {
            Stroke::new(1.0_f32, COL_SURFACE0)
        } else if *checked {
            Stroke::new(1.0_f32, COL_ACCENT_HOVER)
        } else {
            Stroke::new(1.0_f32, COL_SURFACE1)
        };
        let knob = if !enabled {
            COL_SUBTEXT
        } else if *checked {
            COL_CRUST
        } else {
            COL_TEXT
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, track);
        painter.rect_stroke(rect, 0.0, stroke);
        let knob_size = 14.0;
        let knob_x = if *checked {
            rect.right() - 4.0 - knob_size
        } else {
            rect.left() + 4.0
        };
        let knob_rect = Rect::from_min_size(
            Pos2::new(knob_x, rect.center().y - knob_size / 2.0),
            Vec2::splat(knob_size),
        );
        painter.rect_filled(knob_rect, 0.0, knob);
        if response.has_focus() {
            painter.rect_stroke(rect.expand(2.0), 0.0, Stroke::new(1.5_f32, COL_ACCENT));
        }
    }
    if let Some(n) = name {
        trace(n, rect);
    }
    response
}

fn toggle_with_label(ui: &mut Ui, value: &mut bool, label: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        if toggle_switch(ui, None, value).changed() {
            changed = true;
        }
        let label_response = ui.add(
            egui::Label::new(RichText::new(label).size(13.0).color(COL_TEXT)).sense(Sense::click()),
        );
        if label_response.clicked() && ui.is_enabled() {
            *value = !*value;
            changed = true;
        }
    });
    changed
}

fn zone_options(zones: &BTreeMap<String, Zone>) -> Vec<String> {
    zones.keys().cloned().collect()
}

fn optional_zone_combo(ui: &mut egui::Ui, id: &str, value: &mut Option<String>, zones: &[String]) {
    let selected = value.clone().unwrap_or_else(|| "(any)".into());
    centered_combo(ui, id, &selected, None, |ui| {
        ui.selectable_value(value, None, "(any)");
        for z in zones {
            ui.selectable_value(value, Some(z.clone()), z);
        }
    });
}

fn required_zone_combo(ui: &mut egui::Ui, id: &str, value: &mut String, zones: &[String]) {
    let selected = value.clone();
    centered_combo(ui, id, &selected, None, |ui| {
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
        ui.spacing_mut().item_spacing.x = 6.0;
        let fingers_text = if fingers_opt == 0 {
            "any fingers".to_string()
        } else {
            format!("{fingers_opt} fingers")
        };
        centered_combo(ui, format!("{id}-fingers"), &fingers_text, None, |ui| {
            ui.selectable_value(&mut fingers_opt, 0, "any fingers");
            for n in 1..=5u8 {
                ui.selectable_value(&mut fingers_opt, n, format!("{n} fingers"));
            }
        });
        centered_combo(
            ui,
            format!("{id}-kind"),
            ["swipe", "pinch", "hold", "tap"][kind_idx],
            None,
            |ui| {
                for (i, name) in ["swipe", "pinch", "hold", "tap"].iter().enumerate() {
                    let _ = ui.selectable_value(&mut kind_idx, i, *name);
                }
            },
        );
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
                let sel_text = sel.clone();
                centered_combo(ui, format!("{id}-motion"), &sel_text, None, |ui| {
                    for d in Direction::ALL {
                        ui.selectable_value(&mut sel, d.name().to_string(), d.name());
                    }
                });
                g.kind = GestureKind::Swipe(direction_from_name(&sel));
            }
            GestureKind::Pinch(cur) => {
                let mut sel = cur.name().to_string();
                let sel_text = sel.clone();
                centered_combo(ui, format!("{id}-motion"), &sel_text, None, |ui| {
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
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut delay_ms)
                        .range(0..=60000)
                        .speed(10)
                        .suffix(" ms"),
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
    fixed_row_group(ui, "Gesture", 3.0 * FIXED_W + 12.0, |ui| {
        gesture_controls(ui, id, &mut t.gesture);
    });
    fixed_pair_row(
        ui,
        "Start zone",
        |ui| {
            optional_zone_combo(ui, &format!("{id}-zone"), &mut t.zone, zones);
        },
        "End zone",
        |ui| {
            optional_zone_combo(ui, &format!("{id}-endzone"), &mut t.end_zone, zones);
        },
    );
    let mut gate_zone = t.gate.as_ref().map(|g| g.zone.clone());
    let prev = gate_zone.clone();
    if let Some(g) = t.gate.as_mut() {
        fixed_pair_row(
            ui,
            "Gate zone",
            |ui| {
                optional_zone_combo(ui, &format!("{id}-gatezone"), &mut gate_zone, zones);
            },
            "Gate fingers",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut g.fingers).range(1..=3),
                );
            },
        );
    } else {
        fixed_row(ui, "Gate zone", |ui| {
            optional_zone_combo(ui, &format!("{id}-gatezone"), &mut gate_zone, zones);
        });
    }
    if gate_zone != prev {
        t.gate = gate_zone.map(|zone| GateConstraint { zone, fingers: 1 });
    }
}

fn color_row(ui: &mut egui::Ui, label: &str, salt: &str, value: &mut String) {
    setting_row(ui, label, |ui| {
        let c = parse_hex_color(value);
        let mut rgb = [c.r(), c.g(), c.b()];
        if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() {
            *value = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
        }
        let width = ui.available_width().max(80.0);
        singleline_edit_font(
            ui,
            Id::new(("color-hex", salt)),
            value,
            width,
            FontId::monospace(12.5),
        );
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
    let w = 280.0f32;
    let h = (w * aspect).clamp(120.0, 220.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, COL_MANTLE);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, COL_SURFACE1));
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
        let fill = if active { COL_ACCENT } else { COL_ZONE_IDLE };
        painter.rect_filled(zr, 0.0, fill);
        painter.rect_stroke(
            zr,
            0.0,
            Stroke::new(
                if active { 2.0_f32 } else { 1.0_f32 },
                if active { COL_CRUST } else { COL_ACCENT },
            ),
        );
        painter.text(
            zr.min + Vec2::new(4.0, 3.0),
            Align2::LEFT_TOP,
            name,
            egui::FontId::proportional(10.0),
            if active { COL_CRUST } else { COL_TEXT },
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
        painter.rect_filled(handle, 0.0, if active { COL_CRUST } else { COL_ACCENT });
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
    panel_heading(ui, Page::Device.label(), Page::Device.description());
    card(ui, |ui| {
        section_heading(ui, "TOUCHPAD");
        fixed_row(ui, "Selection mode", |ui| {
            let mut mode = state.draft.device.mode;
            let selected = match mode {
                crate::config::DeviceMode::Auto => "auto",
                crate::config::DeviceMode::All => "all",
                crate::config::DeviceMode::Name => "name",
                crate::config::DeviceMode::Path => "path",
            };
            centered_combo(ui, "dev-mode", selected, Some("dev-mode"), |ui| {
                ui.selectable_value(&mut mode, crate::config::DeviceMode::Auto, "auto");
                ui.selectable_value(&mut mode, crate::config::DeviceMode::All, "all");
                ui.selectable_value(&mut mode, crate::config::DeviceMode::Name, "name");
                ui.selectable_value(&mut mode, crate::config::DeviceMode::Path, "path");
            });
            state.draft.device.mode = mode;
        });
        setting_row(ui, "Device name", |ui| {
            text_field(ui, Id::new("device-name"), &mut state.draft.device.name);
        });
        setting_row(ui, "Device path", |ui| {
            text_field(ui, Id::new("device-path"), &mut state.draft.device.path);
        });
        fixed_row(ui, "Orientation", |ui| {
            // In a right-to-left row the first added item is rightmost.
            toggle_with_label(ui, &mut state.draft.device.invert_y, "Invert Y");
            ui.add_space(4.0);
            toggle_with_label(ui, &mut state.draft.device.invert_x, "Invert X");
            ui.add_space(4.0);
            toggle_with_label(ui, &mut state.draft.device.swap_xy, "Swap XY");
        });
        fixed_row(ui, "Fallback size", |ui| {
            ui.add_sized(
                [FIXED_W, CONTROL_H],
                egui::DragValue::new(&mut state.draft.device.height_mm)
                    .range(10.0..=500.0)
                    .speed(1.0)
                    .suffix(" mm"),
            );
            ui.label(RichText::new("×").size(12.0).color(COL_SUBTEXT));
            ui.add_sized(
                [FIXED_W, CONTROL_H],
                egui::DragValue::new(&mut state.draft.device.width_mm)
                    .range(10.0..=500.0)
                    .speed(1.0)
                    .suffix(" mm"),
            );
        });
    });
    card(ui, |ui| {
        section_heading(ui, "PAD MAP & ZONES");
        ui.label(
            RichText::new(
                "Drag a zone to move it; drag the bottom-right lavender handle to resize. Percent fields are exact.",
            )
            .size(12.0)
            .color(COL_SUBTEXT),
        );
        ui.add_space(10.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(280.0);
                section_heading(ui, "PREVIEW");
                zone_preview(ui, state);
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.set_min_width(ui.available_width());
                section_heading(ui, "ZONES");
                let names: Vec<String> = state.draft.zones.keys().cloned().collect();
                for name in &names {
                    ui.horizontal(|ui| {
                        let active = state.active_zone.as_deref() == Some(name.as_str());
                        let resp = ui.selectable_label(
                            active,
                            RichText::new(name).size(13.0).color(if active {
                                COL_CRUST
                            } else {
                                COL_SUBTEXT
                            }),
                        );
                        if resp.clicked() {
                            state.active_zone = Some(name.clone());
                            state.rename_buf = name.clone();
                        }
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            if compact_button(
                                ui,
                                Some(&format!("delete-zone-{name}")),
                                "delete",
                                ButtonKind::DangerGhost,
                                true,
                            )
                            .clicked()
                            {
                                state.draft.zones.remove(name);
                                if state.active_zone.as_deref() == Some(name.as_str()) {
                                    state.active_zone = None;
                                }
                            }
                        });
                    });
                    if state.active_zone.as_deref() == Some(name.as_str()) {
                        let mut commit_rename = false;
                        setting_row(ui, "Name", |ui| {
                            let resp = name_edit(
                                ui,
                                Id::new("zone-rename"),
                                &mut state.rename_buf,
                                ui.available_width(),
                                &mut state.focus_text,
                            );
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                commit_rename = true;
                            }
                        });
                        right_aligned_row(ui, |ui| {
                            if compact_button(
                                ui,
                                Some("rename-zone"),
                                "Rename",
                                ButtonKind::Secondary,
                                true,
                            )
                            .clicked()
                            {
                                commit_rename = true;
                            }
                        });
                        ui.add_space(ROW_GAP);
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
                        fixed_row(ui, "X %", |ui| {
                            ui.add_sized(
                                [FIXED_W, CONTROL_H],
                                egui::DragValue::new(&mut z.x)
                                    .range(0.0..=1.0)
                                    .speed(0.005)
                                    .custom_formatter(|v, _| format!("{:.1}", v * 100.0)),
                            );
                        });
                        fixed_row(ui, "Y %", |ui| {
                            ui.add_sized(
                                [FIXED_W, CONTROL_H],
                                egui::DragValue::new(&mut z.y)
                                    .range(0.0..=1.0)
                                    .speed(0.005)
                                    .custom_formatter(|v, _| format!("{:.1}", v * 100.0)),
                            );
                        });
                        fixed_row(ui, "W %", |ui| {
                            ui.add_sized(
                                [FIXED_W, CONTROL_H],
                                egui::DragValue::new(&mut z.w)
                                    .range(0.01..=1.0)
                                    .speed(0.005)
                                    .custom_formatter(|v, _| format!("{:.1}", v * 100.0)),
                            );
                        });
                        fixed_row(ui, "H %", |ui| {
                            ui.add_sized(
                                [FIXED_W, CONTROL_H],
                                egui::DragValue::new(&mut z.h)
                                    .range(0.01..=1.0)
                                    .speed(0.005)
                                    .custom_formatter(|v, _| format!("{:.1}", v * 100.0)),
                            );
                        });
                    }
                }
                right_aligned_row(ui, |ui| {
                    if action_button(
                        ui,
                        Some("add-zone"),
                        "Add zone",
                        ButtonKind::Secondary,
                        true,
                    )
                    .clicked()
                    {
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
                        state.focus_text = Some(Id::new("zone-rename"));
                    }
                });
            });
        });
    });
}

fn page_engine(ui: &mut egui::Ui, state: &mut UiState) {
    panel_heading(ui, Page::Engine.label(), Page::Engine.description());
    let e = &mut state.draft.engine;
    card(ui, |ui| {
        section_heading(ui, "GESTURE THRESHOLDS");
        fixed_pair_row(
            ui,
            "Swipe threshold",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut e.swipe_threshold_mm)
                        .range(1.0..=200.0)
                        .speed(0.5)
                        .max_decimals(1)
                        .suffix(" mm"),
                );
            },
            "Pinch threshold",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut e.pinch_threshold_mm)
                        .range(1.0..=100.0)
                        .speed(0.5)
                        .max_decimals(1)
                        .suffix(" mm"),
                );
            },
        );
        fixed_pair_row(
            ui,
            "Rotate threshold",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut e.rotate_threshold_deg)
                        .range(1.0..=180.0)
                        .speed(0.5)
                        .max_decimals(1)
                        .suffix(" deg"),
                );
            },
            "Tap maximum",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut e.tap_max_ms)
                        .range(20..=2000)
                        .suffix(" ms"),
                );
            },
        );
        fixed_row(ui, "Tap movement slop", |ui| {
            ui.add_sized(
                [FIXED_W, CONTROL_H],
                egui::DragValue::new(&mut e.tap_slop_mm)
                    .range(0.5..=50.0)
                    .speed(0.1)
                    .max_decimals(1)
                    .suffix(" mm"),
            );
        });
    });
    card(ui, |ui| {
        section_heading(ui, "HOLD & TIMING");
        fixed_pair_row(
            ui,
            "Hold duration",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut e.hold_ms)
                        .range(50..=5000)
                        .speed(10)
                        .suffix(" ms"),
                );
            },
            "Hold movement slop",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut e.hold_slop_mm)
                        .range(0.5..=50.0)
                        .speed(0.1)
                        .max_decimals(1)
                        .suffix(" mm"),
                );
            },
        );
        fixed_pair_row(
            ui,
            "Gate anchor slop",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut e.gate_slop_mm)
                        .range(0.5..=50.0)
                        .speed(0.1)
                        .max_decimals(1)
                        .suffix(" mm"),
                );
            },
            "Recognition timeout",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut e.timeout_ms)
                        .range(0..=60000)
                        .speed(10)
                        .suffix(" ms"),
                );
            },
        );
        form_hint(ui, "0 disables the non-hold recognition timeout.");
    });
    card(ui, |ui| {
        section_heading(ui, "POINTER");
        fixed_row(ui, "Lock pointer", |ui| {
            toggle_switch(ui, Some("engine-lock-pointer"), &mut e.lock_pointer);
        });
        form_hint(
            ui,
            "Confines the X11 pointer while an axis, dock, or matching non-tap gesture is active. No touchpad grab; no effect headless.",
        );
    });
}

fn page_bindings(ui: &mut egui::Ui, state: &mut UiState) {
    panel_heading(ui, Page::Bindings.label(), Page::Bindings.description());
    let add_clicked = ui
        .horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                action_button(
                    ui,
                    Some("add-binding"),
                    "Add binding",
                    ButtonKind::Secondary,
                    true,
                )
                .clicked()
            })
            .inner
        })
        .inner;
    ui.add_space(8.0);
    let zones = zone_options(&state.draft.zones);
    let focus_text = &mut state.focus_text;
    let mut remove: Option<usize> = None;
    for (i, b) in state.draft.bindings.iter_mut().enumerate() {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Binding {}", i + 1))
                        .size(14.5)
                        .strong()
                        .color(COL_TEXT),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if compact_button(
                        ui,
                        Some(&format!("delete-binding-{i}")),
                        "delete",
                        ButtonKind::DangerGhost,
                        true,
                    )
                    .clicked()
                    {
                        remove = Some(i);
                    }
                });
            });
            ui.add_space(4.0);
            setting_row(ui, "Name", |ui| {
                name_edit(
                    ui,
                    Id::new(("binding-name", i)),
                    &mut b.name,
                    ui.available_width(),
                    focus_text,
                );
            });
            group_heading(ui, "TRIGGER");
            trigger_controls(ui, &format!("bind-{i}"), &mut b.trigger, &zones);
            group_heading(ui, "ACTION");
            command_row(ui, Id::new(("binding-command", i)), &mut b.command);
        });
    }
    if let Some(i) = remove {
        state.draft.bindings.remove(i);
    }
    if add_clicked {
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
        state.focus_text = Some(Id::new(("binding-name", n - 1)));
    }
}

fn page_sequences(ui: &mut egui::Ui, state: &mut UiState) {
    panel_heading(ui, Page::Sequences.label(), Page::Sequences.description());
    let add_clicked = ui
        .horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                action_button(
                    ui,
                    Some("add-sequence"),
                    "Add sequence",
                    ButtonKind::Secondary,
                    true,
                )
                .clicked()
            })
            .inner
        })
        .inner;
    ui.add_space(8.0);
    let zones = zone_options(&state.draft.zones);
    let focus_text = &mut state.focus_text;
    let mut remove_seq: Option<usize> = None;
    for (i, sq) in state.draft.sequences.iter_mut().enumerate() {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Sequence {}", i + 1))
                        .size(14.5)
                        .strong()
                        .color(COL_TEXT),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if compact_button(
                        ui,
                        Some(&format!("delete-sequence-{i}")),
                        "delete",
                        ButtonKind::DangerGhost,
                        true,
                    )
                    .clicked()
                    {
                        remove_seq = Some(i);
                    }
                });
            });
            ui.add_space(4.0);
            setting_row(ui, "Name", |ui| {
                name_edit(
                    ui,
                    Id::new(("sequence-name", i)),
                    &mut sq.name,
                    ui.available_width(),
                    focus_text,
                );
            });
            fixed_row(ui, "Window", |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut sq.window_ms)
                        .range(50..=10000)
                        .speed(10)
                        .suffix(" ms"),
                );
            });
            group_heading(ui, "STEPS");
            let mut remove_step: Option<usize> = None;
            let can_remove_step = sq.steps.len() > 2;
            for (j, st) in sq.steps.iter_mut().enumerate() {
                egui::Frame::none()
                    .fill(COL_MANTLE)
                    .stroke(Stroke::new(1.0_f32, COL_SURFACE1))
                    .rounding(0.0)
                    .inner_margin(Margin::same(8.0))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Step {}", j + 1))
                                    .size(13.0)
                                    .strong()
                                    .color(COL_TEXT),
                            );
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                if can_remove_step
                                    && compact_button(
                                        ui,
                                        Some(&format!("remove-step-{i}-{j}")),
                                        "remove",
                                        ButtonKind::DangerGhost,
                                        true,
                                    )
                                    .clicked()
                                {
                                    remove_step = Some(j);
                                }
                            });
                        });
                        ui.add_space(4.0);
                        trigger_controls(ui, &format!("seq-{i}-step-{j}"), st, &zones);
                    });
                ui.add_space(6.0);
            }
            if let Some(j) = remove_step {
                sq.steps.remove(j);
            }
            if sq.steps.len() < 6 {
                right_aligned_row(ui, |ui| {
                    if action_button(
                        ui,
                        Some(&format!("add-step-{i}")),
                        "Add step",
                        ButtonKind::Secondary,
                        true,
                    )
                    .clicked()
                    {
                        sq.steps.push(Trigger {
                            gesture: parse_gesture("4-finger-tap").unwrap(),
                            zone: None,
                            end_zone: None,
                            gate: None,
                        });
                    }
                });
                ui.add_space(ROW_GAP);
            }
            group_heading(ui, "ACTION");
            command_row(ui, Id::new(("sequence-command", i)), &mut sq.command);
        });
    }
    if let Some(i) = remove_seq {
        state.draft.sequences.remove(i);
    }
    if add_clicked {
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
        state.focus_text = Some(Id::new(("sequence-name", n - 1)));
    }
}

fn sync_axis_label(
    old_name: &str,
    new_name: &str,
    label: &str,
    generic_label: &str,
) -> Option<String> {
    if new_name == old_name {
        return None;
    }
    (label.is_empty() || label == old_name || label == generic_label).then(|| new_name.to_string())
}

fn page_axes(ui: &mut egui::Ui, state: &mut UiState) {
    panel_heading(ui, Page::Axes.label(), Page::Axes.description());
    card(ui, |ui| {
        section_heading(ui, "MEDIA");
        setting_row(ui, "Media player", |ui| {
            let width = ui.available_width().max(120.0);
            singleline_edit(
                ui,
                Id::new("media-player"),
                &mut state.draft.media.player,
                width,
            )
            .response
            .on_hover_text("auto or org.mpris.MediaPlayer2.<name>");
        });
        form_hint(
            ui,
            "Used by Media seek axes. auto prefers a playing seekable player, then the most recently active paused one. mpv needs the mpv-mpris plugin.",
        );
    });
    ui.add_space(6.0);
    let zones = zone_options(&state.draft.zones);
    let add_clicked = ui
        .horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                action_button(
                    ui,
                    Some("add-axis"),
                    "Add axis",
                    ButtonKind::Secondary,
                    !zones.is_empty(),
                )
                .clicked()
            })
            .inner
        })
        .inner;
    ui.add_space(8.0);
    let focus_text = &mut state.focus_text;
    let mut remove: Option<usize> = None;
    for (i, a) in state.draft.axes.iter_mut().enumerate() {
        let generic_label = format!("Axis {}", i + 1);
        if let Some(label) = sync_axis_label(&generic_label, &a.name, &a.label, &generic_label) {
            a.label = label;
        }
        let old_name = a.name.clone();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let title = if a.name.trim().is_empty() {
                    generic_label.clone()
                } else {
                    a.name.trim().to_string()
                };
                ui.label(RichText::new(title).size(14.5).strong().color(COL_TEXT));
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if compact_button(
                        ui,
                        Some(&format!("delete-axis-{i}")),
                        "delete",
                        ButtonKind::DangerGhost,
                        true,
                    )
                    .clicked()
                    {
                        remove = Some(i);
                    }
                });
            });
            ui.add_space(4.0);
            setting_row(ui, "Name", |ui| {
                name_edit(
                    ui,
                    Id::new(("axis-name", i)),
                    &mut a.name,
                    ui.available_width(),
                    focus_text,
                );
            });
            group_heading(ui, "TRIGGER");
            fixed_pair_row(
                ui,
                "Zone",
                |ui| {
                    required_zone_combo(ui, &format!("axis-{i}-zone"), &mut a.zone, &zones);
                },
                "Axis",
                |ui| {
                    let selected = a.axis.as_str().to_string();
                    centered_combo(ui, format!("axis-{i}-axis"), &selected, None, |ui| {
                        ui.selectable_value(&mut a.axis, AxisKind::X, "x");
                        ui.selectable_value(&mut a.axis, AxisKind::Y, "y");
                    });
                },
            );
            fixed_pair_row(
                ui,
                "Fingers",
                |ui| {
                    ui.add_sized(
                        [FIXED_W, CONTROL_H],
                        egui::DragValue::new(&mut a.fingers).range(1..=5),
                    );
                },
                "Hold",
                |ui| {
                    ui.add_sized(
                        [FIXED_W, CONTROL_H],
                        egui::DragValue::new(&mut a.hold_ms)
                            .range(0..=5000)
                            .speed(10)
                            .suffix(" ms"),
                    );
                },
            );
            group_heading(ui, "BEHAVIOR");
            fixed_pair_row(
                ui,
                "Action",
                |ui| {
                    let selected = match a.action {
                        AxisAction::Command => "Shell command",
                        AxisAction::MediaSeek => "Media seek",
                    };
                    centered_combo(ui, format!("axis-{i}-action"), selected, None, |ui| {
                        ui.selectable_value(&mut a.action, AxisAction::Command, "Shell command");
                        ui.selectable_value(&mut a.action, AxisAction::MediaSeek, "Media seek");
                    });
                },
                "Mode",
                |ui| {
                    let selected = a.mode.as_str().to_string();
                    centered_combo(ui, format!("axis-{i}-mode"), &selected, None, |ui| {
                        ui.selectable_value(&mut a.mode, AxisMode::Absolute, "absolute");
                        ui.selectable_value(&mut a.mode, AxisMode::Relative, "relative");
                    });
                },
            );
            if a.action == AxisAction::Command {
                a.seek_step_ms = None;
                if a.on_leave == AxisOnLeave::Undo {
                    a.on_leave = AxisOnLeave::Continue;
                }
            }
            if a.action == AxisAction::MediaSeek {
                if a.mode == AxisMode::Relative {
                    a.seek_step_ms.get_or_insert(5000);
                } else {
                    a.seek_step_ms = None;
                }
            }
            fixed_pair_row(
                ui,
                "On leave",
                |ui| {
                    let selected = a.on_leave.as_str().to_string();
                    centered_combo(ui, format!("axis-{i}-on-leave"), &selected, None, |ui| {
                        ui.selectable_value(&mut a.on_leave, AxisOnLeave::Continue, "continue");
                        ui.selectable_value(&mut a.on_leave, AxisOnLeave::Cancel, "cancel");
                        if a.action == AxisAction::MediaSeek {
                            ui.selectable_value(&mut a.on_leave, AxisOnLeave::Undo, "undo");
                        }
                    });
                },
                "Step",
                |ui| {
                    ui.add_sized(
                        [FIXED_W, CONTROL_H],
                        egui::DragValue::new(&mut a.step_pct)
                            .range(0.1..=50.0)
                            .speed(0.1)
                            .max_decimals(1)
                            .suffix(" %"),
                    );
                },
            );
            if a.action == AxisAction::MediaSeek && a.mode == AxisMode::Relative {
                fixed_row(ui, "Seek step", |ui| {
                    let mut ms = a.seek_step_ms.unwrap_or(5000);
                    if ui
                        .add_sized(
                            [FIXED_W, CONTROL_H],
                            egui::DragValue::new(&mut ms)
                                .range(100..=60000)
                                .speed(100)
                                .suffix(" ms"),
                        )
                        .changed()
                    {
                        a.seek_step_ms = Some(ms);
                    }
                });
            }
            fixed_pair_row(
                ui,
                "Invert",
                |ui| {
                    toggle_switch(ui, None, &mut a.invert);
                },
                "Show popup",
                |ui| {
                    toggle_switch(ui, None, &mut a.overlay);
                },
            );
            group_heading(ui, "OUTPUT");
            setting_row(ui, "Popup label", |ui| {
                text_field(ui, Id::new(("axis-popup-label", i)), &mut a.label);
            });
            if let Some(label) = sync_axis_label(&old_name, &a.name, &a.label, &generic_label) {
                a.label = label;
            }
            if a.action == AxisAction::MediaSeek {
                form_hint(
                    ui,
                    "Native MPRIS2 seek: absolute maps finger position to the timeline; relative moves by Seek step per accumulated step. No shell command is run.",
                );
            } else {
                command_row(ui, Id::new(("axis-command", i)), &mut a.command);
            }
        });
    }
    if let Some(i) = remove {
        state.draft.axes.remove(i);
    }
    if add_clicked {
        let n = state.draft.axes.len() + 1;
        let name = format!("axis-{n}");
        state.draft.axes.push(Axis {
            name: name.clone(),
            zone: zones[0].clone(),
            axis: AxisKind::X,
            fingers: 1,
            hold_ms: 0,
            mode: AxisMode::Absolute,
            step_pct: 1.0,
            invert: false,
            label: name,
            overlay: true,
            action: crate::config::AxisAction::Command,
            on_leave: crate::config::AxisOnLeave::Continue,
            seek_step_ms: None,
            command: "true".into(),
        });
        let idx = state.draft.axes.len() - 1;
        state.focus_text = Some(Id::new(("axis-name", idx)));
    }
}

fn page_docks(ui: &mut egui::Ui, state: &mut UiState) {
    panel_heading(ui, Page::Docks.label(), Page::Docks.description());
    let zones = zone_options(&state.draft.zones);
    let focus_text = &mut state.focus_text;
    let add_clicked = ui
        .horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                action_button(
                    ui,
                    Some("add-dock"),
                    "Add dock",
                    ButtonKind::Secondary,
                    !zones.is_empty(),
                )
                .clicked()
            })
            .inner
        })
        .inner;
    ui.add_space(8.0);
    let mut remove: Option<usize> = None;
    for (i, d) in state.draft.docks.iter_mut().enumerate() {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Dock {}", i + 1))
                        .size(14.5)
                        .strong()
                        .color(COL_TEXT),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if compact_button(
                        ui,
                        Some(&format!("delete-dock-{i}")),
                        "delete",
                        ButtonKind::DangerGhost,
                        true,
                    )
                    .clicked()
                    {
                        remove = Some(i);
                    }
                });
            });
            ui.add_space(4.0);
            setting_row(ui, "Name", |ui| {
                name_edit(
                    ui,
                    Id::new(("dock-name", i)),
                    &mut d.name,
                    ui.available_width(),
                    focus_text,
                );
            });
            group_heading(ui, "TRIGGER");
            fixed_pair_row(
                ui,
                "Zone",
                |ui| {
                    required_zone_combo(ui, &format!("dock-{i}-zone"), &mut d.zone, &zones);
                },
                "Fingers",
                |ui| {
                    ui.add_sized(
                        [FIXED_W, CONTROL_H],
                        egui::DragValue::new(&mut d.fingers).range(1..=5),
                    );
                },
            );
            fixed_row(ui, "Hold", |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut d.hold_ms)
                        .range(0..=5000)
                        .speed(10)
                        .suffix(" ms"),
                );
            });
            group_heading(ui, "ITEMS");
            let mut rm_item: Option<usize> = None;
            let can_remove_item = d.items.len() > 1;
            for (j, it) in d.items.iter_mut().enumerate() {
                egui::Frame::none()
                    .fill(COL_MANTLE)
                    .stroke(Stroke::new(1.0_f32, COL_SURFACE1))
                    .rounding(0.0)
                    .inner_margin(Margin::same(8.0))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Item {}", j + 1))
                                    .size(13.0)
                                    .strong()
                                    .color(COL_TEXT),
                            );
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                if can_remove_item
                                    && compact_button(
                                        ui,
                                        Some(&format!("remove-item-{i}-{j}")),
                                        "remove",
                                        ButtonKind::DangerGhost,
                                        true,
                                    )
                                    .clicked()
                                {
                                    rm_item = Some(j);
                                }
                            });
                        });
                        ui.add_space(4.0);
                        setting_row(ui, "Label", |ui| {
                            name_edit(
                                ui,
                                Id::new(("dock-item-label", i, j)),
                                &mut it.label,
                                ui.available_width(),
                                focus_text,
                            );
                        });
                        command_row(ui, Id::new(("dock-command", i, j)), &mut it.command);
                    });
                ui.add_space(6.0);
            }
            if let Some(j) = rm_item {
                d.items.remove(j);
            }
            if d.items.len() < 12 {
                right_aligned_row(ui, |ui| {
                    if action_button(
                        ui,
                        Some(&format!("add-item-{i}")),
                        "Add item",
                        ButtonKind::Secondary,
                        true,
                    )
                    .clicked()
                    {
                        let j = d.items.len();
                        d.items.push(DockItem {
                            label: format!("Item {}", j + 1),
                            command: "true".into(),
                        });
                        *focus_text = Some(Id::new(("dock-item-label", i, j)));
                    }
                });
                ui.add_space(ROW_GAP);
            }
        });
    }
    if let Some(i) = remove {
        state.draft.docks.remove(i);
    }
    if add_clicked {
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
        let idx = state.draft.docks.len() - 1;
        state.focus_text = Some(Id::new(("dock-name", idx)));
    }
}

fn pad_map_placement_preview(ui: &mut Ui, hud: &mut crate::config::HudConfig) {
    let w = ui.available_width().max(200.0);
    let h = (w * 0.52).clamp(150.0, 220.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let margin = 10.0f32;
    let card_w = (w * 0.27).clamp(80.0, 170.0);
    let card_h = card_w * (210.0 / 256.0);
    let tx = (w - card_w - 2.0 * margin).max(0.0);
    let ty = (h - card_h - 2.0 * margin).max(0.0);
    let response = ui.interact(
        rect,
        ui.id().with("pad-map-placement-preview"),
        Sense::click_and_drag(),
    );
    if response.dragged() {
        let d = response.drag_delta();
        if tx > 0.0 {
            hud.pad_map_x = (hud.pad_map_x + f64::from(d.x) / f64::from(tx)).clamp(0.0, 1.0);
        }
        if ty > 0.0 {
            hud.pad_map_y = (hud.pad_map_y + f64::from(d.y) / f64::from(ty)).clamp(0.0, 1.0);
        }
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, COL_MANTLE);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, COL_SURFACE1));
    let cx = rect.min.x + margin + hud.pad_map_x as f32 * tx;
    let cy = rect.min.y + margin + hud.pad_map_y as f32 * ty;
    let card_rect = Rect::from_min_size(Pos2::new(cx, cy), Vec2::new(card_w, card_h));
    painter.rect_filled(card_rect, 0.0, COL_CARD);
    painter.rect_stroke(
        card_rect,
        0.0,
        Stroke::new(
            if response.hovered() { 1.5_f32 } else { 1.0_f32 },
            COL_ACCENT,
        ),
    );
    painter.text(
        Pos2::new(card_rect.min.x + 8.0, card_rect.min.y + 11.0),
        Align2::LEFT_CENTER,
        "Pad map",
        FontId::proportional(10.0),
        COL_SUBTEXT,
    );
    let pad_rect = Rect::from_min_max(
        Pos2::new(card_rect.min.x + 8.0, card_rect.min.y + 22.0),
        Pos2::new(card_rect.max.x - 8.0, card_rect.max.y - 8.0),
    );
    painter.rect_filled(pad_rect, 0.0, COL_SURFACE0);
    painter.rect_stroke(pad_rect, 0.0, Stroke::new(1.0_f32, COL_SURFACE1));
    painter.rect_filled(
        Rect::from_center_size(pad_rect.center(), Vec2::splat(6.0)),
        0.0,
        COL_ACCENT,
    );
}

fn page_theme(ui: &mut egui::Ui, state: &mut UiState) {
    panel_heading(ui, Page::Theme.label(), Page::Theme.description());
    let h = &mut state.draft.hud;
    card(ui, |ui| {
        section_heading(ui, "DOCK & POPUP GEOMETRY");
        fixed_pair_row(
            ui,
            "Item width",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut h.item_width)
                        .range(48.0..=400.0)
                        .speed(1.0)
                        .suffix(" px"),
                );
            },
            "Item height",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut h.item_height)
                        .range(24.0..=120.0)
                        .speed(1.0)
                        .suffix(" px"),
                );
            },
        );
        fixed_pair_row(
            ui,
            "Item gap",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut h.item_gap)
                        .range(0.0..=64.0)
                        .speed(1.0)
                        .suffix(" px"),
                );
            },
            "Padding",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut h.padding)
                        .range(0.0..=64.0)
                        .speed(1.0)
                        .suffix(" px"),
                );
            },
        );
        fixed_pair_row(
            ui,
            "Top margin",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut h.margin_top)
                        .range(0.0..=400.0)
                        .speed(1.0)
                        .suffix(" px"),
                );
            },
            "Font size",
            |ui| {
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut h.font_size)
                        .range(9.0..=48.0)
                        .speed(1.0)
                        .suffix(" px"),
                );
            },
        );
    });
    card(ui, |ui| {
        section_heading(ui, "PAD MAP PLACEMENT");
        ui.label(
            RichText::new(
                "Drag the pad-map card inside the monitor preview, or set exact percentages. On the desktop you can also drag the live pad map directly.",
            )
            .size(12.0)
            .color(COL_SUBTEXT),
        );
        ui.add_space(8.0);
        pad_map_placement_preview(ui, h);
        ui.add_space(8.0);
        fixed_pair_row(
            ui,
            "Horizontal position",
            |ui| {
                let mut pct = h.pad_map_x * 100.0;
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut pct)
                        .range(0.0..=100.0)
                        .speed(1.0)
                        .max_decimals(1)
                        .suffix(" %"),
                );
                h.pad_map_x = (pct / 100.0).clamp(0.0, 1.0);
            },
            "Vertical position",
            |ui| {
                let mut pct = h.pad_map_y * 100.0;
                ui.add_sized(
                    [FIXED_W, CONTROL_H],
                    egui::DragValue::new(&mut pct)
                        .range(0.0..=100.0)
                        .speed(1.0)
                        .max_decimals(1)
                        .suffix(" %"),
                );
                h.pad_map_y = (pct / 100.0).clamp(0.0, 1.0);
            },
        );
        form_hint(
            ui,
            "0 = left/top, 100 = right/bottom within the 20 px monitor inset.",
        );
    });
    card(ui, |ui| {
        section_heading(ui, "COLOURS");
        ui.label(
            RichText::new("Catppuccin Mocha palette; colours are validated as #rrggbb.")
                .size(12.0)
                .color(COL_SUBTEXT),
        );
        ui.add_space(8.0);
        let swatches: [(&str, &String); 6] = [
            ("Background", &h.background),
            ("Surface", &h.surface),
            ("Border", &h.border),
            ("Text", &h.text),
            ("Accent", &h.accent),
            ("Accent text", &h.accent_text),
        ];
        fixed_row_group(ui, "Swatches", 6.0 * 52.0 + 5.0 * 6.0, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (name, value) in swatches {
                let c = parse_hex_color(value);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(52.0, 26.0), Sense::hover());
                let painter = ui.painter_at(r);
                painter.rect_filled(r, 0.0, c);
                painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, COL_SURFACE1));
                let _ = resp.on_hover_text(format!("{name}: {value}"));
            }
        });
        color_row(ui, "Background", "background", &mut h.background);
        color_row(ui, "Surface", "surface", &mut h.surface);
        color_row(ui, "Border", "border", &mut h.border);
        color_row(ui, "Text", "text", &mut h.text);
        color_row(ui, "Accent", "accent", &mut h.accent);
        color_row(ui, "Accent text", "accent_text", &mut h.accent_text);
    });
}

fn page_raw(ui: &mut egui::Ui, state: &mut UiState) {
    panel_heading(ui, Page::Raw.label(), Page::Raw.description());
    card(ui, |ui| {
        section_heading(ui, "TOML SOURCE");
        egui::ScrollArea::vertical()
            .id_salt("raw-editor")
            .max_height(460.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let width = ui.available_width().max(160.0);
                multiline_edit(ui, Id::new("raw-toml"), &mut state.raw_text, width, 20);
            });
        ui.add_space(6.0);
        right_aligned_row(ui, |ui| {
            if action_button(
                ui,
                Some("raw-load"),
                "Load TOML",
                ButtonKind::Secondary,
                true,
            )
            .clicked()
            {
                match Config::parse(&state.raw_text) {
                    Ok(cfg) => {
                        state.draft = cfg;
                        state.raw_text = state.draft_toml();
                        state.status = Some(("Raw TOML loaded into draft".into(), true));
                    }
                    Err(e) => state.status = Some((format!("Raw TOML error: {e}"), false)),
                }
            }
        });
    });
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

fn nav_button(ui: &mut Ui, page: Page, selected: bool, name: &str) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            COL_SURFACE0
        } else if response.hovered() {
            COL_CARD
        } else {
            Color32::TRANSPARENT
        };
        let painter = ui.painter();
        if fill != Color32::TRANSPARENT {
            painter.rect_filled(rect, 0.0, fill);
        }
        if selected {
            let bar = Rect::from_min_size(
                Pos2::new(rect.left(), rect.top()),
                Vec2::new(3.0, rect.height()),
            );
            painter.rect_filled(bar, 0.0, COL_ACCENT);
        }
        let color = if selected || response.hovered() {
            COL_TEXT
        } else {
            COL_SUBTEXT
        };
        painter.text(
            Pos2::new(rect.left() + 16.0, rect.center().y),
            Align2::LEFT_CENTER,
            page.label(),
            FontId::new(14.0, FontFamily::Proportional),
            color,
        );
    }
    trace(name, rect);
    response
}

fn draw_ui(ctx: &Context, state: &mut UiState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    // Refresh raw view when entering the Raw page.
    if state.page == Page::Raw && state.last_page != Page::Raw {
        state.raw_text = state.draft_toml();
    }
    state.last_page = state.page;

    let draft_toml = state.draft_toml();
    let draft_valid = Config::parse(&draft_toml);
    let dirty = draft_toml != state.saved_toml;
    let apply_enabled = state.apply_enabled();
    let valid = draft_valid.is_ok();

    // Full-width sticky footer below both sidebar and content.
    egui::TopBottomPanel::bottom("footer")
        .exact_height(FOOTER_H)
        .frame(
            egui::Frame::none()
                .fill(COL_MANTLE)
                .stroke(Stroke::new(1.0_f32, COL_SURFACE1))
                .inner_margin(Margin::symmetric(14.0, 9.0)),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if let Some(confirm) = state.confirm {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let buttons_w = 2.0 * FIXED_W + 2.0;
                    let prompt_w = (ui.available_width() - buttons_w - 12.0).max(80.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(prompt_w, CONTROL_H),
                        Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            let text = confirm.prompt().to_string();
                            let response = ui.add(
                                egui::Label::new(RichText::new(&text).size(13.0).color(COL_YELLOW))
                                    .truncate()
                                    .sense(Sense::hover()),
                            );
                            response.on_hover_text(text);
                        },
                    );
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if action_button(
                            ui,
                            Some("confirm"),
                            confirm.confirm_label(),
                            ButtonKind::Danger,
                            true,
                        )
                        .clicked()
                        {
                            perform_confirm(state, confirm, &mut actions);
                        }
                        if action_button(
                            ui,
                            Some("keep-editing"),
                            "Keep editing",
                            ButtonKind::Secondary,
                            true,
                        )
                        .clicked()
                        {
                            state.confirm = None;
                        }
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let buttons_w = 5.0 * FIXED_W + 8.0;
                    let status_w = (ui.available_width() - buttons_w - 12.0).max(80.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(status_w, CONTROL_H),
                        Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            let (dot_color, pill) = if dirty || apply_enabled {
                                (
                                    COL_YELLOW,
                                    if dirty {
                                        "Unsaved changes"
                                    } else {
                                        "Saved, not applied"
                                    },
                                )
                            } else {
                                (COL_GREEN, "No unsaved changes")
                            };
                            let (text, text_color, full) = if let Some((msg, ok)) = &state.status {
                                let color = if *ok {
                                    if msg.contains("not applied") || msg.contains("loaded") {
                                        COL_YELLOW
                                    } else {
                                        COL_GREEN
                                    }
                                } else {
                                    COL_RED
                                };
                                let full = format!("{pill} · {msg}");
                                (full.clone(), color, full)
                            } else if let Err(e) = &draft_valid {
                                let full = format!("Invalid: {e}");
                                (full.clone(), COL_RED, full)
                            } else {
                                (pill.to_string(), dot_color, pill.to_string())
                            };
                            let (dot_rect, _) =
                                ui.allocate_exact_size(Vec2::new(8.0, CONTROL_H), Sense::hover());
                            ui.painter().rect_filled(
                                Rect::from_center_size(dot_rect.center(), Vec2::splat(8.0)),
                                0.0,
                                dot_color,
                            );
                            let response = ui.add(
                                egui::Label::new(RichText::new(&text).size(12.0).color(text_color))
                                    .truncate()
                                    .sense(Sense::hover()),
                            );
                            response.on_hover_text(full);
                        },
                    );
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if action_button(
                            ui,
                            Some("save-apply"),
                            "Save & Apply",
                            ButtonKind::Primary,
                            valid,
                        )
                        .clicked()
                        {
                            match state.save_and_apply() {
                                Ok(cfg) => actions.push(UiAction::Apply(Box::new(cfg))),
                                Err(e) => state.status = Some((e, false)),
                            }
                        }
                        if action_button(
                            ui,
                            Some("apply"),
                            "Apply",
                            ButtonKind::Secondary,
                            valid && apply_enabled,
                        )
                        .clicked()
                        {
                            match state.apply_draft() {
                                Ok(cfg) => actions.push(UiAction::Apply(Box::new(cfg))),
                                Err(e) => state.status = Some((e, false)),
                            }
                        }
                        if action_button(ui, Some("close"), "Close", ButtonKind::Ghost, true)
                            .clicked()
                        {
                            state.confirm = if state.dirty() {
                                Some(Confirm::Close)
                            } else {
                                state.close = true;
                                None
                            };
                        }
                        if action_button(
                            ui,
                            Some("reload"),
                            "Reload from file",
                            ButtonKind::Ghost,
                            true,
                        )
                        .clicked()
                        {
                            if state.dirty() {
                                state.confirm = Some(Confirm::Reload);
                            } else {
                                state.do_reload();
                            }
                        }
                        if action_button(
                            ui,
                            Some("reset"),
                            "Reset defaults",
                            ButtonKind::Ghost,
                            true,
                        )
                        .clicked()
                        {
                            if state.dirty() {
                                state.confirm = Some(Confirm::Reset);
                            } else {
                                state.do_reset();
                            }
                        }
                    });
                });
            }
        });

    egui::SidePanel::left("nav")
        .resizable(false)
        .exact_width(SIDEBAR_W)
        .frame(
            egui::Frame::none()
                .fill(COL_MANTLE)
                .inner_margin(Margin::symmetric(12.0, 12.0)),
        )
        .show(ctx, |ui| {
            ui.add_space(2.0);
            ui.label(RichText::new("Touchpad").size(20.0).color(COL_TEXT));
            ui.label(RichText::new("Toolkit").size(20.0).color(COL_ACCENT));
            ui.add_space(2.0);
            ui.label(RichText::new("Settings").size(11.5).color(COL_SUBTEXT));
            ui.add_space(12.0);
            for (page, name) in [
                (Page::Device, "nav-device"),
                (Page::Engine, "nav-engine"),
                (Page::Bindings, "nav-bindings"),
                (Page::Sequences, "nav-sequences"),
                (Page::Axes, "nav-axes"),
                (Page::Docks, "nav-docks"),
                (Page::Theme, "nav-theme"),
            ] {
                let response = nav_button(ui, page, state.page == page, name);
                if response.clicked() {
                    state.page = page;
                    state.confirm = None;
                }
                ui.add_space(2.0);
            }
            ui.with_layout(Layout::bottom_up(egui::Align::LEFT), |ui| {
                ui.add_space(4.0);
                let file = state
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("config.toml");
                let caption = ui.add(
                    egui::Label::new(
                        RichText::new(format!("X11 · {file}"))
                            .size(11.0)
                            .color(COL_SUBTEXT),
                    )
                    .truncate()
                    .sense(Sense::hover()),
                );
                caption.on_hover_text(state.path.display().to_string());
                ui.add_space(8.0);
                let raw = nav_button(ui, Page::Raw, state.page == Page::Raw, "nav-raw");
                if raw.clicked() {
                    state.page = Page::Raw;
                    state.confirm = None;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    let auto_switch = toggle_switch(ui, Some("auto-save"), &mut state.auto_save);
                    let auto_label = ui.add(
                        egui::Label::new(
                            RichText::new("Auto save").size(12.5).color(if state.auto_save {
                                COL_TEXT
                            } else {
                                COL_SUBTEXT
                            }),
                        )
                        .sense(Sense::click()),
                    );
                    if auto_label.clicked() {
                        state.auto_save = !state.auto_save;
                    }
                    let _ = auto_switch.on_hover_text(
                        "Automatically save valid edits without applying them to the running session.",
                    );
                });
                ui.add_space(4.0);
            });
        });

    egui::CentralPanel::default()
        .frame(
            egui::Frame::none()
                .fill(COL_BASE)
                .inner_margin(Margin::symmetric(16.0, 12.0)),
        )
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("config_panel", state.page.slug()))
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

    // Auto-save valid, dirty drafts without applying them to the running session.
    state.auto_save_if_enabled();
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_name_syncs_auto_popup_label_but_preserves_custom_label() {
        assert_eq!(
            sync_axis_label("volume", "master-volume", "", "Axis 1"),
            Some("master-volume".into())
        );
        assert_eq!(
            sync_axis_label("volume", "master-volume", "volume", "Axis 1"),
            Some("master-volume".into())
        );
        assert_eq!(
            sync_axis_label("volume", "master-volume", "Axis 1", "Axis 1"),
            Some("master-volume".into())
        );
        assert_eq!(
            sync_axis_label("volume", "master-volume", "Speaker", "Axis 1"),
            None,
            "custom popup label must be preserved"
        );
        assert_eq!(
            sync_axis_label("volume", "volume", "Axis 1", "Axis 1"),
            None,
            "unchanged name must not rewrite label"
        );
        assert_eq!(
            sync_axis_label("Axis 1", "volume", "Axis 1", "Axis 1"),
            Some("volume".into()),
            "stale generic Axis N label migrates to the axis name"
        );
    }

    fn contrast_ratio(a: Color32, b: Color32) -> f32 {
        fn channel(v: u8) -> f32 {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        let lum = |c: Color32| {
            0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
        };
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn xlib_keysym_unicode_and_modifier_mapping() {
        assert_eq!(keysym_to_char(0x0100_00e9), Some('é'));
        assert_eq!(keysym_to_char(0x0100_3042), Some('あ'));
        assert_eq!(keysym_to_char(0xff0d), None);
        let mods = modifiers_from_xlib_state((1 << 0) | (1 << 2));
        assert!(mods.shift && mods.ctrl && mods.command && !mods.alt);
        let none = modifiers_from_xlib_state(0);
        assert!(!none.shift && !none.ctrl && !none.command && !none.alt);
    }

    #[test]
    fn palette_text_contrast_is_readable_on_surfaces_and_accents() {
        assert!(contrast_ratio(COL_TEXT, COL_BASE) >= 7.0);
        assert!(contrast_ratio(COL_SUBTEXT, COL_CARD) >= 4.5);
        assert!(contrast_ratio(COL_SUBTEXT, COL_SURFACE0) >= 4.5);
        // Lavender accent backgrounds require dark text; light text has poor contrast.
        assert!(contrast_ratio(COL_ACCENT, COL_CRUST) >= 7.0);
        assert!(contrast_ratio(COL_ACCENT, COL_TEXT) < 3.0);
        // Inactive/overlapping pad-editor zones are opaque dark lavender with light text.
        assert!(contrast_ratio(COL_ZONE_IDLE, COL_TEXT) >= 7.0);
        // Red danger fills likewise use dark text.
        assert!(contrast_ratio(COL_RED, COL_CRUST) >= 5.0);
    }

    #[test]
    fn ui_style_uses_catppuccin_mocha_with_lavender_accent() {
        let style = ui_style();
        assert_eq!(style.visuals.panel_fill, COL_BASE);
        assert_eq!(style.visuals.extreme_bg_color, COL_CRUST);
        assert_eq!(style.visuals.widgets.inactive.bg_fill, COL_SURFACE0);
        assert_eq!(style.visuals.widgets.active.bg_fill, COL_ACCENT);
        assert_eq!(style.visuals.selection.bg_fill, COL_ACCENT);
        assert_eq!(COL_ACCENT.to_array(), [0xb4, 0xbe, 0xfe, 0xff]);
        assert_eq!(style.spacing.combo_width, 120.0);
        // All toolkit UI corners are square.
        assert_eq!(style.visuals.window_rounding, egui::Rounding::ZERO);
        assert_eq!(style.visuals.menu_rounding, egui::Rounding::ZERO);
        for w in [
            &style.visuals.widgets.noninteractive,
            &style.visuals.widgets.inactive,
            &style.visuals.widgets.hovered,
            &style.visuals.widgets.active,
            &style.visuals.widgets.open,
        ] {
            assert_eq!(w.rounding, egui::Rounding::ZERO);
        }
    }

    #[test]
    fn form_controls_share_height_and_fixed_width() {
        let ctx = Context::default();
        ctx.set_style(ui_style());
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(820.0, 640.0))),
            ..Default::default()
        };
        let mut heights = (0.0f32, 0.0f32);
        let mut widths = (0.0f32, 0.0f32);
        let mut text = "sample".to_string();
        test_support::clear();
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let edit = singleline_edit(ui, Id::new("height-test"), &mut text, FIXED_W);
                centered_combo(
                    ui,
                    "height-test-combo",
                    "sample",
                    Some("height-test-combo"),
                    |_| {},
                );
                let combo = test_support::get("height-test-combo").unwrap();
                heights = (edit.response.rect.height(), combo.height());
                // TextEditOutput.response.rect is the inner rect; add horizontal margin.
                widths = (edit.response.rect.width() + 16.0, combo.width());
            });
        });
        assert_eq!(heights.0, CONTROL_H);
        assert_eq!(
            heights.0, heights.1,
            "text input and combo must share one control height"
        );
        assert!(
            (widths.0 - widths.1).abs() <= 1.0,
            "fixed-width text input and combo should match: {widths:?}"
        );
        assert!((widths.0 - FIXED_W).abs() <= 1.0, "fixed width {widths:?}");
    }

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
            action: crate::config::AxisAction::Command,
            on_leave: crate::config::AxisOnLeave::Continue,
            seek_step_ms: None,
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
        assert_eq!(
            cfg.axes
                .iter()
                .find(|a| a.name == "a")
                .expect("test axis")
                .zone,
            "edge-top"
        );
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
        let size = Vec2::new(820.0, 1200.0);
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
        apply_ui_theme(&ctx);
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
        apply_ui_theme(&ctx);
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
        assert_eq!(st.draft.axes[0].label, st.draft.axes[0].name);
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
