//! Private-Xvfb HUD integration checks. Run via tests/hud-xvfb.sh (ignored by default).
//! Verifies the tight per-widget windows (top-centre popup, top-right pad map).

use std::collections::BTreeMap;

use touchpad_toolkit::config::Config;
use touchpad_toolkit::engine::{AxisUpdate, Output};
use touchpad_toolkit::hud::{Hud, PadMapData};
use touchpad_toolkit::media::MediaPopupData;
use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, MapState};
use x11rb::rust_connection::RustConnection;

fn connect() -> RustConnection {
    let (c, _) = RustConnection::connect(None).expect("connect X11");
    c
}
fn map_state(conn: &RustConnection, win: u32) -> MapState {
    conn.get_window_attributes(win)
        .unwrap()
        .reply()
        .unwrap()
        .map_state
}
fn input_shape(conn: &RustConnection, win: u32) -> Vec<(i16, i16, u16, u16)> {
    conn.shape_get_rectangles(win, shape::SK::INPUT)
        .unwrap()
        .reply()
        .unwrap()
        .rectangles
        .iter()
        .map(|r| (r.x, r.y, r.width, r.height))
        .collect()
}
fn input_shape_empty(conn: &RustConnection, win: u32) -> bool {
    input_shape(conn, win).is_empty()
}
fn geometry(conn: &RustConnection, win: u32) -> (i16, i16, u16, u16) {
    let g = conn.get_geometry(win).unwrap().reply().unwrap();
    (g.x, g.y, g.width, g.height)
}
fn image(conn: &RustConnection, win: u32, x: i16, y: i16, w: u16, h: u16) -> Vec<u8> {
    conn.get_image(ImageFormat::Z_PIXMAP, win, x, y, w, h, u32::MAX)
        .unwrap()
        .reply()
        .unwrap()
        .data
}
fn nonzero(bytes: &[u8]) -> usize {
    bytes
        .chunks(4)
        .filter(|px| px.iter().any(|b| *b != 0))
        .count()
}

#[test]
#[ignore = "requires private Xvfb + software GL opt-in; run tests/hud-xvfb.sh"]
fn hud_tight_windows_lifecycle_dock_axis_padmap_and_pixels() {
    let cfg = Config::parse(Config::template()).unwrap();
    let axis_cfg = Config::parse(
        "[zones]\nbottom={rect=[0,88,100,12]}\n[[axes]]\nname='seek'\nzone='bottom'\naxis='x'\nfingers=1\nmode='absolute'\nstep_pct=1.0\nlabel='Seek'\noverlay=true\ncommand='x'\n",
    )
    .unwrap();
    let mut hud = Hud::new(cfg.hud.clone()).expect("create HUD windows");
    let popup_win = hud.popup_window_id();
    let map_win = hud.map_window_id();
    let conn = connect();
    std::thread::sleep(std::time::Duration::from_millis(50));
    // Both windows exist, start 1x1 and unmapped, and are click-through.
    for w in [popup_win, map_win] {
        let (_, _, gw, gh) = geometry(&conn, w);
        assert_eq!((gw, gh), (1, 1), "hidden HUD windows stay 1x1");
        assert_eq!(map_state(&conn, w), MapState::UNMAPPED);
        assert!(
            input_shape_empty(&conn, w),
            "HUD input shape must be click-through"
        );
    }
    assert!(!hud.popup_mapped() && !hud.map_mapped());
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, popup_win), MapState::UNMAPPED);
    assert_eq!(map_state(&conn, map_win), MapState::UNMAPPED);

    // Dock popup: only the popup window maps, sized/positioned tightly to the dock bar.
    hud.apply_outputs(&[Output::DockOpened { dock: 0, item: 0 }], &cfg);
    hud.sync().unwrap();
    assert!(hud.popup_mapped() && !hud.map_mapped());
    assert_eq!(map_state(&conn, popup_win), MapState::VIEWABLE);
    assert_eq!(map_state(&conn, map_win), MapState::UNMAPPED);
    assert_eq!(
        geometry(&conn, popup_win),
        (744, 16, 432, 44),
        "dock window must be exactly the 432x44 bar at top-centre"
    );
    assert!(input_shape_empty(&conn, popup_win));
    std::thread::sleep(std::time::Duration::from_millis(80));
    let bar0 = image(&conn, popup_win, 0, 0, 432, 44);
    assert!(
        nonzero(&bar0) > 1000,
        "dock should paint a visible bar, nonzero={}",
        nonzero(&bar0)
    );
    let corner = image(&conn, popup_win, 0, 0, 1, 1);
    assert!(
        corner.iter().any(|b| *b != 0),
        "outer window corner must be painted full-bleed; compositor rounds it, not egui"
    );
    hud.apply_outputs(&[Output::DockSelectionChanged { dock: 0, item: 2 }], &cfg);
    hud.sync().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(80));
    let bar2 = image(&conn, popup_win, 0, 0, 432, 44);
    assert_ne!(bar0, bar2, "selection highlight should repaint the dock");
    assert_eq!(geometry(&conn, popup_win), (744, 16, 432, 44));
    hud.apply_outputs(
        &[Output::DockClosed {
            dock: 0,
            committed: true,
        }],
        &cfg,
    );
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, popup_win), MapState::UNMAPPED);
    assert!(!hud.popup_mapped());

    // Axis popup (overlay=true) reuses the tight popup window at 412x44, x=754.
    hud.apply_outputs(
        &[Output::AxisOpened {
            axis: 0,
            value: 0.25,
            value_pct: 25.0,
            overlay: true,
        }],
        &axis_cfg,
    );
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, popup_win), MapState::VIEWABLE);
    assert_eq!(geometry(&conn, popup_win), (754, 16, 412, 44));
    std::thread::sleep(std::time::Duration::from_millis(80));
    let bar25 = image(&conn, popup_win, 0, 0, 412, 44);
    assert!(nonzero(&bar25) > 1000, "axis popup should paint");
    hud.apply_outputs(
        &[Output::AxisChanged {
            axis: 0,
            update: AxisUpdate {
                value: 0.8,
                value_pct: 80.0,
                steps: 1,
                delta_steps: 0,
                delta_pct: 0.0,
            },
        }],
        &axis_cfg,
    );
    hud.sync().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(80));
    let bar80 = image(&conn, popup_win, 0, 0, 412, 44);
    assert_ne!(bar25, bar80, "axis fill/label should change with value");
    hud.apply_outputs(
        &[Output::AxisClosed {
            axis: 0,
            committed: true,
        }],
        &axis_cfg,
    );
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, popup_win), MapState::UNMAPPED);

    // Media seek popup: two-line timeline card at the same top-centre slot.
    hud.set_media_popup(Some(MediaPopupData {
        title: "A very long media title that must elide before the time readout".into(),
        preview_us: 30_000_000,
        duration_us: 120_000_000,
    }));
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, popup_win), MapState::VIEWABLE);
    assert_eq!(geometry(&conn, popup_win), (754, 16, 412, 64));
    std::thread::sleep(std::time::Duration::from_millis(80));
    let media30 = image(&conn, popup_win, 0, 0, 412, 64);
    assert!(
        nonzero(&media30) > 1000,
        "media popup should paint title/time/timeline"
    );
    hud.set_media_popup(Some(MediaPopupData {
        title: "A very long media title that must elide before the time readout".into(),
        preview_us: 90_000_000,
        duration_us: 120_000_000,
    }));
    hud.sync().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(80));
    let media90 = image(&conn, popup_win, 0, 0, 412, 64);
    assert_ne!(media30, media90, "media timeline fill should update");
    hud.set_media_popup(None);
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, popup_win), MapState::UNMAPPED);

    // Pad map: only the map window maps, sized to the card and aligned top-right.
    let zones = BTreeMap::from([(
        "top".to_string(),
        touchpad_toolkit::zones::Zone::from_percent("top", [0.0, 0.0, 100.0, 12.0]),
    )]);
    hud.set_pad_map(Some(PadMapData {
        device: "ASUP1411:00 093A:200B Touchpad".into(),
        width_mm: 100.0,
        height_mm: 70.0,
        zones,
        contacts: vec![(0.5, 0.5), (0.25, 0.25)],
        paused: true,
    }));
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, map_win), MapState::VIEWABLE);
    assert_eq!(map_state(&conn, popup_win), MapState::UNMAPPED);
    assert_eq!(
        geometry(&conn, map_win),
        (1644, 20, 256, 210),
        "pad map card must be exactly 256x210 at top-right"
    );
    assert_eq!(
        input_shape(&conn, map_win),
        vec![(0, 0, 256, 210)],
        "pad-map card accepts pointer drags across its tight card only"
    );
    std::thread::sleep(std::time::Duration::from_millis(80));
    let map_img = image(&conn, map_win, 0, 0, 256, 210);
    assert!(
        nonzero(&map_img) > 1000,
        "pad map should paint its tight card"
    );

    // Drag the pad map with real pointer events (xdotool on the private Xvfb display):
    // 1700,100 -> 1100,400 = delta (-600, +300), moving the card from (1644,20) to
    // (1044,320) and producing a normalized position on release.
    let status = std::process::Command::new("xdotool")
        .args([
            "mousemove",
            "--sync",
            "1700",
            "100",
            "mousedown",
            "1",
            "mousemove",
            "--sync",
            "1100",
            "400",
            "mouseup",
            "1",
        ])
        .status()
        .expect("run xdotool drag");
    assert!(status.success(), "xdotool drag failed: {status}");
    hud.process_events();
    hud.sync().unwrap();
    assert_eq!(
        geometry(&conn, map_win),
        (1044, 320, 256, 210),
        "pad map should follow the drag delta"
    );
    let (nx, ny) = hud
        .take_map_settled()
        .expect("drag release settles a normalized pad-map position");
    assert!((nx - 1024.0 / 1624.0).abs() < 1e-3, "nx={nx}");
    assert!((ny - 300.0 / 830.0).abs() < 1e-3, "ny={ny}");
    assert_eq!(input_shape(&conn, map_win), vec![(0, 0, 256, 210)]);

    hud.set_pad_map(None);
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, map_win), MapState::UNMAPPED);
    assert!(!hud.map_mapped());
    drop(hud);
}

#[test]
#[ignore = "requires private Xvfb; run tests/hud-xvfb.sh"]
fn pointer_lock_confines_cursor_while_active_and_releases() {
    use std::process::Command;
    use touchpad_toolkit::pointer::PointerLock;

    let (conn, screen_num) = RustConnection::connect(None).expect("connect X11");
    let root = conn.setup().roots[screen_num].root;
    let pointer = |conn: &RustConnection| {
        let r = conn.query_pointer(root).unwrap().reply().unwrap();
        (r.root_x, r.root_y)
    };
    let move_to = |x: &str, y: &str| {
        let status = Command::new("xdotool")
            .args(["mousemove", "--sync", x, y])
            .status()
            .expect("run xdotool mousemove");
        assert!(status.success());
    };
    move_to("500", "500");
    assert_eq!(pointer(&conn), (500, 500));

    let mut lock = PointerLock::new().expect("create pointer lock");
    lock.set_locked(true, false);
    assert!(lock.is_locked(), "private Xvfb should allow XGrabPointer");

    // Motion attempts (including synthetic XTest motion) stay confined.
    move_to("900", "700");
    assert_eq!(pointer(&conn), (500, 500));
    std::thread::sleep(std::time::Duration::from_millis(30));
    assert_eq!(pointer(&conn), (500, 500));

    lock.set_locked(false, false);
    assert!(!lock.is_locked());
    move_to("900", "700");
    assert_eq!(pointer(&conn), (900, 700));
}
