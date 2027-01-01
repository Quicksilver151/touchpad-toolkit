//! Shell command rendering (placeholders) and asynchronous command execution.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::config::Config;
use crate::engine::{AxisUpdate, FiredContext, Output};

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Single-pass substitution over the original template. Unknown placeholders stay literal.
fn substitute(template: &str, tokens: &[(&str, String)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            let name = &after[..close];
            if let Some((_, value)) = tokens.iter().find(|(key, _)| *key == name) {
                out.push_str(&shell_quote(value));
                rest = &after[close + 1..];
                continue;
            }
        }
        out.push('{');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn signed_int(value: i64) -> String {
    if value > 0 {
        format!("+{value}")
    } else {
        value.to_string()
    }
}

fn signed_2dp(value: f64) -> String {
    if value > 0.0 {
        format!("+{value:.2}")
    } else {
        format!("{value:.2}")
    }
}

/// Render a binding/sequence command with gesture placeholders.
pub fn render_gesture_command(template: &str, context: &FiredContext) -> String {
    let tokens = [
        ("gesture", context.gesture.to_string()),
        ("fingers", context.fingers.to_string()),
        (
            "zone",
            context.zone.clone().unwrap_or_else(|| "any".to_string()),
        ),
        (
            "end_zone",
            context
                .end_zone
                .clone()
                .unwrap_or_else(|| "any".to_string()),
        ),
        ("dx_mm", format!("{:.1}", context.dx_mm)),
        ("dy_mm", format!("{:.1}", context.dy_mm)),
        ("duration_ms", context.duration_ms.to_string()),
    ];
    substitute(template, &tokens)
}

/// Render an axis command with axis placeholders.
pub fn render_axis_command(
    template: &str,
    axis_name: &str,
    zone_name: &str,
    update: &AxisUpdate,
) -> String {
    let tokens = [
        ("axis", axis_name.to_string()),
        ("zone", zone_name.to_string()),
        ("value", format!("{:.4}", update.value)),
        ("value_pct", format!("{:.2}", update.value_pct)),
        ("steps", update.steps.to_string()),
        ("delta_steps", signed_int(update.delta_steps)),
        ("delta_pct", signed_2dp(update.delta_pct)),
    ];
    substitute(template, &tokens)
}

/// Rendered commands triggered by one engine output (zero or one in the MVP).
pub fn commands_for_output(output: &Output, config: &Config) -> Vec<String> {
    match output {
        Output::BindingFired { binding, context } => {
            let Some(b) = config.bindings.get(*binding) else {
                return Vec::new();
            };
            vec![render_gesture_command(&b.command, context)]
        }
        Output::SequenceFired { sequence, context } => {
            let Some(s) = config.sequences.get(*sequence) else {
                return Vec::new();
            };
            vec![render_gesture_command(&s.command, context)]
        }
        Output::DockCommitted { dock, item } => config
            .docks
            .get(*dock)
            .and_then(|d| d.items.get(*item))
            .map(|i| vec![i.command.clone()])
            .unwrap_or_default(),
        Output::AxisChanged { axis, update } => {
            let Some(a) = config.axes.get(*axis) else {
                return Vec::new();
            };
            if a.action != crate::config::AxisAction::Command {
                return Vec::new();
            }
            vec![render_axis_command(&a.command, &a.name, &a.zone, update)]
        }
        _ => Vec::new(),
    }
}

/// Spawns commands via `/bin/sh -c`, tracks children, and reaps them.
pub struct Executor {
    cwd: PathBuf,
    dry_run: bool,
    verbose: bool,
    children: Vec<Child>,
}

impl Executor {
    pub fn new(cwd: impl AsRef<Path>, dry_run: bool, verbose: bool) -> Self {
        Self {
            cwd: cwd.as_ref().to_path_buf(),
            dry_run,
            verbose,
            children: Vec::new(),
        }
    }

    pub fn dispatch(&mut self, rendered: &str) -> io::Result<()> {
        if self.dry_run {
            println!("{rendered}");
            return Ok(());
        }
        if self.verbose {
            eprintln!("touchpad-toolkit: dispatch: {rendered}");
        }
        let child = Command::new("/bin/sh")
            .arg("-c")
            .arg(rendered)
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()?;
        self.children.push(child);
        Ok(())
    }

    /// Reap exited children without blocking; returns how many were reaped.
    pub fn reap_ready(&mut self) -> usize {
        let mut reaped = 0;
        let mut remaining = Vec::new();
        for mut child in self.children.drain(..) {
            match child.try_wait() {
                Ok(Some(status)) => {
                    reaped += 1;
                    if self.verbose {
                        eprintln!("touchpad-toolkit: child {} exited: {status}", child.id());
                    }
                }
                Ok(None) => remaining.push(child),
                Err(e) => {
                    reaped += 1;
                    eprintln!("touchpad-toolkit: child {} wait failed: {e}", child.id());
                }
            }
        }
        self.children = remaining;
        reaped
    }

    pub fn pending_children(&self) -> usize {
        self.children.len()
    }

    /// Wait for all tracked children (used by replay for deterministic side effects).
    pub fn wait_all(&mut self) {
        for mut child in self.children.drain(..) {
            match child.wait() {
                Ok(status) if self.verbose => {
                    eprintln!("touchpad-toolkit: child {} exited: {status}", child.id())
                }
                Err(e) => eprintln!("touchpad-toolkit: child {} wait failed: {e}", child.id()),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::gesture::{Direction, Gesture, GestureKind};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tpt-actions-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ctx() -> FiredContext {
        FiredContext {
            gesture: Gesture {
                fingers: Some(3),
                kind: GestureKind::Swipe(Direction::Left),
            },
            fingers: 3,
            zone: Some("left".into()),
            end_zone: None,
            dx_mm: -31.25,
            dy_mm: 0.0,
            duration_ms: 142,
        }
    }

    #[test]
    fn gesture_placeholders_are_quoted_and_single_pass() {
        let template = r#"echo {gesture} {fingers} {zone} {end_zone} {dx_mm} {dy_mm} {duration_ms} {unknown} {gesture}"#;
        let out = render_gesture_command(template, &ctx());
        assert_eq!(
            out,
            "echo '3-finger-swipe-left' '3' 'left' 'any' '-31.2' '0.0' '142' {unknown} '3-finger-swipe-left'"
        );
        // Values containing quotes/braces are shell-safe and never re-expanded.
        let mut c = ctx();
        c.zone = Some("a'b {fingers}".into());
        let out = render_gesture_command("echo {zone} {fingers}", &c);
        assert_eq!(out, "echo 'a'\\''b {fingers}' '3'");
        // Foreign axis tokens stay literal in gesture commands.
        assert_eq!(
            render_gesture_command("echo {value} {steps}", &ctx()),
            "echo {value} {steps}"
        );
    }

    #[test]
    fn axis_placeholders_format_numbers_and_signs() {
        let update = AxisUpdate {
            value: 0.5625,
            value_pct: 56.25,
            steps: 2,
            delta_steps: 2,
            delta_pct: 10.0,
        };
        let out = render_axis_command(
            "run {axis} {zone} {value} {value_pct} {steps} {delta_steps} {delta_pct} {gesture}",
            "scroll",
            "bottom",
            &update,
        );
        assert_eq!(
            out,
            "run 'scroll' 'bottom' '0.5625' '56.25' '2' '+2' '+10.00' {gesture}"
        );
        let neg = AxisUpdate {
            value: 0.1,
            value_pct: 10.0,
            steps: 1,
            delta_steps: -1,
            delta_pct: -5.0,
        };
        assert_eq!(
            render_axis_command("{steps} {delta_steps} {delta_pct}", "a", "z", &neg),
            "'1' '-1' '-5.00'"
        );
        let zero = AxisUpdate {
            value: 0.0,
            value_pct: 0.0,
            steps: 1,
            delta_steps: 0,
            delta_pct: 0.0,
        };
        assert_eq!(
            render_axis_command(
                "{value} {value_pct} {delta_steps} {delta_pct}",
                "a",
                "z",
                &zero
            ),
            "'0.0000' '0.00' '0' '0.00'"
        );
    }

    #[test]
    fn commands_for_output_maps_each_family() {
        let cfg = Config::parse(
            "\
[zones]
z = { rect = [0,0,100,100] }
[[bindings]]
name='b'
gesture='3-finger-swipe-left'
command='echo {gesture} {fingers}'
[[sequences]]
name='s'
window_ms=500
command='echo seq {gesture}'
steps=[{gesture='4-finger-tap'},{gesture='3-finger-swipe-left'}]
[[axes]]
name='a'
zone='z'
axis='x'
fingers=1
mode='relative'
command='echo axis {steps} {delta_steps}'
[[docks]]
name='d'
zone='z'
fingers=2
items=[{label='L',command='echo dock'}]
",
        )
        .unwrap();
        let c = ctx();
        assert_eq!(
            commands_for_output(
                &Output::BindingFired {
                    binding: 0,
                    context: c.clone()
                },
                &cfg
            ),
            vec!["echo '3-finger-swipe-left' '3'"]
        );
        assert_eq!(
            commands_for_output(
                &Output::SequenceFired {
                    sequence: 0,
                    context: c.clone()
                },
                &cfg
            ),
            vec!["echo seq '3-finger-swipe-left'"]
        );
        assert_eq!(
            commands_for_output(&Output::DockCommitted { dock: 0, item: 0 }, &cfg),
            vec!["echo dock"]
        );
        let u = AxisUpdate {
            value: 0.2,
            value_pct: 20.0,
            steps: 2,
            delta_steps: 2,
            delta_pct: 10.0,
        };
        assert_eq!(
            commands_for_output(&Output::AxisChanged { axis: 0, update: u }, &cfg),
            vec!["echo axis '2' '+2'"]
        );
        assert!(commands_for_output(&Output::DockOpened { dock: 0, item: 0 }, &cfg).is_empty());
    }

    #[test]
    fn dispatch_uses_shell_placeholders_cwd_and_waits() {
        let dir = temp_dir("spawn");
        let script = dir.join("action.sh");
        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$1\" \"$2\" \"$PWD\" > \"$3\"\n",
        )
        .unwrap();
        // Script is invoked through /bin/sh -c via a command string.
        let cmd = format!(
            "/bin/sh '{}' \"a b\" \"c'd\" '{}/out.txt'",
            script.display(),
            dir.display()
        );
        let mut ex = Executor::new(&dir, false, false);
        ex.dispatch(&cmd).unwrap();
        ex.wait_all();
        let out = fs::read_to_string(dir.join("out.txt")).unwrap();
        assert_eq!(out.trim(), format!("a b|c'd|{}", dir.display()));
        // Failure of the shell spawn target is reported, not panicking.
        ex.dispatch("exit 3").unwrap();
        ex.wait_all();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dispatch_is_async_and_reap_ready_collects_children() {
        let dir = temp_dir("reap");
        let mut ex = Executor::new(&dir, false, false);
        ex.dispatch("sleep 0.15; exit 0").unwrap();
        assert_eq!(ex.pending_children(), 1);
        // Returns immediately; child still running.
        let start = Instant::now();
        assert_eq!(ex.reap_ready(), 0);
        assert!(start.elapsed() < Duration::from_millis(100));
        let deadline = Instant::now() + Duration::from_secs(3);
        while ex.pending_children() > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            ex.reap_ready();
        }
        assert_eq!(
            ex.pending_children(),
            0,
            "child should be reaped after exit"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dry_run_never_spawns_and_bad_cwd_fails() {
        let dir = temp_dir("dry");
        let marker = dir.join("marker");
        let mut dry = Executor::new(&dir, true, false);
        dry.dispatch(&format!("touch '{}'", marker.display()))
            .unwrap();
        assert_eq!(dry.pending_children(), 0);
        dry.wait_all();
        assert!(!marker.exists());
        let mut bad = Executor::new(dir.join("missing"), false, false);
        let _err = bad.dispatch("true").unwrap_err();
        fs::remove_dir_all(&dir).unwrap();
    }
}
