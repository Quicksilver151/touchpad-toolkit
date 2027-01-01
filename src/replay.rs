//! Headless trace replay using the pure engine and real action executor.

use std::path::Path;

use crate::actions::{Executor, commands_for_output};
use crate::config::Config;
use crate::engine::{Engine, Output};
use crate::trace::parse_trace;

#[derive(Debug, Clone, Copy)]
pub struct ReplayOptions {
    pub dry_run: bool,
    pub verbose: bool,
}

/// Replay a trace through one engine (using the configured fallback pad dimensions) and
/// execute/print every triggered command. Waits for spawned commands before returning so
/// side effects are complete and deterministic.
pub fn run_replay(
    config: &Config,
    config_dir: &Path,
    trace_text: &str,
    opts: ReplayOptions,
) -> Result<(), String> {
    let frames = parse_trace(trace_text)?;
    let mut engine = Engine::new(
        config.clone(),
        config.device.width_mm,
        config.device.height_mm,
    );
    let mut executor = Executor::new(config_dir, opts.dry_run, opts.verbose);
    for frame in &frames {
        let outputs = engine.on_frame(frame.t_ms, &frame.contacts);
        dispatch_outputs(config, &mut executor, outputs, opts.verbose);
    }
    // Emit any pending control opening whose deadline falls before/at the final timestamp.
    if let Some(last) = frames.last() {
        let outputs = engine.advance(last.t_ms);
        dispatch_outputs(config, &mut executor, outputs, opts.verbose);
    }
    executor.wait_all();
    Ok(())
}

fn dispatch_outputs(config: &Config, executor: &mut Executor, outputs: Vec<Output>, verbose: bool) {
    for out in &outputs {
        if verbose {
            match out {
                Output::DockOpened { dock, item } => eprintln!(
                    "replay: dock {} opened at item {}",
                    config.docks[*dock].name, item
                ),
                Output::DockSelectionChanged { dock, item } => eprintln!(
                    "replay: dock {} selection {}",
                    config.docks[*dock].name, item
                ),
                Output::DockCommitted { dock, item } => eprintln!(
                    "replay: dock {} committed item {} ({})",
                    config.docks[*dock].name, item, config.docks[*dock].items[*item].label
                ),
                Output::DockClosed { dock, committed } => eprintln!(
                    "replay: dock {} closed (committed={})",
                    config.docks[*dock].name, committed
                ),
                Output::AxisOpened {
                    axis, value_pct, ..
                } => eprintln!(
                    "replay: axis {} opened at {:.2}%",
                    config.axes[*axis].name, value_pct
                ),
                Output::AxisChanged { axis, update } => eprintln!(
                    "replay: axis {} update value={:.2}% steps={} delta_steps={} delta={:.2}%",
                    config.axes[*axis].name,
                    update.value_pct,
                    update.steps,
                    update.delta_steps,
                    update.delta_pct
                ),
                Output::AxisClosed { axis, committed } => eprintln!(
                    "replay: axis {} closed (committed={})",
                    config.axes[*axis].name, committed
                ),
                Output::AxisLeft { axis, undo } => eprintln!(
                    "replay: axis {} left zone (undo={})",
                    config.axes[*axis].name, undo
                ),
                Output::BindingFired { binding, .. } => {
                    eprintln!("replay: binding {} fired", config.bindings[*binding].name)
                }
                Output::SequenceFired { sequence, .. } => eprintln!(
                    "replay: sequence {} fired",
                    config.sequences[*sequence].name
                ),
            }
        }
        for cmd in commands_for_output(out, config) {
            if let Err(e) = executor.dispatch(&cmd) {
                eprintln!("touchpad-toolkit: cannot spawn command: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tpt-replay-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_trace_dry_run_and_execution_emit_commands() {
        let cfg = Config::parse(Config::template()).unwrap();
        let dir = temp_dir();
        // Replace default xdotool commands with marker scripts for execution.
        let mut cfg_exec = cfg.clone();
        for b in &mut cfg_exec.bindings {
            b.command = format!("printf '%s\\n' {:?} >> marker.txt", b.name);
        }
        cfg_exec.docks[0].items[0].command = "printf 'dock-close\\n' >> marker.txt".into();
        // 3-finger swipe left (outside top-edge), then 4-finger tap.
        let trace = "\
0   0:0.80:0.50 1:0.70:0.50 2:0.60:0.50
100 0:0.55:0.50 1:0.45:0.50 2:0.35:0.50
110
200 0:0.40:0.50 1:0.50:0.50 2:0.60:0.50 3:0.70:0.50
260
";
        run_replay(
            &cfg,
            &dir,
            trace,
            ReplayOptions {
                dry_run: true,
                verbose: false,
            },
        )
        .unwrap();
        // Dry-run prints to stdout: checked via CLI integration; here execution mode with fake scripts.
        let trace2 = "\
0   0:0.80:0.50 1:0.70:0.50 2:0.60:0.50
100 0:0.55:0.50 1:0.45:0.50 2:0.35:0.50
110
200 0:0.40:0.50 1:0.50:0.50 2:0.60:0.50 3:0.70:0.50
260
";
        run_replay(
            &cfg_exec,
            &dir,
            trace2,
            ReplayOptions {
                dry_run: false,
                verbose: false,
            },
        )
        .unwrap();
        let marker = std::fs::read_to_string(dir.join("marker.txt")).unwrap();
        let mut lines: Vec<&str> = marker.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines, vec!["focus-left", "toggle-floating"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dock_trace_commits_once_and_invalid_trace_errors() {
        let mut cfg = Config::parse(Config::template()).unwrap();
        cfg.docks[0].items[1].command = "printf 'dock-next\\n' >> marker.txt".into();
        let dir = temp_dir();
        let trace = "\
0   0:0.10:0.05 1:0.50:0.05 2:0.90:0.05
50  0:0.40:0.05 1:0.50:0.05 2:0.60:0.05
100 0:0.55:0.05 1:0.65:0.05 2:0.75:0.05
160
";
        run_replay(
            &cfg,
            &dir,
            trace,
            ReplayOptions {
                dry_run: false,
                verbose: false,
            },
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("marker.txt")).unwrap(),
            "dock-next\n"
        );
        assert!(
            run_replay(
                &cfg,
                &dir,
                "10 0:0.5:0.5\n0\n",
                ReplayOptions {
                    dry_run: true,
                    verbose: false
                }
            )
            .is_err()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
