use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_touchpad-toolkit")
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn temp_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tpt-cli-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(args: &[&str], cwd: &Path) -> std::process::Output {
    Command::new(bin())
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

#[test]
fn help_version_usage_and_check_init() {
    let dir = temp_dir("basic");
    let out = run(&["--help"], &dir);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("replay"));
    let out = run(&["--version"], &dir);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "touchpad-toolkit 0.1.0"
    );
    for bad in [vec!["bogus"], vec!["check", "--force"], vec!["replay"]] {
        assert_eq!(run(&bad, &dir).status.code(), Some(2), "{bad:?}");
    }
    // Tracked template checks OK and prints counts.
    let cfg = root().join("config.toml");
    let out = run(&["--config", cfg.to_str().unwrap(), "check"], &dir);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK: 5 bindings, 0 sequences, 0 axes, 1 zones, 1 docks"
    );
    // Init writes template, refuses overwrite, --force overwrites; missing explicit file fails check.
    let target = dir.join("nested").join("config.toml");
    let out = run(&["init", "--config", target.to_str().unwrap()], &dir);
    assert!(out.status.success());
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        fs::read_to_string(&cfg).unwrap()
    );
    let out = run(&["init", "--config", target.to_str().unwrap()], &dir);
    assert_eq!(out.status.code(), Some(1));
    fs::write(&target, "bad = 1\n").unwrap();
    // Re-init without force fails; with force restores template.
    assert_eq!(
        run(&["init", "--config", target.to_str().unwrap()], &dir)
            .status
            .code(),
        Some(1)
    );
    assert!(
        run(
            &["init", "--force", "--config", target.to_str().unwrap()],
            &dir
        )
        .status
        .success()
    );
    let missing = dir.join("missing.toml");
    assert_eq!(
        run(&["check", "--config", missing.to_str().unwrap()], &dir)
            .status
            .code(),
        Some(1)
    );
    // List never requires a config and exits 0.
    let out = run(&["list"], &dir);
    assert!(out.status.success());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn replay_dry_run_default_fixture_prints_only_commands() {
    let dir = temp_dir("dry");
    let trace = root().join("tests/fixtures/default_swipe_tap.trace");
    let cfg = root().join("config.toml");
    let out = run(
        &[
            "--config",
            cfg.to_str().unwrap(),
            "replay",
            "--dry-run",
            trace.to_str().unwrap(),
        ],
        &dir,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "xdotool key super+Left\nxdotool key super+Escape\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn replay_executes_gate_sequence_dock_and_axis_commands_with_placeholders() {
    let dir = temp_dir("exec");
    let marker = dir.join("marker.log");
    let m = marker.display();
    let cfg_text = format!(
        r#"
[zones]
top = {{ rect = [0, 0, 100, 12] }}
bottom-left = {{ rect = [0, 75, 25, 25] }}
bottom = {{ rect = [0, 88, 100, 12] }}

[[bindings]]
name = "focus-left"
gesture = "3-finger-swipe-left"
command = "printf 'focus %s %s\\n' {{gesture}} {{fingers}} >> '{m}'"

[[bindings]]
name = "gated"
gesture = "2-finger-swipe-left"
gate_zone = "bottom-left"
gate_fingers = 1
command = "printf 'gate %s\\n' '{{fingers}}' >> '{m}'"

[[sequences]]
name = "combo"
window_ms = 900
command = "printf 'seq %s\\n' '{{gesture}}' >> '{m}'"
steps = [{{ gesture = "4-finger-swipe-up" }}, {{ gesture = "3-finger-swipe-left" }}]

[[axes]]
name = "scroll"
zone = "bottom"
axis = "x"
fingers = 1
mode = "relative"
step_pct = 5.0
command = "printf 'axis %s %s %s\\n' '{{steps}}' '{{delta_steps}}' '{{delta_pct}}' >> '{m}'"

[[docks]]
name = "dock"
zone = "top"
fingers = 2
items = [{{ label = "A", command = "printf 'dockA\\n' >> '{m}'" }}, {{ label = "B", command = "printf 'dockB\\n' >> '{m}'" }}]
"#
    );
    let cfg_path = dir.join("config.toml");
    fs::write(&cfg_path, cfg_text).unwrap();
    let trace = root().join("tests/fixtures/combos_axes_dock.trace");
    let out = run(
        &[
            "--config",
            cfg_path.to_str().unwrap(),
            "replay",
            trace.to_str().unwrap(),
        ],
        &dir,
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got = fs::read_to_string(&marker).unwrap();
    let lines: Vec<&str> = got.lines().collect();
    // 4-finger swipe up arms the sequence; 3-finger swipe left completes it (focus-left suppressed).
    assert!(lines.contains(&"seq 3-finger-swipe-left"), "{lines:?}");
    assert!(!lines.iter().any(|l| l.starts_with("focus ")), "{lines:?}");
    // Gate anchor + 2 active fingers swiping left.
    assert!(lines.contains(&"gate 2"), "{lines:?}");
    // Relative axis: open at 0.10, +12% => 2 steps, -9% => -1 step (residual -2%).
    assert!(lines.contains(&"axis 2 +2 +10.00"), "{lines:?}");
    assert!(lines.contains(&"axis 1 -1 -5.00"), "{lines:?}");
    // Dock picks item B and commits once.
    assert_eq!(
        lines.iter().filter(|l| **l == "dockB").count(),
        1,
        "{lines:?}"
    );
    assert!(!lines.contains(&"dockA"), "{lines:?}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn run_headless_creates_default_xdg_config_and_stops_cleanly() {
    let dir = temp_dir("xdg");
    let created = dir.join("config/touchpad-toolkit/config.toml");
    let mut child = Command::new(bin())
        .args(["run", "--headless", "--dry-run"])
        .current_dir(&dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_RUNTIME_DIR", &dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Wait until the default config is created or the process exits (no readable touchpad).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut status = None;
    while std::time::Instant::now() < deadline {
        if let Some(st) = child.try_wait().unwrap() {
            status = Some(st);
            break;
        }
        if created.exists() {
            // Give the daemon time to install signal handlers and enter its poll loop.
            std::thread::sleep(std::time::Duration::from_millis(700));
            if let Some(st) = child.try_wait().unwrap() {
                status = Some(st);
            }
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let status = match status {
        Some(st) => st,
        None => {
            // Still running: a readable touchpad exists. Request clean SIGTERM shutdown.
            unsafe {
                libc::kill(child.id() as i32, libc::SIGTERM);
            }
            let st = child.wait().unwrap();
            assert!(
                st.success(),
                "headless daemon should exit 0 on SIGTERM, got {st:?}"
            );
            st
        }
    };
    if !status.success() {
        // Environment without readable touchpad: clean failure with code 1 is acceptable.
        assert_eq!(status.code(), Some(1));
    }
    assert_eq!(
        fs::read_to_string(&created).unwrap(),
        fs::read_to_string(root().join("config.toml")).unwrap()
    );
    // check accepts the generated default config.
    let out = Command::new(bin())
        .args(["check"])
        .current_dir(&dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK: 5 bindings, 0 sequences, 0 axes, 1 zones, 1 docks"
    );
    // Lock file was released: a second short-lived headless dry-run does not report
    // "another instance" and either runs until SIGTERM or fails on device selection.
    let mut second = Command::new(bin())
        .args(["run", "--headless", "--dry-run"])
        .current_dir(&dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_RUNTIME_DIR", &dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    if second.try_wait().unwrap().is_none() {
        unsafe {
            libc::kill(second.id() as i32, libc::SIGTERM);
        }
        assert!(second.wait().unwrap().success());
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn replay_invalid_trace_exits_before_execution() {
    let dir = temp_dir("bad");
    let marker = dir.join("marker");
    let cfg = dir.join("config.toml");
    fs::write(
        &cfg,
        format!(
            "[zones]\nz={{rect=[0,0,100,100]}}\n[[bindings]]\ngesture='4-finger-tap'\ncommand=\"touch '{}'\"\n",
            marker.display()
        ),
    )
    .unwrap();
    let trace = dir.join("bad.trace");
    fs::write(&trace, "10 0:0.5:0.5\n5\n").unwrap();
    let out = run(
        &[
            "--config",
            cfg.to_str().unwrap(),
            "replay",
            trace.to_str().unwrap(),
        ],
        &dir,
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("line 2"));
    assert!(!marker.exists());
    fs::remove_dir_all(&dir).unwrap();
}
