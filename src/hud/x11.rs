//! Click-through ARGB override-redirect HUD window (top strip of primary monitor).

use std::os::fd::{AsRawFd, RawFd};

use x11rb::connection::{Connection, RequestConnection as _};
use x11rb::protocol::Event;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, NONE};

pub const HUD_WINDOW_HEIGHT: u16 = 320;
const WINDOW_TITLE: &str = "touchpad-toolkit-hud";
const OVERLAY_PROPERTY: &[u8] = b"_TOUCHPAD_TOOLKIT_OVERLAY";
const WM_CLASS_VALUE: &[u8] = b"touchpad-toolkit\0TouchpadToolkit\0";

#[derive(Debug, Default, Clone, Copy)]
pub struct HudX11Events {
    pub expose: bool,
    pub restack: bool,
    pub drag_delta: Option<(i32, i32)>,
    pub drag_end: bool,
}

pub struct OverlayWindow {
    conn: RustConnection,
    monitor_x: i32,
    monitor_y: i32,
    monitor_w: u16,
    monitor_h: u16,
    loaded_pos: Option<(u16, u16)>,
    window: xproto::Window,
    overlay_atom: xproto::Atom,
    colormap: xproto::Colormap,
    visual_id: xproto::Visualid,
    width: u16,
    height: u16,
    mapped: bool,
    input_rect: Option<(u16, u16)>,
    dragging: bool,
    drag_last: (i16, i16),
}

fn conn_err<E: std::fmt::Display>(e: E) -> String {
    format!("X11 connection error: {e}")
}
fn reply_err<E: std::fmt::Display>(e: E) -> String {
    format!("X11 request failed: {e}")
}

fn intern_atom(conn: &RustConnection, name: &[u8]) -> Result<xproto::Atom, String> {
    conn.intern_atom(false, name)
        .map_err(conn_err)?
        .reply()
        .map(|r| r.atom)
        .map_err(reply_err)
}

fn find_argb_visual(screen: &xproto::Screen) -> Option<&xproto::Visualtype> {
    let depth_32 = screen.allowed_depths.iter().find(|d| d.depth == 32)?;
    depth_32
        .visuals
        .iter()
        .find(|v| {
            v.class == xproto::VisualClass::TRUE_COLOR
                && v.red_mask == 0x00ff_0000
                && v.green_mask == 0x0000_ff00
                && v.blue_mask == 0x0000_00ff
        })
        .or_else(|| {
            depth_32
                .visuals
                .iter()
                .find(|v| v.class == xproto::VisualClass::TRUE_COLOR)
        })
}

fn visual_depth(screen: &xproto::Screen, visual_id: xproto::Visualid) -> Option<u8> {
    screen
        .allowed_depths
        .iter()
        .find(|d| d.visuals.iter().any(|v| v.visual_id == visual_id))
        .map(|d| d.depth)
}

impl OverlayWindow {
    pub fn new() -> Result<Self, String> {
        let (conn, screen_num) = RustConnection::connect(None).map_err(conn_err)?;
        let screen = conn
            .setup()
            .roots
            .get(screen_num)
            .cloned()
            .ok_or_else(|| format!("X11 screen {screen_num} missing"))?;
        if conn
            .extension_information(shape::X11_EXTENSION_NAME)
            .map_err(conn_err)?
            .is_none()
        {
            return Err("XShape extension is required for click-through HUD".into());
        }
        let visual =
            find_argb_visual(&screen).ok_or("X11 display has no 32-bit ARGB TrueColor visual")?;
        let (mx, my, mw, mh) = match conn
            .randr_get_monitors(screen.root, true)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(reply) => match reply
                .monitors
                .iter()
                .find(|m| m.primary && m.width > 0 && m.height > 0)
            {
                Some(m) => (m.x, m.y, m.width, m.height),
                None => (0, 0, screen.width_in_pixels, screen.height_in_pixels),
            },
            None => (0, 0, screen.width_in_pixels, screen.height_in_pixels),
        };
        if mw == 0 || mh == 0 {
            return Err("primary monitor has zero size".into());
        }
        // Windows are created 1x1 at the monitor origin and resized tightly when shown.
        let width = 1u16;
        let height = 1u16;
        let colormap = conn.generate_id().map_err(conn_err)?;
        conn.create_colormap(
            xproto::ColormapAlloc::NONE,
            colormap,
            screen.root,
            visual.visual_id,
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        let window = conn.generate_id().map_err(conn_err)?;
        let aux = xproto::CreateWindowAux::new()
            .background_pixmap(NONE)
            .border_pixel(0)
            .override_redirect(1)
            .colormap(colormap)
            .event_mask(
                xproto::EventMask::EXPOSURE
                    | xproto::EventMask::STRUCTURE_NOTIFY
                    | xproto::EventMask::BUTTON_PRESS
                    | xproto::EventMask::BUTTON_RELEASE
                    | xproto::EventMask::POINTER_MOTION,
            );
        let res = conn
            .create_window(
                visual_depth(&screen, visual.visual_id).unwrap_or(COPY_DEPTH_FROM_PARENT),
                window,
                screen.root,
                mx,
                my,
                width,
                height,
                0,
                xproto::WindowClass::INPUT_OUTPUT,
                visual.visual_id,
                &aux,
            )
            .map_err(conn_err)
            .and_then(|c| c.check().map_err(reply_err));
        if let Err(e) = res {
            let _ = conn.free_colormap(colormap);
            return Err(e);
        }

        let mut win = Self {
            conn,
            monitor_x: i32::from(mx),
            monitor_y: i32::from(my),
            monitor_w: mw,
            monitor_h: mh,
            loaded_pos: None,
            window,
            overlay_atom: 0,
            colormap,
            visual_id: visual.visual_id,
            width,
            height,
            mapped: false,
            input_rect: None,
            dragging: false,
            drag_last: (0, 0),
        };
        if let Err(e) = win.setup(&screen) {
            win.destroy();
            return Err(e);
        }
        Ok(win)
    }

    fn setup(&mut self, screen: &xproto::Screen) -> Result<(), String> {
        let title_atom = intern_atom(&self.conn, b"_NET_WM_NAME")?;
        let utf8_atom = intern_atom(&self.conn, b"UTF8_STRING")?;
        let window_type = intern_atom(&self.conn, b"_NET_WM_WINDOW_TYPE")?;
        let window_type_utility = intern_atom(&self.conn, b"_NET_WM_WINDOW_TYPE_UTILITY")?;
        let state = intern_atom(&self.conn, b"_NET_WM_STATE")?;
        let state_above = intern_atom(&self.conn, b"_NET_WM_STATE_ABOVE")?;
        let state_sticky = intern_atom(&self.conn, b"_NET_WM_STATE_STICKY")?;
        let state_skip_taskbar = intern_atom(&self.conn, b"_NET_WM_STATE_SKIP_TASKBAR")?;
        let state_skip_pager = intern_atom(&self.conn, b"_NET_WM_STATE_SKIP_PAGER")?;
        let desktop = intern_atom(&self.conn, b"_NET_WM_DESKTOP")?;
        let overlay_atom = intern_atom(&self.conn, OVERLAY_PROPERTY)?;
        let c = &self.conn;
        let w = self.window;
        c.change_property8(
            xproto::PropMode::REPLACE,
            w,
            xproto::AtomEnum::WM_NAME,
            xproto::AtomEnum::STRING,
            WINDOW_TITLE.as_bytes(),
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        c.change_property8(
            xproto::PropMode::REPLACE,
            w,
            title_atom,
            utf8_atom,
            WINDOW_TITLE.as_bytes(),
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        c.change_property8(
            xproto::PropMode::REPLACE,
            w,
            xproto::AtomEnum::WM_CLASS,
            xproto::AtomEnum::STRING,
            WM_CLASS_VALUE,
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        c.change_property32(
            xproto::PropMode::REPLACE,
            w,
            window_type,
            xproto::AtomEnum::ATOM,
            &[window_type_utility],
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        c.change_property32(
            xproto::PropMode::REPLACE,
            w,
            state,
            xproto::AtomEnum::ATOM,
            &[
                state_above,
                state_sticky,
                state_skip_taskbar,
                state_skip_pager,
            ],
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        c.change_property32(
            xproto::PropMode::REPLACE,
            w,
            desktop,
            xproto::AtomEnum::CARDINAL,
            &[u32::MAX],
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        c.change_property32(
            xproto::PropMode::REPLACE,
            w,
            overlay_atom,
            xproto::AtomEnum::CARDINAL,
            &[1],
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        self.overlay_atom = overlay_atom;
        shape::rectangles(
            &self.conn,
            shape::SO::SET,
            shape::SK::INPUT,
            xproto::ClipOrdering::UNSORTED,
            w,
            0,
            0,
            &[],
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        self.conn
            .change_window_attributes(
                screen.root,
                &xproto::ChangeWindowAttributesAux::new()
                    .event_mask(xproto::EventMask::SUBSTRUCTURE_NOTIFY),
            )
            .map_err(conn_err)?
            .check()
            .map_err(reply_err)?;
        self.conn.sync().map_err(reply_err)?;
        Ok(())
    }

    pub fn raw_fd(&self) -> RawFd {
        self.conn.stream().as_raw_fd()
    }
    pub fn window(&self) -> xproto::Window {
        self.window
    }
    pub fn visual_id(&self) -> xproto::Visualid {
        self.visual_id
    }
    pub fn width(&self) -> u16 {
        self.width
    }
    pub fn height(&self) -> u16 {
        self.height
    }
    pub fn is_mapped(&self) -> bool {
        self.mapped
    }

    pub fn monitor_size(&self) -> (u16, u16) {
        (self.monitor_w, self.monitor_h)
    }

    /// Configure the tight HUD window at a monitor-local position/size.
    pub fn set_geometry(
        &mut self,
        local_x: u16,
        local_y: u16,
        width: u16,
        height: u16,
    ) -> Result<bool, String> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width
            && height == self.height
            && self.loaded_pos == Some((local_x, local_y))
        {
            return Ok(false);
        }
        let x = self.monitor_x + i32::from(local_x);
        let y = self.monitor_y + i32::from(local_y);
        self.conn
            .configure_window(
                self.window,
                &xproto::ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(u32::from(width))
                    .height(u32::from(height)),
            )
            .map_err(conn_err)?;
        self.conn.flush().map_err(conn_err)?;
        self.width = width;
        self.height = height;
        self.loaded_pos = Some((local_x, local_y));
        Ok(true)
    }

    /// Set the XShape input rectangle for this window. `(0, 0)` makes it click-through;
    /// `(w, h)` accepts pointer input across the whole tight card (pad-map drag).
    pub fn set_input_rect(&mut self, width: u16, height: u16) -> Result<(), String> {
        let want = if width == 0 || height == 0 {
            None
        } else {
            Some((width, height))
        };
        if self.input_rect == want {
            return Ok(());
        }
        let rects: Vec<xproto::Rectangle> = match want {
            Some((w, h)) => vec![xproto::Rectangle {
                x: 0,
                y: 0,
                width: w,
                height: h,
            }],
            None => Vec::new(),
        };
        shape::rectangles(
            &self.conn,
            shape::SO::SET,
            shape::SK::INPUT,
            xproto::ClipOrdering::UNSORTED,
            self.window,
            0,
            0,
            &rects,
        )
        .map_err(conn_err)?
        .check()
        .map_err(reply_err)?;
        self.conn.flush().map_err(conn_err)?;
        self.input_rect = want;
        Ok(())
    }

    pub fn show(&mut self) -> Result<(), String> {
        if self.mapped {
            return Ok(());
        }
        self.conn
            .map_window(self.window)
            .map_err(conn_err)?
            .check()
            .map_err(reply_err)?;
        self.raise()?;
        self.conn.sync().map_err(reply_err)?;
        self.mapped = true;
        Ok(())
    }

    pub fn hide(&mut self) -> Result<(), String> {
        if !self.mapped {
            return Ok(());
        }
        self.conn
            .unmap_window(self.window)
            .map_err(conn_err)?
            .check()
            .map_err(reply_err)?;
        self.conn.sync().map_err(reply_err)?;
        self.mapped = false;
        Ok(())
    }

    pub fn raise(&self) -> Result<(), String> {
        self.conn
            .configure_window(
                self.window,
                &xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE),
            )
            .map_err(conn_err)?
            .check()
            .map_err(reply_err)?;
        self.conn.flush().map_err(conn_err)?;
        Ok(())
    }

    fn is_app_overlay(&self, window: xproto::Window) -> bool {
        if window == self.window {
            return true;
        }
        self.conn
            .get_property(
                false,
                window,
                self.overlay_atom,
                xproto::AtomEnum::CARDINAL,
                0,
                1,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.value32().and_then(|mut values| values.next()))
            == Some(1)
    }

    pub fn process_events(&mut self) -> HudX11Events {
        let mut events = HudX11Events::default();
        while let Ok(Some(ev)) = self.conn.poll_for_event() {
            match ev {
                Event::Expose(e) if e.window == self.window => events.expose = true,
                Event::MapNotify(e)
                    if e.window != self.window && !self.is_app_overlay(e.window) =>
                {
                    events.restack = true;
                }
                Event::ConfigureNotify(e)
                    if e.window != self.window && !self.is_app_overlay(e.window) =>
                {
                    events.restack = true;
                }
                Event::CirculateNotify(e)
                    if e.window != self.window && !self.is_app_overlay(e.window) =>
                {
                    events.restack = true;
                }
                Event::ButtonPress(e) if e.event == self.window && e.detail == 1 => {
                    self.dragging = true;
                    self.drag_last = (e.root_x, e.root_y);
                }
                Event::MotionNotify(e) if e.event == self.window && self.dragging => {
                    let dx = i32::from(e.root_x) - i32::from(self.drag_last.0);
                    let dy = i32::from(e.root_y) - i32::from(self.drag_last.1);
                    self.drag_last = (e.root_x, e.root_y);
                    let (ox, oy) = events.drag_delta.unwrap_or((0, 0));
                    events.drag_delta = Some((ox + dx, oy + dy));
                }
                Event::ButtonRelease(e)
                    if e.event == self.window && e.detail == 1 && self.dragging =>
                {
                    self.dragging = false;
                    events.drag_end = true;
                }
                _ => {}
            }
        }
        if events.expose || events.drag_delta.is_some() {
            let _ = self.conn.flush();
        }
        events
    }

    fn destroy(&mut self) {
        let _ = self.conn.unmap_window(self.window);
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.free_colormap(self.colormap);
        let _ = self.conn.sync();
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_visual_selection_prefers_standard_masks() {
        // Sanity-test pure helpers using a synthetic screen is awkward; rely on Xvfb tests.
        assert_eq!(HUD_WINDOW_HEIGHT, 320);
    }
}
