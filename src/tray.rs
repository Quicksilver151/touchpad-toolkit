//! XEmbed systray icon and popup menu (polled x11rb connection; no GTK/D-Bus/threads).
//! Adapted from the owner's fountain-of-colors tray implementation.

use std::os::fd::BorrowedFd;

const ICON_SIZE: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Configure,
    ReloadConfig,
    TogglePause,
    TogglePadMap,
    Quit,
}

pub struct Tray {
    inner: platform::TrayImpl,
    paused: bool,
    pad_map_visible: bool,
}

impl Tray {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            inner: platform::TrayImpl::new()?,
            paused: false,
            pad_map_visible: false,
        })
    }

    pub fn borrowed_fd(&self) -> Option<BorrowedFd<'_>> {
        self.inner.borrowed_fd()
    }

    pub fn set_state(&mut self, paused: bool, pad_map_visible: bool) {
        self.paused = paused;
        self.pad_map_visible = pad_map_visible;
    }

    pub fn poll_action(&mut self) -> Option<TrayAction> {
        self.inner.poll(self.paused, self.pad_map_visible)
    }
}

/// Deterministic 32x32 RGBA touchpad glyph: rounded slate pad with lavender accent dots.
pub fn tray_icon_rgba() -> Vec<u8> {
    const W: usize = ICON_SIZE as usize;
    const H: usize = ICON_SIZE as usize;
    let mut rgba = vec![0u8; W * H * 4];
    let mut put = |x: usize, y: usize, rgb: [u8; 3], a: u8| {
        if x < W && y < H {
            let o = (y * W + x) * 4;
            rgba[o..o + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
        }
    };
    for y in 7..25 {
        for x in 3..29 {
            let edge = y == 7 || y == 24 || x == 3 || x == 28;
            let corner = (y == 7 || y == 24) && (x == 3 || x == 28);
            if corner {
                continue;
            }
            if edge {
                put(x, y, [0xb4, 0xbe, 0xfe], 220);
            } else {
                put(x, y, [0x31, 0x32, 0x44], 235);
            }
        }
    }
    for (cx, cy) in [
        (10usize, 12usize),
        (16, 12),
        (22, 12),
        (10, 19),
        (16, 19),
        (22, 19),
    ] {
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                if dx == 0 || dy == 0 {
                    put(
                        (cx as isize + dx) as usize,
                        (cy as isize + dy) as usize,
                        [0xcd, 0xd6, 0xf4],
                        255,
                    );
                }
            }
        }
        put(cx, cy, [0xb4, 0xbe, 0xfe], 255);
    }
    rgba
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{TrayAction, tray_icon_rgba};
    use crate::tray_font::{GLYPH_HEIGHT, GLYPH_WIDTH, glyph};
    use std::os::fd::{AsFd, BorrowedFd};
    use x11rb::CURRENT_TIME;
    use x11rb::NONE;
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::*;
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    const ICON_PX: u16 = 24;
    const MENU_W: u16 = 220;
    const MENU_H: u16 = 170;
    const PAD_TOP: i16 = 6;
    const ITEM_H: i16 = 30;
    const SEP_H: i16 = 8;
    const GLYPH_W: i32 = GLYPH_WIDTH as i32;
    const GLYPH_H: i32 = GLYPH_HEIGHT as i32;
    const TEXT_X: i16 = 16;

    const BG: [u8; 3] = [0x1e, 0x1e, 0x2e];
    const BORDER: [u8; 3] = [0x45, 0x47, 0x5a];
    const HOVER: [u8; 3] = [0x31, 0x32, 0x44];
    const ACCENT: [u8; 3] = [0xb4, 0xbe, 0xfe];
    const TEXT: [u8; 3] = [0xcd, 0xd6, 0xf4];
    const SEP: [u8; 3] = [0x45, 0x47, 0x5a];

    pub struct TrayImpl {
        conn: RustConnection,
        root: Window,
        depth: u8,
        icon_window: Window,
        menu_window: Window,
        gc: Gcontext,
        screen_visual: Visualid,
        tray_atom: Atom,
        opcode_atom: Atom,
        xembed_info: Atom,
        manager_atom: Atom,
        icon_rgba: Vec<u8>,
        icon_w: u16,
        icon_h: u16,
        pixels: Vec<u8>,
        visible: bool,
        hover: Option<usize>,
        origin_x: i16,
        origin_y: i16,
        screen_w: i32,
        screen_h: i32,
        paused: bool,
        pad_map_visible: bool,
    }

    impl TrayImpl {
        pub fn new() -> Result<Self, String> {
            let (conn, screen_num) = RustConnection::connect(None)
                .map_err(|error| format!("cannot connect for tray: {error}"))?;
            let screen = &conn.setup().roots[screen_num];
            let root = screen.root;
            let depth = screen.root_depth;
            let screen_w = i32::from(screen.width_in_pixels);
            let screen_h = i32::from(screen.height_in_pixels);

            let gc = conn
                .generate_id()
                .map_err(|error| format!("tray gc id: {error}"))?;
            conn.create_gc(gc, root, &CreateGCAux::new())
                .map_err(|error| format!("tray gc: {error}"))?;

            let menu_window = conn
                .generate_id()
                .map_err(|error| format!("tray menu window id: {error}"))?;
            conn.create_window(
                depth,
                menu_window,
                root,
                0,
                0,
                MENU_W,
                MENU_H,
                0,
                WindowClass::INPUT_OUTPUT,
                screen.root_visual,
                &CreateWindowAux::new()
                    .override_redirect(1u32)
                    .background_pixel(pixel(BG))
                    .event_mask(
                        EventMask::EXPOSURE
                            | EventMask::BUTTON_PRESS
                            | EventMask::BUTTON_RELEASE
                            | EventMask::POINTER_MOTION,
                    ),
            )
            .map_err(|error| format!("tray menu window: {error}"))?;

            let overlay_atom = conn
                .intern_atom(false, b"_TOUCHPAD_TOOLKIT_OVERLAY")
                .map_err(|error| format!("tray atom: {error}"))?
                .reply()
                .map_err(|error| format!("tray atom reply: {error}"))?
                .atom;
            conn.change_property32(
                PropMode::REPLACE,
                menu_window,
                overlay_atom,
                AtomEnum::CARDINAL,
                &[1],
            )
            .map_err(|error| format!("tray menu overlay property: {error}"))?
            .check()
            .map_err(|error| format!("tray menu overlay property check: {error}"))?;
            let xembed_info = conn
                .intern_atom(false, b"_XEMBED_INFO")
                .map_err(|error| format!("tray atom: {error}"))?
                .reply()
                .map_err(|error| format!("tray atom reply: {error}"))?
                .atom;
            let tray_atom = conn
                .intern_atom(false, format!("_NET_SYSTEM_TRAY_S{screen_num}").as_bytes())
                .map_err(|error| format!("tray selection atom: {error}"))?
                .reply()
                .map_err(|error| format!("tray selection atom reply: {error}"))?
                .atom;
            let opcode_atom = conn
                .intern_atom(false, b"_NET_SYSTEM_TRAY_OPCODE")
                .map_err(|error| format!("tray opcode atom: {error}"))?
                .reply()
                .map_err(|error| format!("tray opcode atom reply: {error}"))?
                .atom;
            let manager_atom = conn
                .intern_atom(false, b"MANAGER")
                .map_err(|error| format!("tray manager atom: {error}"))?
                .reply()
                .map_err(|error| format!("tray manager atom reply: {error}"))?
                .atom;
            let visual = screen.root_visual;
            let icon_window = create_icon_window(&conn, root, depth, visual, xembed_info)?;
            // Tray managers announce restarts with a MANAGER ClientMessage to the root;
            // watch root events so the icon can re-dock into a reopened tray.
            conn.change_window_attributes(
                root,
                &ChangeWindowAttributesAux::new()
                    .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_NOTIFY),
            )
            .map_err(|error| format!("tray root watch: {error}"))?;
            let owner = conn
                .get_selection_owner(tray_atom)
                .map_err(|error| format!("tray selection owner: {error}"))?
                .reply()
                .map_err(|error| format!("tray selection owner reply: {error}"))?
                .owner;
            if owner != NONE {
                send_dock_request(&conn, owner, icon_window, opcode_atom)?;
            }
            conn.flush()
                .map_err(|error| format!("tray flush: {error}"))?;

            Ok(Self {
                conn,
                root,
                depth,
                icon_window,
                menu_window,
                gc,
                screen_visual: visual,
                tray_atom,
                opcode_atom,
                xembed_info,
                manager_atom,
                icon_rgba: tray_icon_rgba(),
                icon_w: ICON_PX,
                icon_h: ICON_PX,
                pixels: vec![0u8; usize::from(MENU_W) * usize::from(MENU_H) * 4],
                visible: false,
                hover: None,
                origin_x: 0,
                origin_y: 0,
                screen_w,
                screen_h,
                paused: false,
                pad_map_visible: false,
            })
        }

        pub fn borrowed_fd(&self) -> Option<BorrowedFd<'_>> {
            Some(self.conn.stream().as_fd())
        }

        pub fn poll(&mut self, paused: bool, pad_map_visible: bool) -> Option<TrayAction> {
            loop {
                match self.conn.poll_for_event() {
                    Ok(Some(event)) => {
                        if let Some(action) = self.handle_event(&event, paused, pad_map_visible) {
                            return Some(action);
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        self.close_menu();
                        break;
                    }
                }
            }
            None
        }

        fn handle_event(
            &mut self,
            event: &Event,
            paused: bool,
            pad_map_visible: bool,
        ) -> Option<TrayAction> {
            match event {
                Event::DestroyNotify(e) if e.window == self.icon_window => {
                    // A closing tray may destroy its tray window and inferiors.
                    match create_icon_window(
                        &self.conn,
                        self.root,
                        self.depth,
                        self.screen_visual,
                        self.xembed_info,
                    ) {
                        Ok(window) => {
                            self.icon_window = window;
                            self.icon_w = ICON_PX;
                            self.icon_h = ICON_PX;
                            if let Some(owner) = self.query_owner() {
                                let _ = send_dock_request(
                                    &self.conn,
                                    owner,
                                    self.icon_window,
                                    self.opcode_atom,
                                );
                                let _ = self.conn.flush();
                            }
                        }
                        Err(_) => {
                            self.icon_window = NONE;
                        }
                    }
                }
                Event::ReparentNotify(e) if e.window == self.icon_window => {
                    if e.parent == self.root {
                        // Manager closed and released the icon to root: hide it rather
                        // than leaving a floating icon window on the desktop.
                        let _ = self.conn.unmap_window(self.icon_window);
                        let _ = self.conn.flush();
                    }
                }
                Event::ClientMessage(e) if e.type_ == self.manager_atom => {
                    let data = e.data.as_data32();
                    if data[1] == self.tray_atom {
                        let owner = if data[2] != 0 {
                            data[2]
                        } else {
                            self.query_owner().unwrap_or(NONE)
                        };
                        if owner != NONE {
                            if self.icon_window == NONE
                                && let Ok(window) = create_icon_window(
                                    &self.conn,
                                    self.root,
                                    self.depth,
                                    self.screen_visual,
                                    self.xembed_info,
                                )
                            {
                                self.icon_window = window;
                                self.icon_w = ICON_PX;
                                self.icon_h = ICON_PX;
                            }
                            if self.icon_window != NONE {
                                let _ = send_dock_request(
                                    &self.conn,
                                    owner,
                                    self.icon_window,
                                    self.opcode_atom,
                                );
                                let _ = self.conn.flush();
                            }
                        }
                    }
                }
                Event::Expose(e) if e.window == self.icon_window => self.draw_icon(),
                Event::ConfigureNotify(e) if e.window == self.icon_window => {
                    if e.width > 0
                        && e.height > 0
                        && (e.width != self.icon_w || e.height != self.icon_h)
                    {
                        self.icon_w = e.width;
                        self.icon_h = e.height;
                    }
                    self.draw_icon();
                }
                Event::ButtonPress(e) if e.event == self.icon_window => {
                    if !self.visible {
                        self.open_menu(
                            i32::from(e.root_x),
                            i32::from(e.root_y),
                            paused,
                            pad_map_visible,
                        );
                    }
                }
                Event::MotionNotify(e) if self.visible => {
                    let local_x = e.root_x - self.origin_x;
                    let local_y = e.root_y - self.origin_y;
                    let hover = item_at(local_x, local_y);
                    if hover != self.hover {
                        self.hover = hover;
                        self.draw_menu();
                        let _ = self.conn.flush();
                    }
                }
                Event::ButtonPress(e) if self.visible => {
                    let local_x = e.root_x - self.origin_x;
                    let local_y = e.root_y - self.origin_y;
                    let action = action_at(local_x, local_y);
                    self.close_menu();
                    return action;
                }
                Event::Expose(e) if e.window == self.menu_window && self.visible => {
                    self.draw_menu();
                }
                Event::MapNotify(e) if self.visible && e.window != self.menu_window => {
                    self.raise_menu();
                }
                Event::ConfigureNotify(e) if self.visible && e.window != self.menu_window => {
                    self.raise_menu();
                }
                Event::CirculateNotify(e) if self.visible && e.window != self.menu_window => {
                    self.raise_menu();
                }
                _ => {}
            }
            None
        }

        fn query_owner(&self) -> Option<Window> {
            let reply = self
                .conn
                .get_selection_owner(self.tray_atom)
                .ok()?
                .reply()
                .ok()?;
            (reply.owner != NONE).then_some(reply.owner)
        }

        fn open_menu(&mut self, px: i32, py: i32, paused: bool, pad_map_visible: bool) {
            if self.visible {
                return;
            }
            self.paused = paused;
            self.pad_map_visible = pad_map_visible;
            self.hover = None;
            self.origin_x = (px - i32::from(MENU_W) / 2)
                .clamp(0, (self.screen_w - i32::from(MENU_W)).max(0))
                as i16;
            self.origin_y = (py + 10).clamp(0, (self.screen_h - i32::from(MENU_H)).max(0)) as i16;
            self.draw_menu();
            let _ = self.conn.configure_window(
                self.menu_window,
                &ConfigureWindowAux::new()
                    .x(i32::from(self.origin_x))
                    .y(i32::from(self.origin_y))
                    .width(u32::from(MENU_W))
                    .height(u32::from(MENU_H))
                    .stack_mode(StackMode::ABOVE),
            );
            let _ = self.conn.map_window(self.menu_window);
            self.raise_menu();
            let _ = self
                .conn
                .grab_pointer(
                    false,
                    self.root,
                    EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    NONE,
                    NONE,
                    CURRENT_TIME,
                )
                .map(|cookie| cookie.reply());
            let _ = self.conn.flush();
            self.visible = true;
        }

        fn close_menu(&mut self) {
            if !self.visible {
                return;
            }
            self.visible = false;
            let _ = self.conn.ungrab_pointer(CURRENT_TIME);
            let _ = self.conn.unmap_window(self.menu_window);
            let _ = self.conn.flush();
            self.hover = None;
        }

        fn raise_menu(&self) {
            let _ = self.conn.configure_window(
                self.menu_window,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            );
            let _ = self.conn.flush();
        }

        fn draw_icon(&mut self) {
            if self.icon_window == NONE {
                return;
            }
            let w = self.icon_w.max(1);
            let h = self.icon_h.max(1);
            let src_size = crate::tray::ICON_SIZE as usize;
            let mut bgrx = vec![0u8; usize::from(w) * usize::from(h) * 4];
            for y in 0..usize::from(h) {
                let sy = y * src_size / usize::from(h);
                for x in 0..usize::from(w) {
                    let sx = x * src_size / usize::from(w);
                    let src = (sy * src_size + sx) * 4;
                    let a = u32::from(self.icon_rgba[src + 3]);
                    let b = (u32::from(self.icon_rgba[src + 2]) * a / 255) as u8;
                    let g = (u32::from(self.icon_rgba[src + 1]) * a / 255) as u8;
                    let r = (u32::from(self.icon_rgba[src]) * a / 255) as u8;
                    let dst = (y * usize::from(w) + x) * 4;
                    bgrx[dst] = b;
                    bgrx[dst + 1] = g;
                    bgrx[dst + 2] = r;
                }
            }
            let _ = self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                self.icon_window,
                self.gc,
                w,
                h,
                0,
                0,
                0,
                self.depth,
                &bgrx,
            );
            let _ = self.conn.flush();
        }

        fn draw_menu(&mut self) {
            let w = usize::from(MENU_W);
            fill_rect(
                &mut self.pixels,
                w,
                0,
                0,
                i32::from(MENU_W),
                i32::from(MENU_H),
                BG,
            );
            fill_rect(&mut self.pixels, w, 0, 0, i32::from(MENU_W), 1, BORDER);
            fill_rect(
                &mut self.pixels,
                w,
                0,
                i32::from(MENU_H) - 1,
                i32::from(MENU_W),
                1,
                BORDER,
            );
            fill_rect(&mut self.pixels, w, 0, 0, 1, i32::from(MENU_H), BORDER);
            fill_rect(
                &mut self.pixels,
                w,
                i32::from(MENU_W) - 1,
                0,
                1,
                i32::from(MENU_H),
                BORDER,
            );
            let labels = self.labels();
            for (index, (label, y, height)) in labels.iter().enumerate() {
                if index == 4 {
                    fill_rect(
                        &mut self.pixels,
                        w,
                        8,
                        i32::from(*y) + i32::from(*height) / 2,
                        i32::from(MENU_W) - 16,
                        2,
                        SEP,
                    );
                    continue;
                }
                if self.hover == Some(index) {
                    fill_rect(
                        &mut self.pixels,
                        w,
                        4,
                        i32::from(*y),
                        i32::from(MENU_W) - 8,
                        i32::from(*height),
                        HOVER,
                    );
                    fill_rect(
                        &mut self.pixels,
                        w,
                        4,
                        i32::from(*y),
                        2,
                        i32::from(*height),
                        ACCENT,
                    );
                }
                let text_y = i32::from(*y) + (i32::from(*height) - GLYPH_H) / 2;
                draw_text(&mut self.pixels, w, i32::from(TEXT_X), text_y, label, TEXT);
            }
            let _ = self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                self.menu_window,
                self.gc,
                MENU_W,
                MENU_H,
                0,
                0,
                0,
                self.depth,
                &self.pixels,
            );
        }

        fn labels(&self) -> [(&'static str, i16, i16); 6] {
            [
                ("Configure...", PAD_TOP, ITEM_H),
                (
                    if self.paused {
                        "Resume gestures"
                    } else {
                        "Pause gestures"
                    },
                    PAD_TOP + ITEM_H,
                    ITEM_H,
                ),
                ("Reload config", PAD_TOP + ITEM_H * 2, ITEM_H),
                (
                    if self.pad_map_visible {
                        "Hide pad map"
                    } else {
                        "Show pad map"
                    },
                    PAD_TOP + ITEM_H * 3,
                    ITEM_H,
                ),
                ("", PAD_TOP + ITEM_H * 4, SEP_H),
                ("Quit", PAD_TOP + ITEM_H * 4 + SEP_H, ITEM_H),
            ]
        }
    }

    fn create_icon_window(
        conn: &RustConnection,
        root: Window,
        depth: u8,
        visual: Visualid,
        xembed_info: Atom,
    ) -> Result<Window, String> {
        let icon_window = conn
            .generate_id()
            .map_err(|error| format!("tray icon window id: {error}"))?;
        conn.create_window(
            depth,
            icon_window,
            root,
            0,
            0,
            ICON_PX,
            ICON_PX,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new()
                .override_redirect(1u32)
                .background_pixel(0)
                .event_mask(
                    EventMask::EXPOSURE
                        | EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::STRUCTURE_NOTIFY,
                ),
        )
        .map_err(|error| format!("tray icon window: {error}"))?;
        conn.change_property32(
            PropMode::REPLACE,
            icon_window,
            xembed_info,
            xembed_info,
            &[0, 1],
        )
        .map_err(|error| format!("tray xembed info: {error}"))?;
        Ok(icon_window)
    }

    fn send_dock_request(
        conn: &RustConnection,
        owner: Window,
        icon_window: Window,
        opcode_atom: Atom,
    ) -> Result<(), String> {
        let event =
            ClientMessageEvent::new(32, owner, opcode_atom, [CURRENT_TIME, 0, icon_window, 0, 0]);
        conn.send_event(false, owner, EventMask::NO_EVENT, event)
            .map_err(|error| format!("tray dock request: {error}"))?;
        Ok(())
    }

    fn item_at(x: i16, y: i16) -> Option<usize> {
        if x < 0 || x >= MENU_W as i16 {
            return None;
        }
        let mut y = y - PAD_TOP;
        if y < 0 {
            return None;
        }
        for index in [0usize, 1, 2, 3] {
            if y < ITEM_H {
                return Some(index);
            }
            y -= ITEM_H;
        }
        if y < SEP_H {
            return None;
        }
        y -= SEP_H;
        if y < ITEM_H { Some(5) } else { None }
    }

    fn action_at(x: i16, y: i16) -> Option<TrayAction> {
        match item_at(x, y) {
            Some(0) => Some(TrayAction::Configure),
            Some(1) => Some(TrayAction::TogglePause),
            Some(2) => Some(TrayAction::ReloadConfig),
            Some(3) => Some(TrayAction::TogglePadMap),
            Some(5) => Some(TrayAction::Quit),
            _ => None,
        }
    }

    fn pixel(rgb: [u8; 3]) -> u32 {
        (u32::from(rgb[0]) << 16) | (u32::from(rgb[1]) << 8) | u32::from(rgb[2])
    }

    fn fill_rect(buf: &mut [u8], stride: usize, x: i32, y: i32, w: i32, h: i32, rgb: [u8; 3]) {
        let height = buf.len() / (stride * 4);
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(stride as i32);
        let y1 = (y + h).min(height as i32);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for py in y0..y1 {
            for px in x0..x1 {
                let offset = (py as usize * stride + px as usize) * 4;
                buf[offset] = rgb[2];
                buf[offset + 1] = rgb[1];
                buf[offset + 2] = rgb[0];
                buf[offset + 3] = 0;
            }
        }
    }

    fn draw_text(buf: &mut [u8], stride: usize, x: i32, y: i32, text: &str, rgb: [u8; 3]) {
        for (i, ch) in text.chars().enumerate() {
            let rows = glyph(ch);
            let gx = x + i as i32 * GLYPH_W;
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..GLYPH_W {
                    if bits & (1 << (GLYPH_W - 1 - col)) != 0 {
                        fill_rect(buf, stride, gx + col, y + row as i32, 1, 1, rgb);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_valid_rgba_with_transparent_and_colored_pixels() {
        let rgba = tray_icon_rgba();
        assert_eq!(rgba.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        let pixels = rgba.as_chunks::<4>().0;
        assert!(pixels.iter().any(|pixel| pixel[3] == 0));
        assert!(pixels.iter().any(|pixel| pixel[3] == 255));
        assert!(pixels.iter().any(|p| p[..3] == [0xb4, 0xbe, 0xfe]));
        assert!(pixels.iter().any(|p| p[..3] == [0xcd, 0xd6, 0xf4]));
    }

    #[test]
    fn spleen_font_covers_printable_ascii_and_menu_labels() {
        for code in 0x20u8..=0x7e {
            let ch = char::from(code);
            let rows = crate::tray_font::glyph(ch);
            if ch != ' ' {
                assert!(
                    rows.iter().any(|row| *row != 0),
                    "missing printable ASCII glyph {ch:?} (0x{code:02x})"
                );
            } else {
                assert!(rows.iter().all(|row| *row == 0), "space must be blank");
            }
        }
        for label in [
            "Configure...",
            "Reload config",
            "Pause gestures",
            "Resume gestures",
            "Show pad map",
            "Hide pad map",
            "Quit",
        ] {
            for ch in label.chars() {
                assert!(ch.is_ascii(), "menu label must stay ASCII: {ch:?}");
                if ch != ' ' {
                    assert!(
                        crate::tray_font::glyph(ch).iter().any(|row| *row != 0),
                        "missing glyph {ch:?}"
                    );
                }
            }
        }
        assert_eq!(
            crate::tray_font::glyph('\u{2603}'),
            crate::tray_font::glyph('?'),
            "non-ASCII falls back to ?"
        );
    }
}
