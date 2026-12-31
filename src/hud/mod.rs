//! X11 HUD: quick-actions dock, axis slider popup, and pad map (PLAN.md §7.1–§7.4).

pub mod painter;
pub mod x11;

use std::collections::BTreeMap;

use egui::{
    Align2, Color32, Context, FontId, FullOutput, Id, LayerId, Order, Pos2, RawInput, Rect, Stroke,
    Vec2,
};
use x11rb::protocol::xproto::Visualid;

use crate::config::{Config, HudConfig};
use crate::engine::Output;
use crate::gl::egl::EglContext;
use crate::zones::Zone;
use painter::{EguiPainter, parse_hex_color};
use x11::OverlayWindow;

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
                    if *overlay && let Some(a) = config.axes.get(*axis) {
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
                        && config.axes.get(*axis).is_some_and(|a| a.label == *label)
                    {
                        *value = update.value;
                        *value_pct = update.value_pct;
                        changed = true;
                    }
                }
                Output::AxisValue {
                    axis,
                    value,
                    value_pct,
                } => {
                    if let Some(Popup::Axis {
                        label,
                        value: v,
                        value_pct: p,
                    }) = &mut self.popup
                        && config.axes.get(*axis).is_some_and(|a| a.label == *label)
                    {
                        *v = *value;
                        *p = *value_pct;
                        changed = true;
                    }
                }
                Output::AxisClosed { axis } => {
                    if let Some(Popup::Axis { label, .. }) = &self.popup
                        && config.axes.get(*axis).is_some_and(|a| a.label == *label)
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
// Pure layout helpers
// ---------------------------------------------------------------------------

pub fn dock_layout(win_w: f32, hud: &HudConfig, n: usize) -> (Rect, f32) {
    let margin = hud.margin_top as f32;
    let gap = hud.item_gap as f32;
    let padding = hud.padding as f32;
    let height = hud.item_height as f32;
    let n = n.max(1) as f32;
    let avail = (win_w - 2.0 * margin).max(1.0);
    let pref_item = hud.item_width as f32;
    let mut item_w = pref_item;
    let total_pref = 2.0 * padding + n * pref_item + (n - 1.0) * gap;
    if total_pref > avail {
        item_w = ((avail - 2.0 * padding - (n - 1.0) * gap) / n).max(8.0);
    }
    let total = (2.0 * padding + n * item_w + (n - 1.0) * gap).min(win_w.max(1.0));
    let x = ((win_w - total) / 2.0).max(0.0);
    (
        Rect::from_min_size(Pos2::new(x, margin), Vec2::new(total, height)),
        item_w,
    )
}

pub fn axis_layout(win_w: f32, hud: &HudConfig) -> Rect {
    let margin = hud.margin_top as f32;
    let pref = (3.0 * hud.item_width + 2.0 * hud.item_gap) as f32;
    let w = pref.min((win_w - 2.0 * margin).max(48.0));
    let x = ((win_w - w) / 2.0).max(0.0);
    Rect::from_min_size(Pos2::new(x, margin), Vec2::new(w, hud.item_height as f32))
}

/// Returns `(card_rect, pad_rect, header_rect)` for the top-right pad map.
pub fn pad_map_layout(win_w: f32, win_h: f32, data: &PadMapData) -> (Rect, Rect, Rect) {
    let margin = 20.0f32;
    let pad_pad = 8.0f32;
    let header_h = 22.0f32;
    let max_card_w = 256.0f32.min((win_w - 2.0 * margin).max(96.0));
    let max_pad_w = max_card_w - 2.0 * pad_pad;
    let avail_h = (win_h - 2.0 * margin - header_h - 2.0 * pad_pad - 4.0).max(40.0);
    let aspect = (data.height_mm / data.width_mm.max(1.0)) as f32;
    let mut pad_w = max_pad_w.max(24.0);
    let mut pad_h = pad_w * aspect;
    if pad_h > avail_h {
        pad_h = avail_h;
        pad_w = (pad_h / aspect.max(0.01)).clamp(1.0, max_pad_w);
        pad_h = (pad_w * aspect).min(avail_h);
    }
    let card_w = pad_w + 2.0 * pad_pad;
    let card_h = header_h + pad_h + 2.0 * pad_pad + 4.0;
    let x = (win_w - margin - card_w).max(0.0);
    let y = margin.min((win_h - card_h).max(0.0));
    let card = Rect::from_min_size(Pos2::new(x, y), Vec2::new(card_w, card_h));
    let header = Rect::from_min_size(
        Pos2::new(x + pad_pad, y + pad_pad - 2.0),
        Vec2::new(pad_w, header_h),
    );
    let pad = Rect::from_min_size(
        Pos2::new(x + pad_pad, header.max.y + 2.0),
        Vec2::new(pad_w, pad_h),
    );
    (card, pad, header)
}

// ---------------------------------------------------------------------------
// egui painting
// ---------------------------------------------------------------------------

pub fn paint_ui(ctx: &Context, model: &HudModel, win_w: f32, win_h: f32) {
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("hud")));
    let bg = parse_hex_color(&model.theme.background);
    let surface = parse_hex_color(&model.theme.surface);
    let border = parse_hex_color(&model.theme.border);
    let text = parse_hex_color(&model.theme.text);
    let accent = parse_hex_color(&model.theme.accent);
    let accent_text = parse_hex_color(&model.theme.accent_text);
    let radius = model.theme.corner_radius as f32;
    let font = model.theme.font_size as f32;

    if let Some(popup) = &model.popup {
        match popup {
            Popup::Dock { items, selected } => {
                let (bar, item_w) = dock_layout(win_w, &model.theme, items.len());
                let r = radius.min(bar.height() / 2.0);
                painter.rect_filled(bar, r, bg);
                painter.rect_stroke(bar, r, Stroke::new(1.0_f32, border));
                let padding = model.theme.padding as f32;
                let gap = model.theme.item_gap as f32;
                let inner_h = (bar.height() - 2.0 * padding).max(8.0);
                let item_r = (r - padding * 0.5).max(0.0);
                for (i, label) in items.iter().enumerate() {
                    let x = bar.min.x + padding + i as f32 * (item_w + gap);
                    let rect = Rect::from_min_size(
                        Pos2::new(x, bar.min.y + padding),
                        Vec2::new(item_w, inner_h),
                    );
                    let sel = i == *selected;
                    painter.rect_filled(rect, item_r, if sel { accent } else { surface });
                    let p = painter.with_clip_rect(rect.shrink2(Vec2::new(2.0, 0.0)));
                    p.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(font),
                        if sel { accent_text } else { text },
                    );
                }
            }
            Popup::Axis {
                label,
                value,
                value_pct,
            } => {
                let rect = axis_layout(win_w, &model.theme);
                let r = radius.min(rect.height() / 2.0);
                painter.rect_filled(rect, r, bg);
                painter.rect_stroke(rect, r, Stroke::new(1.0_f32, border));
                let inner = rect.shrink2(Vec2::new(
                    model.theme.padding as f32,
                    model.theme.padding as f32,
                ));
                let track = inner;
                painter.rect_filled(track, (r - model.theme.padding as f32).max(2.0), surface);
                painter.rect_stroke(
                    track,
                    (r - model.theme.padding as f32).max(2.0),
                    Stroke::new(1.0_f32, border),
                );
                let frac = (*value as f32).clamp(0.0, 1.0);
                let mut fill = track;
                fill.set_width((track.width() * frac).max(if frac > 0.0 { 2.0 } else { 0.0 }));
                if fill.width() > 0.0 {
                    painter.rect_filled(fill, (r - model.theme.padding as f32).max(2.0), accent);
                }
                let p = painter.with_clip_rect(track.shrink2(Vec2::new(8.0, 0.0)));
                p.text(
                    Pos2::new(track.min.x + 8.0, track.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(font),
                    text,
                );
                let pct = format!("{}%", value_pct.round() as i32);
                p.text(
                    Pos2::new(track.max.x - 8.0, track.center().y),
                    Align2::RIGHT_CENTER,
                    pct,
                    FontId::proportional(font),
                    text,
                );
            }
        }
    }

    if let Some(data) = &model.pad_map {
        let (card, pad_rect, header) = pad_map_layout(win_w, win_h, data);
        painter.rect_filled(card, 10.0, bg);
        painter.rect_stroke(card, 10.0, Stroke::new(1.0_f32, border));
        let title = if data.paused {
            format!("{} (Paused)", data.device)
        } else {
            data.device.clone()
        };
        let p = painter.with_clip_rect(header);
        p.text(
            Pos2::new(header.min.x, header.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(12.0),
            text,
        );
        painter.rect_filled(pad_rect, 5.0, surface);
        painter.rect_stroke(pad_rect, 5.0, Stroke::new(1.0_f32, border));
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
            painter.rect_filled(rect, 2.0, fill);
            painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, accent));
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
}

// ---------------------------------------------------------------------------
// Runtime window + lazy GL
// ---------------------------------------------------------------------------

struct HudGl {
    egl: EglContext,
    gl: glow::Context,
    painter: EguiPainter,
}

impl HudGl {
    fn new(window_id: u32, visual_id: Visualid) -> Result<Self, String> {
        let mut egl = EglContext::new(window_id, visual_id, false)?;
        let get_string_ptr = egl.proc_address("glGetString");
        let renderer = unsafe {
            if get_string_ptr.is_null() {
                String::new()
            } else {
                type GlGetString = unsafe extern "system" fn(u32) -> *const i8;
                let f: GlGetString = std::mem::transmute(get_string_ptr);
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
            egl.close();
            return Err(format!(
                "software GL renderer {renderer:?} rejected for HUD (set TOUCHPAD_TOOLKIT_ALLOW_SOFTWARE_GL=1 only for tests)"
            ));
        }
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                let c = std::ffi::CString::new(name).map_err(|_| ()).unwrap();
                egl.proc_address(c.to_str().unwrap_or("")) as *const _
            })
        };
        let painter = unsafe { EguiPainter::new(&gl)? };
        Ok(Self { egl, gl, painter })
    }
    fn paint(
        &mut self,
        egui_ctx: &Context,
        model: &HudModel,
        window: &OverlayWindow,
    ) -> Result<(), String> {
        self.egl.make_current()?;
        let w = window.width() as f32;
        let h = window.height() as f32;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
            ..Default::default()
        };
        let FullOutput {
            shapes,
            textures_delta,
            ..
        } = egui_ctx.run(raw, |ctx| paint_ui(ctx, model, w, h));
        let prims = egui_ctx.tessellate(shapes, 1.0);
        unsafe {
            self.painter.paint(
                &self.gl,
                [window.width() as u32, window.height() as u32],
                1.0,
                &prims,
                &textures_delta,
            );
        }
        self.egl.swap_buffers()?;
        Ok(())
    }
}

impl Drop for HudGl {
    fn drop(&mut self) {
        unsafe {
            self.painter.destroy(&self.gl);
        }
        self.egl.close();
    }
}

pub struct Hud {
    window: OverlayWindow,
    egui_ctx: Context,
    model: HudModel,
    gl: Option<HudGl>,
    dirty: bool,
    painted: bool,
}

impl Hud {
    pub fn new(theme: HudConfig) -> Result<Self, String> {
        let window = OverlayWindow::new()?;
        let egui_ctx = Context::default();
        Ok(Self {
            window,
            egui_ctx,
            model: HudModel::new(theme),
            gl: None,
            dirty: true,
            painted: false,
        })
    }

    pub fn raw_fd(&self) -> std::os::fd::RawFd {
        self.window.raw_fd()
    }

    pub fn has_visible_popup(&self) -> bool {
        self.model.popup.is_some()
    }

    pub fn window_id(&self) -> u32 {
        self.window.window()
    }

    pub fn window_mapped(&self) -> bool {
        self.window.is_mapped()
    }

    pub fn apply_outputs(&mut self, outputs: &[Output], config: &Config) {
        if self.model.apply_outputs(outputs, config) {
            self.dirty = true;
            self.painted = false;
        }
    }

    pub fn set_theme(&mut self, theme: HudConfig) {
        if self.model.theme != theme {
            self.model.theme = theme;
            self.dirty = true;
            self.painted = false;
        }
    }

    pub fn set_pad_map(&mut self, data: Option<PadMapData>) {
        if self.model.set_pad_map(data) {
            self.dirty = true;
            self.painted = false;
        }
    }

    pub fn clear_popup(&mut self) {
        if self.model.popup.take().is_some() {
            self.dirty = true;
            self.painted = false;
        }
    }

    pub fn process_events(&mut self) {
        let ev = self.window.process_events();
        if ev.expose && self.window.is_mapped() {
            self.dirty = true;
            self.painted = false;
        }
        if ev.restack && self.window.is_mapped() {
            let _ = self.window.raise();
        }
    }

    /// Map/unmap according to visibility and paint only when something changed.
    pub fn sync(&mut self) -> Result<(), String> {
        if !self.model.is_visible() {
            if self.window.is_mapped() {
                self.window.hide()?;
            }
            self.painted = false;
            self.dirty = false;
            return Ok(());
        }
        if !self.window.is_mapped() {
            self.window.show()?;
            self.dirty = true;
            self.painted = false;
        }
        if !self.dirty && self.painted {
            return Ok(());
        }
        if self.gl.is_none() {
            self.gl = Some(HudGl::new(self.window.window(), self.window.visual_id())?);
        }
        let gl = self.gl.as_mut().unwrap();
        gl.paint(&self.egui_ctx, &self.model, &self.window)?;
        self.dirty = false;
        self.painted = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn hud() -> HudConfig {
        HudConfig::default()
    }

    #[test]
    fn layout_geometry_matches_spec() {
        let (bar, item_w) = dock_layout(1920.0, &hud(), 3);
        // 2*10 + 3*132 + 2*8 = 432
        assert!((bar.width() - 432.0).abs() < 1e-3);
        assert!((bar.min.x - (1920.0 - 432.0) / 2.0).abs() < 1e-3);
        assert_eq!(bar.min.y, 16.0);
        assert_eq!(bar.height(), 44.0);
        assert_eq!(item_w, 132.0);
        // Overflow shrinks items to fit within monitor minus 2*margin_top.
        let (bar12, iw12) = dock_layout(800.0, &hud(), 12);
        assert!(bar12.width() <= 800.0 - 32.0 + 1e-3);
        assert!(iw12 < 132.0 && iw12 > 8.0);
        assert!((bar12.width() - (20.0 + 12.0 * iw12 + 11.0 * 8.0)).abs() < 1e-3);
        // Axis popup width = 3*132+2*8 = 412, centered, clamped on narrow screens.
        let ax = axis_layout(1920.0, &hud());
        assert_eq!(ax.width(), 412.0);
        assert!((ax.min.x - (1920.0 - 412.0) / 2.0).abs() < 1e-3);
        let axn = axis_layout(300.0, &hud());
        assert_eq!(axn.width(), 300.0 - 32.0);
        assert!(axn.min.x >= 16.0 - 1e-3);
    }

    #[test]
    fn pad_map_layout_preserves_aspect_and_fits() {
        let data = PadMapData {
            device: "Pad".into(),
            width_mm: 100.0,
            height_mm: 70.0,
            zones: BTreeMap::new(),
            contacts: vec![],
            paused: false,
        };
        let (card, pad, header) = pad_map_layout(1920.0, 320.0, &data);
        assert_eq!(pad.width(), 240.0);
        assert!((pad.height() - 168.0).abs() < 1e-3);
        assert!((card.max.x - (1920.0 - 20.0)).abs() < 1e-3);
        assert!(card.min.y >= 0.0 && card.max.y <= 320.0);
        assert!(header.min.y < pad.min.y);
        // Very tall pad shrinks to fit available height.
        let tall = PadMapData {
            width_mm: 50.0,
            height_mm: 50.0,
            ..data.clone()
        };
        let (c2, p2, _) = pad_map_layout(1920.0, 110.0, &tall);
        assert!(c2.max.y <= 110.0 + 1e-3 && p2.width() > 0.0);
        // Very wide pad scales down width to fit height and stays clamped.
        let wide = PadMapData {
            width_mm: 10.0,
            height_mm: 500.0,
            ..data
        };
        let (c3, p3, _) = pad_map_layout(1920.0, 320.0, &wide);
        assert!(c3.max.y <= 320.0 + 1e-3 && p3.width() > 0.0);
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

        let cfg_axis = Config::parse("[zones]\nbottom={rect=[0,88,100,12]}\n[[axes]]\nname='seek'\nzone='bottom'\naxis='x'\nfingers=1\nmode='absolute'\nlabel='Seek'\noverlay=true\ncommand='x'\n").unwrap();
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
        a.apply_outputs(&[Output::AxisClosed { axis: 0 }], &cfg_axis);
        assert!(a.popup.is_none());
        // Axis without overlay does not create a popup.
        let cfg_no = Config::parse("[zones]\nbottom={rect=[0,88,100,12]}\n[[axes]]\nname='scroll'\nzone='bottom'\naxis='x'\nfingers=1\nmode='relative'\ncommand='x'\n").unwrap();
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
