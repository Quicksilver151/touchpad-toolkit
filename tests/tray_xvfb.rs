//! Private-Xvfb XEmbed tray / popup menu checks. Run via tests/tray-xvfb.sh.

use std::process::Command;
use std::time::{Duration, Instant};

use touchpad_toolkit::config::Config;
use touchpad_toolkit::hud::{Hud, PadMapData};
use touchpad_toolkit::tray::{Tray, TrayAction};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, WindowClass};
use x11rb::wrapper::ConnectionExt as _;

fn wait_action(tray: &mut Tray, want: TrayAction) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(a) = tray.poll_action() {
            assert_eq!(a, want, "unexpected tray action");
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for tray action {want:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn open_menu(tray: &mut Tray) {
    click(16, 16);
    std::thread::sleep(Duration::from_millis(60));
    // Process the icon ButtonPress so the popup maps (no action yet).
    assert_eq!(tray.poll_action(), None);
    std::thread::sleep(Duration::from_millis(60));
}

fn click(x: u32, y: u32) {
    let status = Command::new("xdotool")
        .args([
            "mousemove",
            "--sync",
            &x.to_string(),
            &y.to_string(),
            "click",
            "1",
        ])
        .status()
        .expect("run xdotool");
    assert!(status.success());
}

#[test]
#[ignore = "requires private Xvfb + fake XEmbed tray owner; run tests/tray-xvfb.sh"]
fn tray_docks_and_menu_actions_work() {
    let mut tray = Tray::new().expect("create tray");
    // Fake tray owner is already running at root (0,0); icon docks at (4,4) size 24x24.
    std::thread::sleep(Duration::from_millis(300));

    // Geometry: icon center (16,16); menu origin (0, 26).
    // Row centers (root): Configure 47, Pause/Resume 77, Reload 107, Pad map 137, Quit 175.
    tray.set_state(false, false);
    open_menu(&mut tray);
    // A newly opened normal window must not cover the open tray menu: map a fresh
    // window on top, let the tray process root SubstructureNotify, and verify the
    // menu is re-raised above it in the root stacking order (bottom-to-top).
    let (conn, _) = x11rb::rust_connection::RustConnection::connect(None).unwrap();
    let screen = conn.setup().roots[0].clone();
    let root = screen.root;
    let children = conn.query_tree(root).unwrap().reply().unwrap().children;
    let menu_win = children
        .iter()
        .copied()
        .find(|w| {
            conn.get_geometry(*w)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some_and(|g| g.width == 220 && g.height == 170)
        })
        .expect("visible tray menu window in root tree");
    let overlay = conn.generate_id().unwrap();
    conn.create_window(
        screen.root_depth,
        overlay,
        root,
        0,
        26,
        300,
        300,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new().background_pixel(0x203040),
    )
    .unwrap()
    .check()
    .unwrap();
    conn.map_window(overlay).unwrap();
    conn.sync().unwrap();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(tray.poll_action(), None);
    assert_eq!(tray.poll_action(), None);
    let children = conn.query_tree(root).unwrap().reply().unwrap().children;
    let menu_idx = children.iter().position(|w| *w == menu_win).unwrap();
    let overlay_idx = children
        .iter()
        .position(|w| *w == overlay)
        .expect("overlay window in root tree");
    assert!(
        menu_idx > overlay_idx,
        "tray menu must stay above newly opened windows (menu {menu_idx}, overlay {overlay_idx}, order {children:?})"
    );
    conn.destroy_window(overlay).unwrap();
    conn.sync().unwrap();
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(tray.poll_action(), None);
    click(60, 47);
    wait_action(&mut tray, TrayAction::Configure);

    open_menu(&mut tray);
    click(60, 77);
    wait_action(&mut tray, TrayAction::TogglePause);

    tray.set_state(true, false);
    open_menu(&mut tray);
    click(60, 77);
    wait_action(&mut tray, TrayAction::TogglePause);

    tray.set_state(false, false);
    open_menu(&mut tray);
    click(60, 137);
    wait_action(&mut tray, TrayAction::TogglePadMap);

    open_menu(&mut tray);
    click(60, 107);
    wait_action(&mut tray, TrayAction::ReloadConfig);

    open_menu(&mut tray);
    click(60, 175);
    wait_action(&mut tray, TrayAction::Quit);
    drop(tray);
}

#[test]
#[ignore = "requires private Xvfb + fake XEmbed tray owner; run tests/tray-xvfb.sh"]
fn tray_menu_stays_above_overlapping_pad_map_without_z_fight() {
    let mut tray = Tray::new().expect("create tray");
    std::thread::sleep(Duration::from_millis(300));
    let cfg = Config::parse(Config::template()).unwrap();
    let mut theme = cfg.hud.clone();
    theme.pad_map_x = 0.0;
    theme.pad_map_y = 0.0;
    let mut hud = Hud::new(theme).expect("create HUD");
    hud.set_pad_map(Some(PadMapData {
        device: "Test Pad".into(),
        width_mm: 100.0,
        height_mm: 70.0,
        zones: std::collections::BTreeMap::new(),
        contacts: vec![],
        paused: false,
    }));
    hud.process_events();
    hud.sync().expect("show pad map");
    let map_win = hud.map_window_id();
    // Pad map sits at (20,20); opening the tray menu near the icon puts it at (0,26)
    // overlapping the pad map.
    open_menu(&mut tray);
    let (conn, _) = x11rb::rust_connection::RustConnection::connect(None).unwrap();
    let screen = conn.setup().roots[0].clone();
    let root = screen.root;
    let children = conn.query_tree(root).unwrap().reply().unwrap().children;
    let menu_win = children
        .iter()
        .copied()
        .find(|w| {
            *w != map_win
                && conn
                    .get_geometry(*w)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .is_some_and(|g| g.width == 220 && g.height == 170)
        })
        .expect("visible tray menu window");
    // Pump both connections as the daemon loop does: raising the menu must not make
    // the HUD jump back above it.
    for _ in 0..5 {
        hud.process_events();
        hud.sync().unwrap();
        assert_eq!(tray.poll_action(), None);
        std::thread::sleep(Duration::from_millis(20));
    }
    let children = conn.query_tree(root).unwrap().reply().unwrap().children;
    let pos = |w| children.iter().position(|c| *c == w).unwrap();
    assert!(
        pos(menu_win) > pos(map_win),
        "tray menu must be above overlapping pad map (children {children:?})"
    );
    // Map a fresh normal window on top; priority must settle at menu > HUD > normal.
    let overlay = conn.generate_id().unwrap();
    conn.create_window(
        screen.root_depth,
        overlay,
        root,
        0,
        30,
        300,
        300,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new().background_pixel(0x203040),
    )
    .unwrap()
    .check()
    .unwrap();
    conn.map_window(overlay).unwrap();
    conn.sync().unwrap();
    std::thread::sleep(Duration::from_millis(60));
    for _ in 0..8 {
        hud.process_events();
        hud.sync().unwrap();
        assert_eq!(tray.poll_action(), None);
        std::thread::sleep(Duration::from_millis(25));
    }
    let children = conn.query_tree(root).unwrap().reply().unwrap().children;
    let pos = |w| children.iter().position(|c| *c == w).unwrap();
    assert!(
        pos(menu_win) > pos(map_win) && pos(map_win) > pos(overlay),
        "expected stacking menu > HUD pad map > normal window, got order {children:?}"
    );
    conn.destroy_window(overlay).unwrap();
    conn.sync().unwrap();
    // Menu still receives clicks through the stack.
    click(60, 47);
    wait_action(&mut tray, TrayAction::Configure);
    drop(hud);
    drop(tray);
}
