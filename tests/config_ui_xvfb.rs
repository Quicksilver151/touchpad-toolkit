//! Private-Xvfb settings-window smoke test. Run via tests/config-ui-xvfb.sh.

use std::fs;
use std::time::Duration;

use touchpad_toolkit::config::Config;
use touchpad_toolkit::config_ui::ConfigUi;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, MapState};
use x11rb::rust_connection::RustConnection;

#[test]
#[ignore = "requires private Xvfb + software GL opt-in; run tests/config-ui-xvfb.sh"]
fn settings_window_opens_paints_and_closes() {
    let dir = std::env::temp_dir().join(format!("tpt-ui-xvfb-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    let cfg = Config::parse(Config::template()).unwrap();
    fs::write(&path, cfg.to_toml_string().unwrap()).unwrap();
    let mut ui = ConfigUi::open(&path, &cfg).expect("open settings window");
    let win = ui.window_id();
    let actions = ui.tick();
    assert!(actions.is_empty());
    std::thread::sleep(Duration::from_millis(120));
    let (conn, _) = RustConnection::connect(None).unwrap();
    let geom = conn.get_geometry(win).unwrap().reply().unwrap();
    assert_eq!(
        (geom.width, geom.height),
        (820, 640),
        "default settings window size"
    );
    let attrs = conn.get_window_attributes(win).unwrap().reply().unwrap();
    assert_eq!(attrs.map_state, MapState::VIEWABLE);
    let title = conn
        .get_property(
            false,
            win,
            x11rb::protocol::xproto::AtomEnum::WM_NAME,
            x11rb::protocol::xproto::AtomEnum::STRING,
            0,
            64,
        )
        .unwrap()
        .reply()
        .unwrap()
        .value;
    assert_eq!(String::from_utf8_lossy(&title), "Touchpad Toolkit Settings");
    // Rendered UI has non-uniform pixels (dark background + text/widgets).
    let img = conn
        .get_image(ImageFormat::Z_PIXMAP, win, 0, 0, 820, 640, u32::MAX)
        .unwrap()
        .reply()
        .unwrap()
        .data;
    let distinct: std::collections::HashSet<&[u8]> = img
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p.as_slice())
        .collect();
    assert!(
        distinct.len() > 8,
        "settings window should render UI widgets, distinct colors={}",
        distinct.len()
    );
    // Pump a few frames (input would wake tick); still alive and no actions.
    assert!(ui.tick().is_empty());
    drop(ui);
    // Window must be gone after drop.
    std::thread::sleep(Duration::from_millis(60));
    assert!(
        conn.get_window_attributes(win).is_err()
            || conn.get_window_attributes(win).unwrap().reply().is_err()
    );
    fs::remove_dir_all(&dir).unwrap();
}
