//! Private-Xvfb settings-window smoke test. Run via tests/config-ui-xvfb.sh.

use std::fs;
use std::time::Duration;

use touchpad_toolkit::config::Config;
use touchpad_toolkit::config_ui::ConfigUi;
use touchpad_toolkit::hud::{Hud, PadMapData};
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
    // Real WMs (notably Qtile) parse WM_NORMAL_HINTS by indexing into a full
    // 18-entry CARD32 size-hints property; a truncated property makes the window
    // unmanageable (it never appears). Assert the property shape and values.
    let hints = conn
        .get_property(
            false,
            win,
            x11rb::protocol::xproto::AtomEnum::WM_NORMAL_HINTS,
            x11rb::protocol::xproto::AtomEnum::WM_SIZE_HINTS,
            0,
            32,
        )
        .unwrap()
        .reply()
        .unwrap();
    let hint_values: Vec<u32> = hints.value32().unwrap().collect();
    assert_eq!(hint_values.len(), 18, "WM_NORMAL_HINTS must be 18 CARD32");
    assert_eq!(hint_values[0] & 16, 16, "PMinSize flag must be set");
    assert_eq!(
        (hint_values[5], hint_values[6]),
        (800, 520),
        "min width/height"
    );
    let net_pid = conn
        .intern_atom(false, b"_NET_WM_PID")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let pid = conn
        .get_property(
            false,
            win,
            net_pid,
            x11rb::protocol::xproto::AtomEnum::CARDINAL,
            0,
            1,
        )
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(
        pid.value32().and_then(|mut v| v.next()),
        Some(std::process::id()),
        "_NET_WM_PID should identify the owning process"
    );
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

#[test]
#[ignore = "requires private Xvfb + software GL opt-in; run tests/config-ui-xvfb.sh"]
fn settings_window_stays_painted_after_hud_context_teardown() {
    let dir = std::env::temp_dir().join(format!("tpt-ui-apply-xvfb-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    let cfg = Config::parse(Config::template()).unwrap();
    fs::write(&path, cfg.to_toml_string().unwrap()).unwrap();
    // Bring up the HUD with the pad map visible so it owns a live EGL/GL context and
    // resources, then open the settings window (a second EGL context on the same display).
    let mut hud = Hud::new(cfg.hud.clone()).expect("create HUD");
    hud.set_pad_map(Some(PadMapData {
        device: "Test Pad".into(),
        width_mm: 100.0,
        height_mm: 70.0,
        zones: std::collections::BTreeMap::new(),
        contacts: vec![(0.5, 0.5)],
        paused: false,
    }));
    hud.process_events();
    hud.sync().expect("paint pad map");
    let mut ui = ConfigUi::open(&path, &cfg).expect("open settings window");
    let win = ui.window_id();
    let _ = ui.tick();
    std::thread::sleep(Duration::from_millis(80));
    let (conn, _) = RustConnection::connect(None).unwrap();
    let before = conn
        .get_image(ImageFormat::Z_PIXMAP, win, 0, 0, 820, 640, u32::MAX)
        .unwrap()
        .reply()
        .unwrap()
        .data;
    // Drop the HUD (what Save & Apply does when replacing the config/HUD) while the
    // settings window is alive and its context is live. Its GL resources must survive.
    drop(hud);
    // Click Engine in the sidebar (window is at 80,80; nav-engine center = 172,270 root).
    let xdo = |args: &[&str]| {
        let status = std::process::Command::new("xdotool")
            .args(args)
            .status()
            .expect("run xdotool");
        assert!(status.success(), "xdotool {args:?} failed: {status}");
    };
    xdo(&["mousemove", "--sync", "172", "270"]);
    let _ = ui.tick();
    std::thread::sleep(Duration::from_millis(30));
    xdo(&["mousedown", "1"]);
    let _ = ui.tick();
    std::thread::sleep(Duration::from_millis(30));
    xdo(&["mouseup", "1"]);
    let _ = ui.tick();
    std::thread::sleep(Duration::from_millis(100));
    let _ = ui.tick();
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
        "settings window must still paint widgets after HUD teardown, distinct colors={}",
        distinct.len()
    );
    // The central content pane (x >= 200, y < 556) must actually switch from Device
    // to Engine, not just show a sidebar hover highlight or retain the old frame.
    let central_changed = img
        .as_chunks::<4>()
        .0
        .iter()
        .zip(before.as_chunks::<4>().0.iter())
        .enumerate()
        .any(|(i, (after_px, before_px))| {
            let x = i % 820;
            let y = i / 820;
            x >= 200 && y < 556 && after_px != before_px
        });
    assert!(
        central_changed,
        "clicking Engine must repaint the central content after HUD teardown"
    );
    drop(ui);
    fs::remove_dir_all(&dir).unwrap();
}
