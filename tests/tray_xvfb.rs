//! Private-Xvfb XEmbed tray / popup menu checks. Run via tests/tray-xvfb.sh.

use std::process::Command;
use std::time::{Duration, Instant};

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
