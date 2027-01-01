//! X11 HUD (PLAN.md §7.1–§7.4): click-through ARGB overlays with **tight window
//! geometry** — one small top-centre popup window (dock or axis slider) and one small
//! top-right pad-map window. Transparent full-screen/strip windows are avoided so
//! compositor blur/shadows only cover the visible widget.

pub mod painter;
pub mod x11;

use std::collections::BTreeMap;
use std::os::fd::RawFd;

use egui::text::LayoutJob;
use egui::{
    Align2, Color32, Context, FontId, FullOutput, Id, LayerId, Order, Pos2, RawInput, Rect, Stroke,
    Vec2,
};
use x11rb::protocol::xproto::Visualid;

use crate::config::{AxisAction, Config, HudConfig};
use crate::engine::Output;
use crate::gl::egl::EglContext;
use crate::media::MediaPopupData;
use crate::zones::Zone;
use painter::{EguiPainter, parse_hex_color};
use x11::OverlayWindow;

pub const MAP_MARGIN: f32 = 20.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Popup {
    Dock {
        items: Vec<String>,
        selected: usize,
    },
    Axis {
        label: String,
        value: f64,
        value_pct: f64,
    },
    Media {
        title: String,
        preview_us: i64,
        duration_us: i64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PadMapData {
    pub device: String,
    pub width_mm: f64,
    pub height_mm: f64,
    pub zones: BTreeMap<String, Zone>,
    pub contacts: Vec<(f64, f64)>,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HudModel {
    pub theme: HudConfig,
    pub popup: Option<Popup>,
    pub pad_map: Option<PadMapData>,
}

impl HudModel {
    pub fn new(theme: HudConfig) -> Self {
        Self {
            theme,
            popup: None,
            pad_map: None,
        }
    }
    pub fn is_visible(&self) -> bool {
        self.popup.is_some() || self.pad_map.is_some()
    }
    pub fn set_pad_map(&mut self, data: Option<PadMapData>) -> bool {
        if self.pad_map == data {
            false
        } else {
            self.pad_map = data;
            true
        }
    }
    pub fn set_media_popup(&mut self, data: Option<MediaPopupData>) -> bool {
        match data {
            Some(d) => {
                let next = Popup::Media {
                    title: d.title,
                    preview_us: d.preview_us,
                    duration_us: d.duration_us,
                };
                if self.popup.as_ref() == Some(&next) {
                    false
                } else {
                    self.popup = Some(next);
                    true
                }
            }
            None => {
                if matches!(self.popup, Some(Popup::Media { .. })) {
                    self.popup = None;
                    true
                } else {
                    false
                }
            }
        }
    }
    pub fn apply_outputs(&mut self, outputs: &[Output], config: &Config) -> bool {
        let mut changed = false;
        for out in outputs {
            match out {
                Output::DockOpened { dock, item } => {
                    if let Some(d) = config.docks.get(*dock) {
                        self.popup = Some(Popup::Dock {
                            items: d.items.iter().map(|i| i.label.clone()).collect(),
                            selected: *item,
                        });
                        changed = true;
                    }
                }
                Output::DockSelectionChanged { item, .. } => {
                    if let Some(Popup::Dock { selected, .. }) = &mut self.popup {
                        *selected = *item;
                        changed = true;
                    }
                }
                Output::DockClosed { .. } => {
                    if matches!(self.popup, Some(Popup::Dock { .. })) {
                        self.popup = None;
                        changed = true;
                    }
                }
                Output::AxisOpened {
                    axis,
                    value,
                    value_pct,
                    overlay,
                } => {
                    if *overlay
                        && let Some(a) = config.axes.get(*axis)
                        && a.action == AxisAction::Command
                    {
                        self.popup = Some(Popup::Axis {
                            label: a.label.clone(),
                            value: *value,
                            value_pct: *value_pct,
                        });
                        changed = true;
                    }
                }
                Output::AxisChanged { axis, update } => {
                    if let Some(Popup::Axis {
                        label,
                        value,
                        value_pct,
                    }) = &mut self.popup
                        && config
                            .axes
                            .get(*axis)
                            .is_some_and(|a| a.action == AxisAction::Command && a.label == *label)
                    {
                        *value = update.value;
                        *value_pct = update.value_pct;
                        changed = true;
                    }
                }
                Output::AxisClosed { axis, .. } | Output::AxisLeft { axis, .. } => {
                    if let Some(Popup::Axis { label, .. }) = &self.popup
                        && config
                            .axes
                            .get(*axis)
                            .is_some_and(|a| a.action == AxisAction::Command && a.label == *label)
                    {
                        self.popup = None;
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// Pure layout (all coordinates local to a tight overlay window unless noted)
// ---------------------------------------------------------------------------

/// Returns `(window_width, item_width)` for the dock on a monitor `monitor_w` wide.
pub fn dock_metrics(monitor_w: f32, hud: &HudConfig, n: usize) -> (f32, f32) {
    let margin = hud.margin_top as f32;
    let gap = hud.item_gap as f32;
    let padding = hud.padding as f32;
    let n_f = n.max(1) as f32;
    let avail = (monitor_w - 2.0 * margin).max(1.0);
    let pref_item = hud.item_width as f32;
    let mut item_w = pref_item;
    let total_pref = 2.0 * padding + n_f * pref_item + (n_f - 1.0) * gap;
    if total_pref > avail {
        item_w = ((avail - 2.0 * padding - (n_f - 1.0) * gap) / n_f).max(8.0);
    }
    let total = (2.0 * padding + n_f * item_w + (n_f - 1.0) * gap).min(monitor_w.max(1.0));
    (total, item_w)
}

pub fn axis_metrics(monitor_w: f32, hud: &HudConfig) -> (f32, f32) {
    let margin = hud.margin_top as f32;
    let pref = 3.0 * hud.item_width + 2.0 * hud.item_gap;
    let w = (pref as f32).min((monitor_w - 2.0 * margin).max(48.0));
    (w, hud.item_height as f32)
}

pub fn media_metrics(monitor_w: f32, hud: &HudConfig) -> (f32, f32) {
    let (w, axis_h) = axis_metrics(monitor_w, hud);
    let extra = (hud.font_size as f32 * 0.65 + 10.0).max(14.0);
    (w, axis_h + extra)
}

/// Format an MPRIS timestamp as `m:ss` or `h:mm:ss` (durations >= 1 hour).
pub fn format_media_time(us: i64) -> String {
    let total_s = (us.max(0) / 1_000_000) as u64;
    let (h, m, s) = (total_s / 3600, (total_s % 3600) / 60, total_s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadMapLayout {
    pub card_w: f32,
    pub card_h: f32,
    pub header: Rect,
    pub pad: Rect,
}

/// Tight local layout of the pad-map card. The card's top-left corner is (0,0).
pub fn pad_map_layout(monitor_w: f32, monitor_h: f32, data: &PadMapData) -> PadMapLayout {
    let pad_pad = 8.0f32;
    let header_h = 22.0f32;
    let max_card_w = 256.0f32.min((monitor_w - 2.0 * MAP_MARGIN).max(96.0));
    let max_pad_w = (max_card_w - 2.0 * pad_pad).max(24.0);
    let avail_h = (monitor_h - 2.0 * MAP_MARGIN - header_h - 2.0 * pad_pad - 4.0).max(40.0);
    let aspect = (data.height_mm / data.width_mm.max(1.0)) as f32;
    let mut pad_w = max_pad_w;
    let mut pad_h = pad_w * aspect;
    if pad_h > avail_h {
        pad_h = avail_h;
        pad_w = (pad_h / aspect.max(0.01)).clamp(1.0, max_pad_w);
        pad_h = (pad_w * aspect).min(avail_h);
    }
    let card_w = pad_w + 2.0 * pad_pad;
    let card_h = header_h + pad_h + 2.0 * pad_pad + 4.0;
    let header = Rect::from_min_size(
        Pos2::new(pad_pad, pad_pad - 2.0),
        Vec2::new(pad_w, header_h),
    );
    let pad = Rect::from_min_size(
        Pos2::new(pad_pad, header.max.y + 2.0),
        Vec2::new(pad_w, pad_h),
    );
    PadMapLayout {
        card_w,
        card_h,
        header,
        pad,
    }
}

/// Monitor-local top-left position of the popup window (centred, margin_top below top).
pub fn popup_origin(monitor_w: f32, window_w: f32, hud: &HudConfig) -> (u16, u16) {
    let x = ((monitor_w - window_w) / 2.0).max(0.0).round() as u16;
    (
        x,
        hud.margin_top.round().clamp(0.0, f64::from(u16::MAX)) as u16,
    )
}

fn map_travel(monitor_extent: f32, card_extent: f32) -> f32 {
    (monitor_extent - card_extent - 2.0 * MAP_MARGIN).max(0.0)
}

/// Monitor-local top-left position of the pad-map card from normalized `[hud]`
/// `pad_map_x`/`pad_map_y` (0 = left/top inset, 1 = right/bottom inset).
pub fn map_origin(
    monitor_w: f32,
    monitor_h: f32,
    card_w: f32,
    card_h: f32,
    hud: &HudConfig,
) -> (u16, u16) {
    let x = MAP_MARGIN + (hud.pad_map_x as f32).clamp(0.0, 1.0) * map_travel(monitor_w, card_w);
    let y = MAP_MARGIN + (hud.pad_map_y as f32).clamp(0.0, 1.0) * map_travel(monitor_h, card_h);
    (
        x.max(0.0).round().min(f32::from(u16::MAX)) as u16,
        y.max(0.0).round().min(f32::from(u16::MAX)) as u16,
    )
}

/// Clamp a dragged monitor-local origin so the whole card stays within the inset area.
pub fn clamp_map_origin(
    monitor_w: f32,
    monitor_h: f32,
    card_w: f32,
    card_h: f32,
    x: f32,
    y: f32,
) -> (u16, u16) {
    let tx = map_travel(monitor_w, card_w);
    let ty = map_travel(monitor_h, card_h);
    let x = MAP_MARGIN + (x - MAP_MARGIN).clamp(0.0, tx);
    let y = MAP_MARGIN + (y - MAP_MARGIN).clamp(0.0, ty);
    (
        x.max(0.0).round().min(f32::from(u16::MAX)) as u16,
        y.max(0.0).round().min(f32::from(u16::MAX)) as u16,
    )
}

/// Convert a monitor-local origin back to normalized `[hud]` pad-map position.
pub fn normalized_map_origin(
    monitor_w: f32,
    monitor_h: f32,
    card_w: f32,
    card_h: f32,
    x: u16,
    y: u16,
) -> (f64, f64) {
    let tx = map_travel(monitor_w, card_w);
    let ty = map_travel(monitor_h, card_h);
    let nx = if tx > 0.0 {
        ((f32::from(x) - MAP_MARGIN) / tx).clamp(0.0, 1.0) as f64
    } else {
        0.5
    };
    let ny = if ty > 0.0 {
        ((f32::from(y) - MAP_MARGIN) / ty).clamp(0.0, 1.0) as f64
    } else {
        0.5
    };
    (nx, ny)
}

// ---------------------------------------------------------------------------
// Painting (each window only paints its own tight area)
// ---------------------------------------------------------------------------

fn paint_dock(
    ctx: &Context,
    theme: &HudConfig,
    items: &[String],
    selected: usize,
    bar_w: f32,
    bar_h: f32,
) {
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("popup")));
    let bg = parse_hex_color(&theme.background);
    let surface = parse_hex_color(&theme.surface);
    let border = parse_hex_color(&theme.border);
    let text = parse_hex_color(&theme.text);
    let accent = parse_hex_color(&theme.accent);
    let accent_text = parse_hex_color(&theme.accent_text);
    let bar = Rect::from_min_size(Pos2::ZERO, Vec2::new(bar_w, bar_h));
    // Square UIs throughout; any outer window rounding is the compositor's alone.
    painter.rect_filled(bar, 0.0, bg);
    painter.rect_stroke(bar, 0.0, Stroke::new(1.0_f32, border));
    let padding = theme.padding as f32;
    let gap = theme.item_gap as f32;
    let (_, item_w) = dock_metrics(bar_w, theme, items.len());
    let inner_h = (bar.height() - 2.0 * padding).max(8.0);
    for (i, label) in items.iter().enumerate() {
        let x = padding + i as f32 * (item_w + gap);
        let rect = Rect::from_min_size(Pos2::new(x, padding), Vec2::new(item_w, inner_h));
        let sel = i == selected;
        painter.rect_filled(rect, 0.0, if sel { accent } else { surface });
        let p = painter.with_clip_rect(rect.shrink2(Vec2::new(2.0, 0.0)));
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(theme.font_size as f32),
            if sel { accent_text } else { text },
        );
    }
}

fn paint_axis(
    ctx: &Context,
    theme: &HudConfig,
    label: &str,
    value: f64,
    value_pct: f64,
    w: f32,
    h: f32,
) {
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("popup")));
    let bg = parse_hex_color(&theme.background);
    let surface = parse_hex_color(&theme.surface);
    let border = parse_hex_color(&theme.border);
    let text = parse_hex_color(&theme.text);
    let accent = parse_hex_color(&theme.accent);
    let accent_text = parse_hex_color(&theme.accent_text);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
    painter.rect_filled(rect, 0.0, bg);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, border));
    let padding = theme.padding as f32;
    let track = rect.shrink2(Vec2::new(padding, padding));
    let tr = 0.0;
    painter.rect_filled(track, tr, surface);
    painter.rect_stroke(track, tr, Stroke::new(1.0_f32, border));
    let frac = (value as f32).clamp(0.0, 1.0);
    let mut fill = track;
    fill.set_width((track.width() * frac).max(if frac > 0.0 { 2.0 } else { 0.0 }));
    if fill.width() > 0.0 {
        painter.rect_filled(fill, tr, accent);
    }
    let fill_end = fill.min.x + fill.width();
    let text_clip = track.shrink2(Vec2::new(8.0, 0.0));
    let label_pos = Pos2::new(text_clip.min.x, track.center().y);
    let pct = format!("{}%", value_pct.round() as i32);
    let pct_pos = Pos2::new(text_clip.max.x, track.center().y);
    let font = FontId::proportional(theme.font_size as f32);
    let draw_text = |clip: Rect, color: Color32| {
        if clip.width() <= 0.0 || clip.height() <= 0.0 {
            return;
        }
        let p = painter.with_clip_rect(clip);
        p.text(label_pos, Align2::LEFT_CENTER, label, font.clone(), color);
        p.text(pct_pos, Align2::RIGHT_CENTER, &pct, font.clone(), color);
    };
    // Color the text per region: dark on the accent fill, light on the unfilled track.
    if fill_end > text_clip.min.x {
        let dark_clip = Rect::from_min_max(
            text_clip.min,
            Pos2::new(fill_end.min(text_clip.max.x), text_clip.max.y),
        );
        draw_text(dark_clip, accent_text);
    }
    if fill_end < text_clip.max.x {
        let light_clip = Rect::from_min_max(
            Pos2::new(fill_end.max(text_clip.min.x), text_clip.min.y),
            text_clip.max,
        );
        draw_text(light_clip, text);
    }
}

fn paint_media(
    ctx: &Context,
    theme: &HudConfig,
    title: &str,
    preview_us: i64,
    duration_us: i64,
    w: f32,
    h: f32,
) {
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("popup")));
    let bg = parse_hex_color(&theme.background);
    let surface = parse_hex_color(&theme.surface);
    let border = parse_hex_color(&theme.border);
    let text = parse_hex_color(&theme.text);
    let accent = parse_hex_color(&theme.accent);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
    painter.rect_filled(rect, 0.0, bg);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, border));
    let padding = theme.padding as f32;
    let font = FontId::proportional(theme.font_size as f32);
    let time = format!(
        "{} / {}",
        format_media_time(preview_us),
        format_media_time(duration_us)
    );
    let row = Rect::from_min_max(
        Pos2::new(padding, padding * 0.4),
        Pos2::new(w - padding, padding * 0.4 + theme.font_size as f32 + 6.0),
    );
    let p = painter.with_clip_rect(row);
    // Reserve the time column first; elide the title into the remaining width so
    // long media names can never overlap the duration/time readout.
    let time_galley = p.layout_no_wrap(time, font.clone(), text);
    let gap = 10.0f32;
    let title_w = (row.width() - time_galley.size().x - gap).max(0.0);
    let mut job = LayoutJob::simple_singleline(title.to_string(), font, text);
    job.wrap.max_width = title_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let title_galley = p.layout_job(job);
    p.galley(
        Pos2::new(row.min.x, row.center().y - title_galley.size().y / 2.0),
        title_galley,
        text,
    );
    p.galley(
        Pos2::new(
            row.max.x - time_galley.size().x,
            row.center().y - time_galley.size().y / 2.0,
        ),
        time_galley,
        text,
    );
    let track_h = 10.0f32.min((h - row.height() - padding).max(6.0));
    let track = Rect::from_min_max(
        Pos2::new(padding, h - padding - track_h),
        Pos2::new(w - padding, h - padding),
    );
    let tr = 0.0;
    painter.rect_filled(track, tr, surface);
    painter.rect_stroke(track, tr, Stroke::new(1.0_f32, border));
    let frac = if duration_us > 0 {
        (preview_us as f64 / duration_us as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let mut fill = track;
    fill.set_width((track.width() * frac).max(if frac > 0.0 { 2.0 } else { 0.0 }));
    if fill.width() > 0.0 {
        painter.rect_filled(fill, tr, accent);
    }
}

fn paint_pad_map(ctx: &Context, theme: &HudConfig, data: &PadMapData, layout: &PadMapLayout) {
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("map")));
    let bg = parse_hex_color(&theme.background);
    let surface = parse_hex_color(&theme.surface);
    let border = parse_hex_color(&theme.border);
    let text = parse_hex_color(&theme.text);
    let accent = parse_hex_color(&theme.accent);
    let accent_text = parse_hex_color(&theme.accent_text);
    let card = Rect::from_min_size(Pos2::ZERO, Vec2::new(layout.card_w, layout.card_h));
    painter.rect_filled(card, 0.0, bg);
    painter.rect_stroke(card, 0.0, Stroke::new(1.0_f32, border));
    let title = if data.paused {
        format!("{} (Paused)", data.device)
    } else {
        data.device.clone()
    };
    let p = painter.with_clip_rect(layout.header);
    p.text(
        Pos2::new(layout.header.min.x, layout.header.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.0),
        text,
    );
    let pad_rect = layout.pad;
    painter.rect_filled(pad_rect, 0.0, surface);
    painter.rect_stroke(pad_rect, 0.0, Stroke::new(1.0_f32, border));
    for zone in data.zones.values() {
        let rect = Rect::from_min_max(
            Pos2::new(
                pad_rect.min.x + zone.x as f32 * pad_rect.width(),
                pad_rect.min.y + zone.y as f32 * pad_rect.height(),
            ),
            Pos2::new(
                pad_rect.min.x + (zone.x + zone.w) as f32 * pad_rect.width(),
                pad_rect.min.y + (zone.y + zone.h) as f32 * pad_rect.height(),
            ),
        );
        let fill = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 60);
        painter.rect_filled(rect, 0.0, fill);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, accent));
        if rect.width() >= 24.0 && rect.height() >= 12.0 {
            let p = painter.with_clip_rect(rect);
            p.text(
                rect.min + Vec2::new(3.0, 2.0),
                Align2::LEFT_TOP,
                &zone.name,
                FontId::proportional(9.0),
                text,
            );
        }
    }
    for (x, y) in &data.contacts {
        let c = Pos2::new(
            pad_rect.min.x + *x as f32 * pad_rect.width(),
            pad_rect.min.y + *y as f32 * pad_rect.height(),
        );
        painter.circle_filled(c, 4.0, accent_text);
        painter.circle_stroke(c, 4.0, Stroke::new(1.0_f32, text));
    }
}

// ---------------------------------------------------------------------------
// Runtime windows + lazy GL (one EGL context/painter per tight window)
// ---------------------------------------------------------------------------

struct HudGl {
    egl: EglContext,
    gl: glow::Context,
    painter: EguiPainter,
}

impl HudGl {
    /// # Safety
    /// The EGL context must be current on the calling thread.
    unsafe fn new(window_id: u32, visual_id: Visualid) -> Result<Self, String> {
        unsafe {
            let mut egl = EglContext::new(window_id, visual_id, false)?;
            let ptr = egl.proc_address("glGetString");
            let renderer = if ptr.is_null() {
                String::new()
            } else {
                type GlGetString = unsafe extern "system" fn(u32) -> *const i8;
                let f: GlGetString = std::mem::transmute(ptr);
                let p = f(glow::RENDERER);
                if p.is_null() {
                    String::new()
                } else {
                    std::ffi::CStr::from_ptr(p)
                        .to_string_lossy()
                        .to_ascii_lowercase()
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
                egl.close();
                return Err(format!(
                    "software GL renderer {renderer:?} rejected for HUD (set TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1 only for tests)"
                ));
            }
            let gl = glow::Context::from_loader_function(|name| {
                let c = std::ffi::CString::new(name).map_err(|_| ()).unwrap();
                egl.proc_address(c.to_str().unwrap_or("")) as *const _
            });
            let painter = EguiPainter::new(&gl)?;
            Ok(Self { egl, gl, painter })
        }
    }
}

impl Drop for HudGl {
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

struct Surface {
    window: OverlayWindow,
    egui_ctx: Context,
    gl: Option<HudGl>,
    dirty: bool,
    painted: bool,
    // Last geometry (monitor-local x, y, width, height) to detect changes.
    geometry: Option<(u16, u16, u16, u16)>,
}

impl Surface {
    fn new() -> Result<Self, String> {
        Ok(Self {
            window: OverlayWindow::new()?,
            egui_ctx: Context::default(),
            gl: None,
            dirty: true,
            painted: false,
            geometry: None,
        })
    }

    fn hide(&mut self) -> Result<(), String> {
        if self.window.is_mapped() {
            self.window.hide()?;
        }
        self.geometry = None;
        self.painted = false;
        self.dirty = true;
        Ok(())
    }

    fn prepare(&mut self, x: u16, y: u16, w: u16, h: u16, interactive: bool) -> Result<(), String> {
        let changed = self.window.set_geometry(x, y, w, h)?;
        if interactive {
            self.window.set_input_rect(w, h)?;
        }
        if changed || self.geometry != Some((x, y, w, h)) {
            self.geometry = Some((x, y, w, h));
            self.dirty = true;
            self.painted = false;
        }
        if !self.window.is_mapped() {
            self.window.show()?;
            self.painted = false;
            self.dirty = true;
        }
        Ok(())
    }

    fn paint(
        &mut self,
        w: u16,
        h: u16,
        draw: impl FnOnce(&Context, f32, f32),
    ) -> Result<(), String> {
        if let Some(gl) = self.gl.as_mut() {
            gl.egl.make_current()?;
        } else {
            let gl = unsafe { HudGl::new(self.window.window(), self.window.visual_id())? };
            self.gl = Some(gl);
        }
        let gl = self.gl.as_mut().unwrap();
        gl.egl.make_current()?;
        let (wf, hf) = (f32::from(w), f32::from(h));
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(wf, hf))),
            ..Default::default()
        };
        let mut draw = Some(draw);
        let FullOutput {
            shapes,
            textures_delta,
            ..
        } = self.egui_ctx.run(raw, |ctx| {
            if let Some(f) = draw.take() {
                f(ctx, wf, hf);
            }
        });
        let prims = self.egui_ctx.tessellate(shapes, 1.0);
        unsafe {
            gl.painter.paint(
                &gl.gl,
                [u32::from(w), u32::from(h)],
                1.0,
                &prims,
                &textures_delta,
            );
        }
        gl.egl.swap_buffers()?;
        self.dirty = false;
        self.painted = true;
        Ok(())
    }

    fn process_events(&mut self) -> crate::hud::x11::HudX11Events {
        let ev = self.window.process_events();
        if ev.expose && self.window.is_mapped() {
            self.dirty = true;
            self.painted = false;
        }
        if ev.restack && self.window.is_mapped() {
            let _ = self.window.raise();
        }
        ev
    }
}

pub struct Hud {
    popup: Surface,
    map: Surface,
    model: HudModel,
    popup_dirty: bool,
    map_dirty: bool,
    map_pos_override: Option<(u16, u16)>,
    map_drag_moved: bool,
    map_drag_settled: bool,
    settled_map_position: Option<(f64, f64)>,
}

impl Hud {
    pub fn new(theme: HudConfig) -> Result<Self, String> {
        Ok(Self {
            popup: Surface::new()?,
            map: Surface::new()?,
            model: HudModel::new(theme),
            popup_dirty: true,
            map_dirty: true,
            map_pos_override: None,
            map_drag_moved: false,
            map_drag_settled: false,
            settled_map_position: None,
        })
    }

    pub fn raw_fds(&self) -> Vec<RawFd> {
        vec![self.popup.window.raw_fd(), self.map.window.raw_fd()]
    }

    pub fn popup_window_id(&self) -> u32 {
        self.popup.window.window()
    }

    pub fn map_window_id(&self) -> u32 {
        self.map.window.window()
    }

    pub fn popup_mapped(&self) -> bool {
        self.popup.window.is_mapped()
    }

    pub fn map_mapped(&self) -> bool {
        self.map.window.is_mapped()
    }

    pub fn has_visible_popup(&self) -> bool {
        self.model.popup.is_some()
    }

    pub fn apply_outputs(&mut self, outputs: &[Output], config: &Config) {
        if self.model.apply_outputs(outputs, config) {
            self.popup_dirty = true;
        }
    }

    pub fn set_theme(&mut self, theme: HudConfig) {
        if self.model.theme != theme {
            self.model.theme = theme;
            self.popup_dirty = true;
            self.map_dirty = true;
            self.map_pos_override = None;
        }
    }

    /// Normalized pad-map position resulting from the latest mouse drag release.
    pub fn take_map_settled(&mut self) -> Option<(f64, f64)> {
        self.settled_map_position.take()
    }

    pub fn set_pad_map(&mut self, data: Option<PadMapData>) {
        if self.model.set_pad_map(data) {
            self.map_dirty = true;
        }
    }

    pub fn set_media_popup(&mut self, data: Option<MediaPopupData>) {
        if self.model.set_media_popup(data) {
            self.popup_dirty = true;
        }
    }

    pub fn clear_popup(&mut self) {
        if self.model.popup.take().is_some() {
            self.popup_dirty = true;
        }
    }

    pub fn process_events(&mut self) {
        let _ = self.popup.process_events();
        let ev = self.map.process_events();
        if let Some((dx, dy)) = ev.drag_delta
            && let Some(data) = &self.model.pad_map
        {
            let (mon_w, mon_h) = self.map.window.monitor_size();
            let (mon_wf, mon_hf) = (f32::from(mon_w), f32::from(mon_h));
            let layout = pad_map_layout(mon_wf, mon_hf, data);
            let (cur_x, cur_y) = self.map_pos_override.unwrap_or_else(|| {
                map_origin(
                    mon_wf,
                    mon_hf,
                    layout.card_w,
                    layout.card_h,
                    &self.model.theme,
                )
            });
            if dx != 0 || dy != 0 {
                self.map_drag_moved = true;
                self.map_pos_override = Some(clamp_map_origin(
                    mon_wf,
                    mon_hf,
                    layout.card_w,
                    layout.card_h,
                    f32::from(cur_x) + dx as f32,
                    f32::from(cur_y) + dy as f32,
                ));
                self.map_dirty = true;
            }
        }
        if ev.drag_end {
            if self.model.pad_map.is_some() && self.map_drag_moved {
                self.map_drag_settled = true;
            }
            self.map_drag_moved = false;
        }
    }

    /// Map/unmap each tight overlay independently and paint only when its model changed.
    pub fn sync(&mut self) -> Result<(), String> {
        let (mon_w, mon_h) = self.popup.window.monitor_size();
        let (mon_wf, mon_hf) = (f32::from(mon_w), f32::from(mon_h));

        // Top-centre popup: dock or axis slider.
        match &self.model.popup {
            Some(Popup::Dock { items, selected }) => {
                let (w, _) = dock_metrics(mon_wf, &self.model.theme, items.len());
                let h = self.model.theme.item_height as f32;
                let (x, y) = popup_origin(mon_wf, w, &self.model.theme);
                let (wu, hu) = (
                    w.round().clamp(1.0, u16::MAX as f32) as u16,
                    h.round().clamp(1.0, u16::MAX as f32) as u16,
                );
                self.popup.prepare(x, y, wu, hu, false)?;
                if self.popup_dirty || !self.popup.painted {
                    let (items, selected, theme) =
                        (items.clone(), *selected, self.model.theme.clone());
                    self.popup.paint(wu, hu, move |ctx, wf, hf| {
                        paint_dock(ctx, &theme, &items, selected, wf, hf)
                    })?;
                    self.popup_dirty = false;
                }
            }
            Some(Popup::Axis {
                label,
                value,
                value_pct,
            }) => {
                let (w, h) = axis_metrics(mon_wf, &self.model.theme);
                let (x, y) = popup_origin(mon_wf, w, &self.model.theme);
                let (wu, hu) = (
                    w.round().clamp(1.0, u16::MAX as f32) as u16,
                    h.round().clamp(1.0, u16::MAX as f32) as u16,
                );
                self.popup.prepare(x, y, wu, hu, false)?;
                if self.popup_dirty || !self.popup.painted {
                    let (label, value, value_pct, theme) =
                        (label.clone(), *value, *value_pct, self.model.theme.clone());
                    self.popup.paint(wu, hu, move |ctx, wf, hf| {
                        paint_axis(ctx, &theme, &label, value, value_pct, wf, hf)
                    })?;
                    self.popup_dirty = false;
                }
            }
            Some(Popup::Media {
                title,
                preview_us,
                duration_us,
            }) => {
                let (w, h) = media_metrics(mon_wf, &self.model.theme);
                let (x, y) = popup_origin(mon_wf, w, &self.model.theme);
                let (wu, hu) = (
                    w.round().clamp(1.0, u16::MAX as f32) as u16,
                    h.round().clamp(1.0, u16::MAX as f32) as u16,
                );
                self.popup.prepare(x, y, wu, hu, false)?;
                if self.popup_dirty || !self.popup.painted {
                    let (title, preview_us, duration_us, theme) = (
                        title.clone(),
                        *preview_us,
                        *duration_us,
                        self.model.theme.clone(),
                    );
                    self.popup.paint(wu, hu, move |ctx, wf, hf| {
                        paint_media(ctx, &theme, &title, preview_us, duration_us, wf, hf)
                    })?;
                    self.popup_dirty = false;
                }
            }
            None => {
                if self.popup.window.is_mapped() {
                    self.popup.hide()?;
                }
                self.popup_dirty = true;
            }
        }

        // Top-right pad map (tight card window).
        match &self.model.pad_map {
            Some(data) => {
                let layout = pad_map_layout(mon_wf, mon_hf, data);
                let (wu, hu) = (
                    layout.card_w.round().clamp(1.0, u16::MAX as f32) as u16,
                    layout.card_h.round().clamp(1.0, u16::MAX as f32) as u16,
                );
                let (x, y) = match self.map_pos_override {
                    Some((ox, oy)) => clamp_map_origin(
                        mon_wf,
                        mon_hf,
                        layout.card_w,
                        layout.card_h,
                        f32::from(ox),
                        f32::from(oy),
                    ),
                    None => map_origin(
                        mon_wf,
                        mon_hf,
                        layout.card_w,
                        layout.card_h,
                        &self.model.theme,
                    ),
                };
                self.map_pos_override = Some((x, y));
                self.map.prepare(x, y, wu, hu, true)?;
                if self.map_drag_settled {
                    self.settled_map_position = Some(normalized_map_origin(
                        mon_wf,
                        mon_hf,
                        layout.card_w,
                        layout.card_h,
                        x,
                        y,
                    ));
                    self.map_drag_settled = false;
                }
                if self.map_dirty || !self.map.painted {
                    let (data, theme) = (data.clone(), self.model.theme.clone());
                    self.map.paint(wu, hu, move |ctx, wf, hf| {
                        paint_pad_map_local(ctx, &theme, &data, wf, hf)
                    })?;
                    self.map_dirty = false;
                }
            }
            None => {
                if self.map.window.is_mapped() {
                    self.map.hide()?;
                }
                self.map_dirty = true;
            }
        }
        Ok(())
    }
}

/// Paint the pad map card at local origin (0,0); layout is derived from the card size
/// recorded when the window geometry was computed.
fn paint_pad_map_local(
    ctx: &Context,
    theme: &HudConfig,
    data: &PadMapData,
    card_w: f32,
    card_h: f32,
) {
    let pad_pad = 8.0f32;
    let header_h = 22.0f32;
    let pad_w = (card_w - 2.0 * pad_pad).max(1.0);
    let pad_h = (card_h - header_h - 2.0 * pad_pad - 4.0).max(1.0);
    let header = Rect::from_min_size(
        Pos2::new(pad_pad, pad_pad - 2.0),
        Vec2::new(pad_w, header_h),
    );
    let pad = Rect::from_min_size(
        Pos2::new(pad_pad, header.max.y + 2.0),
        Vec2::new(pad_w, pad_h),
    );
    let layout = PadMapLayout {
        card_w,
        card_h,
        header,
        pad,
    };
    paint_pad_map(ctx, theme, data, &layout);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn hud() -> HudConfig {
        HudConfig::default()
    }

    #[test]
    fn tight_dock_axis_and_origin_geometry() {
        let (bar_w, item_w) = dock_metrics(1920.0, &hud(), 3);
        // 2*10 + 3*132 + 2*8 = 432; tight window is exactly the bar size.
        assert!((bar_w - 432.0).abs() < 1e-3);
        assert_eq!(item_w, 132.0);
        assert_eq!(popup_origin(1920.0, bar_w, &hud()), (744, 16));
        let (bar12, iw12) = dock_metrics(800.0, &hud(), 12);
        assert!(bar12 <= 800.0 - 32.0 + 1e-3);
        assert!(iw12 < 132.0 && iw12 > 8.0);
        assert!((bar12 - (20.0 + 12.0 * iw12 + 11.0 * 8.0)).abs() < 1e-3);
        let (ax_w, ax_h) = axis_metrics(1920.0, &hud());
        assert_eq!((ax_w, ax_h), (412.0, 44.0));
        assert_eq!(popup_origin(1920.0, ax_w, &hud()), (754, 16));
        let (axn, _) = axis_metrics(300.0, &hud());
        assert_eq!(axn, 300.0 - 32.0);
        assert_eq!(popup_origin(300.0, axn, &hud()).0, 16);
    }

    #[test]
    fn pad_map_layout_is_tight_and_right_aligned() {
        let data = PadMapData {
            device: "Pad".into(),
            width_mm: 100.0,
            height_mm: 70.0,
            zones: BTreeMap::new(),
            contacts: vec![],
            paused: false,
        };
        let layout = pad_map_layout(1920.0, 1080.0, &data);
        assert_eq!(layout.pad.width(), 240.0);
        assert!((layout.pad.height() - 168.0).abs() < 1e-3);
        // card = pad (240x168) + 2*8 horizontal + header 22 + 2*8 + 4 vertical.
        assert_eq!(layout.card_w, 256.0);
        assert_eq!(layout.card_h, 210.0);
        assert_eq!(
            map_origin(1920.0, 1080.0, layout.card_w, layout.card_h, &hud()),
            (1644, 20)
        );
        assert!(layout.header.min.y < layout.pad.min.y && layout.pad.max.y <= layout.card_h);
        // Very tall pad shrinks to fit available monitor height.
        let tall = PadMapData {
            width_mm: 50.0,
            height_mm: 50.0,
            ..data.clone()
        };
        let l2 = pad_map_layout(1920.0, 320.0, &tall);
        assert!(l2.card_h <= 320.0 - 2.0 * MAP_MARGIN + 1e-3);
        // Very wide pad keeps a positive width within the card.
        let wide = PadMapData {
            width_mm: 10.0,
            height_mm: 500.0,
            ..data
        };
        let l3 = pad_map_layout(1920.0, 1080.0, &wide);
        assert!(l3.pad.width() > 0.0 && l3.card_w <= 256.0 + 1e-3);
    }

    #[test]
    fn pad_map_position_normalization_and_clamping() {
        let h = hud();
        let (w, hh) = (256.0f32, 210.0f32);
        assert_eq!(map_origin(1920.0, 1080.0, w, hh, &h), (1644, 20));
        let mut left = h.clone();
        left.pad_map_x = 0.0;
        left.pad_map_y = 1.0;
        assert_eq!(map_origin(1920.0, 1080.0, w, hh, &left), (20, 850));
        let mut mid = h.clone();
        mid.pad_map_x = 0.5;
        mid.pad_map_y = 0.5;
        assert_eq!(map_origin(1920.0, 1080.0, w, hh, &mid), (832, 435));
        // Dragging past edges clamps to the 20px inset travel area.
        assert_eq!(
            clamp_map_origin(1920.0, 1080.0, w, hh, -500.0, 5000.0),
            (20, 850)
        );
        assert_eq!(
            clamp_map_origin(1920.0, 1080.0, w, hh, 5000.0, -500.0),
            (1644, 20)
        );
        let (nx, ny) = normalized_map_origin(1920.0, 1080.0, w, hh, 832, 435);
        assert!((nx - 0.5).abs() < 1e-3 && (ny - 0.5).abs() < 1e-3);
    }

    #[test]
    fn model_tracks_dock_axis_and_pad_map() {
        let cfg = Config::parse(Config::template()).unwrap();
        let mut m = HudModel::new(cfg.hud.clone());
        assert!(!m.is_visible());
        assert!(m.apply_outputs(&[Output::DockOpened { dock: 0, item: 0 }], &cfg));
        assert_eq!(
            m.popup,
            Some(Popup::Dock {
                items: vec!["Close".into(), "Next layout".into(), "Toggle float".into()],
                selected: 0
            })
        );
        assert!(m.apply_outputs(&[Output::DockSelectionChanged { dock: 0, item: 1 }], &cfg));
        assert_eq!(
            m.popup,
            Some(Popup::Dock {
                items: vec!["Close".into(), "Next layout".into(), "Toggle float".into()],
                selected: 1
            })
        );
        assert!(!m.apply_outputs(&[Output::DockCommitted { dock: 0, item: 1 }], &cfg));
        assert!(m.apply_outputs(
            &[Output::DockClosed {
                dock: 0,
                committed: true
            }],
            &cfg
        ));
        assert!(m.popup.is_none() && !m.is_visible());

        let cfg_axis = Config::parse(
            "[zones]\nbottom={rect=[0,88,100,12]}\n[[axes]]\nname='seek'\nzone='bottom'\naxis='x'\nfingers=1\nmode='absolute'\nlabel='Seek'\noverlay=true\ncommand='x'\n",
        )
        .unwrap();
        let mut a = HudModel::new(cfg_axis.hud.clone());
        a.apply_outputs(
            &[Output::AxisOpened {
                axis: 0,
                value: 0.5,
                value_pct: 50.0,
                overlay: true,
            }],
            &cfg_axis,
        );
        a.apply_outputs(
            &[Output::AxisChanged {
                axis: 0,
                update: crate::engine::AxisUpdate {
                    value: 0.6,
                    value_pct: 60.0,
                    steps: 1,
                    delta_steps: 0,
                    delta_pct: 0.0,
                },
            }],
            &cfg_axis,
        );
        assert_eq!(
            a.popup,
            Some(Popup::Axis {
                label: "Seek".into(),
                value: 0.6,
                value_pct: 60.0
            })
        );
        a.apply_outputs(
            &[Output::AxisClosed {
                axis: 0,
                committed: true,
            }],
            &cfg_axis,
        );
        assert!(a.popup.is_none());

        let cfg_no = Config::parse(
            "[zones]\nbottom={rect=[0,88,100,12]}\n[[axes]]\nname='scroll'\nzone='bottom'\naxis='x'\nfingers=1\nmode='relative'\ncommand='x'\n",
        )
        .unwrap();
        let mut n = HudModel::new(cfg_no.hud.clone());
        n.apply_outputs(
            &[Output::AxisOpened {
                axis: 0,
                value: 0.2,
                value_pct: 20.0,
                overlay: false,
            }],
            &cfg_no,
        );
        assert!(n.popup.is_none() && !n.is_visible());
        n.set_pad_map(Some(PadMapData {
            device: "Pad".into(),
            width_mm: 100.0,
            height_mm: 70.0,
            zones: BTreeMap::new(),
            contacts: vec![(0.5, 0.5)],
            paused: true,
        }));
        assert!(n.is_visible());
        n.set_pad_map(None);
        assert!(!n.is_visible());
    }

    #[test]
    fn media_popup_model_metrics_and_time_formatting() {
        let hud = hud();
        let cfg = Config::parse(
            "[zones]\nbottom={rect=[0,88,100,12]}\n[[axes]]\nname='seek'\nzone='bottom'\naxis='x'\nfingers=1\nmode='absolute'\naction='media_seek'\noverlay=true\n",
        )
        .unwrap();
        let mut m = HudModel::new(hud.clone());
        // Engine outputs for a media axis do not create the generic slider popup.
        m.apply_outputs(
            &[
                Output::AxisOpened {
                    axis: 0,
                    value: 0.5,
                    value_pct: 50.0,
                    overlay: true,
                },
                Output::AxisChanged {
                    axis: 0,
                    update: crate::engine::AxisUpdate {
                        value: 0.5,
                        value_pct: 50.0,
                        steps: 1,
                        delta_steps: 0,
                        delta_pct: 0.0,
                    },
                },
            ],
            &cfg,
        );
        assert!(m.popup.is_none());
        let data = MediaPopupData {
            title: "Video".into(),
            preview_us: 65_000_000,
            duration_us: 125_000_000,
        };
        assert!(m.set_media_popup(Some(data.clone())));
        assert!(!m.set_media_popup(Some(data.clone())));
        assert_eq!(
            m.popup,
            Some(Popup::Media {
                title: "Video".into(),
                preview_us: 65_000_000,
                duration_us: 125_000_000
            })
        );
        // A media popup is not cleared by command-axis close outputs.
        m.apply_outputs(
            &[Output::AxisClosed {
                axis: 0,
                committed: true,
            }],
            &cfg,
        );
        assert!(matches!(m.popup, Some(Popup::Media { .. })));
        assert!(m.set_media_popup(None));
        assert!(m.popup.is_none());
        assert_eq!(format_media_time(0), "0:00");
        assert_eq!(format_media_time(65_000_000), "1:05");
        assert_eq!(format_media_time(3_665_000_000), "1:01:05");
        let (_, ah) = axis_metrics(1920.0, &hud);
        let (mw, mh) = media_metrics(1920.0, &hud);
        assert_eq!(mw, 412.0);
        assert!(mh > ah);
    }

    #[test]
    fn colors_parse_with_fallback() {
        assert_eq!(
            parse_hex_color("#1e1e2e"),
            Color32::from_rgb(0x1e, 0x1e, 0x2e)
        );
        assert_eq!(
            parse_hex_color("bogus"),
            Color32::from_rgb(0x89, 0xb4, 0xfa)
        );
    }
}
