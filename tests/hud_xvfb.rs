//! Private-Xvfb HUD integration checks. Run via tests/hud-xvfb.sh (ignored by default).

use std::collections::BTreeMap;

use touchpad_toolkit::config::Config;
use touchpad_toolkit::engine::{AxisUpdate, Output};
use touchpad_toolkit::hud::{Hud, PadMapData};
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

fn input_shape_empty(conn: &RustConnection, win: u32) -> bool {
    conn.shape_get_rectangles(win, shape::SK::INPUT)
        .unwrap()
        .reply()
        .unwrap()
        .rectangles
        .is_empty()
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
fn hud_window_lifecycle_dock_axis_padmap_and_pixels() {
    let cfg = Config::parse(Config::template()).unwrap();
    let axis_cfg = Config::parse(
        "[zones]\nbottom={rect=[0,88,100,12]}\n[[axes]]\nname='seek'\nzone='bottom'\naxis='x'\nfingers=1\nmode='absolute'\nstep_pct=1.0\nlabel='Seek'\noverlay=true\ncommand='x'\n",
    )
    .unwrap();
    let mut hud = Hud::new(cfg.hud.clone()).expect("create HUD window");
    let win = hud.window_id();
    let conn = connect();
    // Use a separate querying connection; wait briefly for the window to exist.
    std::thread::sleep(std::time::Duration::from_millis(50));
    let geom = conn.get_geometry(win).unwrap().reply().unwrap();
    assert_eq!(
        (geom.width, geom.height),
        (1920, 320),
        "HUD strip geometry on 1920x1080 Xvfb"
    );
    assert_eq!(map_state(&conn, win), MapState::UNMAPPED);
    assert!(
        input_shape_empty(&conn, win),
        "HUD input shape must be click-through"
    );

    // Hidden sync must not map the window.
    hud.sync().unwrap();
    assert!(!hud.window_mapped());
    assert_eq!(map_state(&conn, win), MapState::UNMAPPED);

    // Dock popup: maps, paints non-transparent pixels in top-centre bar, selection changes pixels.
    hud.apply_outputs(&[Output::DockOpened { dock: 0, item: 0 }], &cfg);
    hud.sync().unwrap();
    assert!(hud.window_mapped());
    assert_eq!(map_state(&conn, win), MapState::VIEWABLE);
    assert!(input_shape_empty(&conn, win));
    std::thread::sleep(std::time::Duration::from_millis(80));
    let bar0 = image(&conn, win, 744, 16, 432, 44);
    let n0 = nonzero(&bar0);
    assert!(
        n0 > 1000,
        "dock should paint a visible bar, nonzero pixels={n0}"
    );
    // Top-left area is transparent when only the dock is shown.
    let corner = image(&conn, win, 40, 100, 120, 80);
    assert_eq!(
        nonzero(&corner),
        0,
        "transparent HUD background must stay zero"
    );
    hud.apply_outputs(&[Output::DockSelectionChanged { dock: 0, item: 2 }], &cfg);
    hud.sync().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(80));
    let bar2 = image(&conn, win, 744, 16, 432, 44);
    assert_ne!(bar0, bar2, "selection highlight should repaint the dock");
    hud.apply_outputs(
        &[Output::DockClosed {
            dock: 0,
            committed: true,
        }],
        &cfg,
    );
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, win), MapState::UNMAPPED);
    assert!(!hud.window_mapped());

    // Axis popup (overlay=true) shares the top-centre slot.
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
    assert_eq!(map_state(&conn, win), MapState::VIEWABLE);
    std::thread::sleep(std::time::Duration::from_millis(80));
    let bar25 = image(&conn, win, 754, 16, 412, 44);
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
    let bar80 = image(&conn, win, 754, 16, 412, 44);
    assert_ne!(bar25, bar80, "axis fill/label should change with value");
    hud.apply_outputs(&[Output::AxisClosed { axis: 0 }], &axis_cfg);
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, win), MapState::UNMAPPED);

    // Pad map shows top-right only and keeps the rest transparent.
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
    assert_eq!(map_state(&conn, win), MapState::VIEWABLE);
    std::thread::sleep(std::time::Duration::from_millis(80));
    let map_img = image(&conn, win, 1664, 20, 236, 208);
    assert!(
        nonzero(&map_img) > 1000,
        "pad map should paint top-right card"
    );
    let left = image(&conn, win, 100, 100, 200, 100);
    assert_eq!(nonzero(&left), 0, "pad map must not paint elsewhere");
    hud.set_pad_map(None);
    hud.apply_outputs(
        &[Output::DockClosed {
            dock: 0,
            committed: false,
        }],
        &cfg,
    );
    hud.sync().unwrap();
    assert_eq!(map_state(&conn, win), MapState::UNMAPPED);
    drop(hud);
}
