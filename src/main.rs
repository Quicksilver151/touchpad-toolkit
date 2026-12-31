//! Hand-parsed CLI for check/init/list/run/replay.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use touchpad_toolkit::config::{
    Config, default_config_path, ensure_default_config, init_config, load_config,
};
use touchpad_toolkit::input::{format_touchpad_line, list_touchpads};
use touchpad_toolkit::replay::{ReplayOptions, run_replay};
use touchpad_toolkit::session::run_daemon;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
Touchpad Toolkit — spatial touchpad gestures, combinations, edge controls, and HUD

USAGE:
    touchpad-toolkit [--config PATH] <COMMAND> [OPTIONS]

COMMANDS:
    run     [--headless] [--show-pad-map] [--dry-run] [--verbose]
                                                  Run the foreground daemon (X11 HUD;
                                                  tray arrives in Phase 4)
    list                                           List readable touchpad candidates
    check                                          Validate the configuration
    init    [--force]                              Write the default configuration
    replay  [--dry-run] [--verbose] TRACE          Replay a synthetic contact trace headlessly

GLOBAL OPTIONS:
    --config PATH    Config file (default: $XDG_CONFIG_HOME/touchpad-toolkit/config.toml)
    -h, --help       Show this help
    -V, --version    Show version
";

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    Check,
    Init {
        force: bool,
    },
    List,
    Run {
        headless: bool,
        dry_run: bool,
        verbose: bool,
        show_pad_map: bool,
    },
    Replay {
        trace: String,
        dry_run: bool,
        verbose: bool,
    },
}

#[derive(Debug, PartialEq)]
struct Parsed {
    command: Command,
    config: Option<PathBuf>,
}

fn usage_error(msg: &str) -> String {
    format!("{msg}\n\nRun 'touchpad-toolkit --help' for usage.")
}

fn parse_args(args: &[String]) -> Result<Parsed, String> {
    if args.is_empty() {
        return Err(usage_error("missing command"));
    }
    let mut config: Option<PathBuf> = None;
    let mut force = false;
    let mut headless = false;
    let mut dry_run = false;
    let mut verbose = false;
    let mut show_pad_map = false;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "-h" || arg == "--help" {
            return Ok(Parsed {
                command: Command::Help,
                config,
            });
        }
        if arg == "-V" || arg == "--version" {
            return Ok(Parsed {
                command: Command::Version,
                config,
            });
        }
        if arg == "--config" {
            let Some(val) = args.get(i + 1) else {
                return Err(usage_error("--config requires a PATH"));
            };
            config = Some(PathBuf::from(val));
            i += 2;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--config=") {
            if val.is_empty() {
                return Err(usage_error("--config requires a PATH"));
            }
            config = Some(PathBuf::from(val));
            i += 1;
            continue;
        }
        match arg.as_str() {
            "--force" => force = true,
            "--headless" => headless = true,
            "--dry-run" => dry_run = true,
            "--verbose" => verbose = true,
            "--show-pad-map" => show_pad_map = true,
            _ if arg.starts_with('-') => {
                return Err(usage_error(&format!("unknown option '{arg}'")));
            }
            _ => positional.push(arg.clone()),
        }
        i += 1;
    }
    if positional.is_empty() {
        return Err(usage_error("missing command"));
    }
    let command = match positional[0].as_str() {
        "check" => Command::Check,
        "init" => Command::Init { force },
        "list" => Command::List,
        "run" => Command::Run {
            headless,
            dry_run,
            verbose,
            show_pad_map,
        },
        "replay" => {
            if positional.len() != 2 {
                return Err(usage_error("replay requires exactly one TRACE file"));
            }
            Command::Replay {
                trace: positional[1].clone(),
                dry_run,
                verbose,
            }
        }
        other => return Err(usage_error(&format!("unknown command '{other}'"))),
    };
    if positional.len() > 1 && !matches!(command, Command::Replay { .. }) {
        return Err(usage_error(&format!(
            "unexpected argument '{}'",
            positional[1]
        )));
    }
    let flag_error = match command {
        Command::Init { .. } => {
            if headless || dry_run || verbose || show_pad_map {
                Some("--headless/--dry-run/--verbose are not valid with init")
            } else {
                None
            }
        }
        Command::Check | Command::List => {
            if force || headless || dry_run || verbose || show_pad_map {
                Some("only --config is valid with this command")
            } else {
                None
            }
        }
        Command::Run { show_pad_map, .. } => {
            if force {
                Some("--force is only valid with init")
            } else if show_pad_map && headless {
                Some("--show-pad-map requires non-headless run")
            } else {
                None
            }
        }
        Command::Replay { .. } => {
            if force || headless || show_pad_map {
                Some("--force/--headless/--show-pad-map are not valid with replay")
            } else {
                None
            }
        }
        Command::Help | Command::Version => None,
    };
    if let Some(msg) = flag_error {
        return Err(usage_error(msg));
    }
    Ok(Parsed { command, config })
}

fn default_path() -> Result<PathBuf, String> {
    default_config_path().map_err(|e| e.to_string())
}

fn load_existing(explicit: Option<PathBuf>) -> Result<(PathBuf, Config), String> {
    let path = match explicit {
        Some(p) => p,
        None => default_path()?,
    };
    let cfg = load_config(&path).map_err(|e| e.to_string())?;
    Ok((path, cfg))
}

fn config_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn run(args: &[String]) -> Result<ExitCode, (String, u8)> {
    let parsed = parse_args(args).map_err(|e| (e, 2))?;
    match parsed.command {
        Command::Help => {
            print!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Command::Version => {
            println!("touchpad-toolkit {VERSION}");
            Ok(ExitCode::SUCCESS)
        }
        Command::Check => {
            let (_, cfg) = load_existing(parsed.config).map_err(|e| (e, 1))?;
            print_summary(&cfg);
            Ok(ExitCode::SUCCESS)
        }
        Command::Init { force } => {
            let path = match parsed.config {
                Some(p) => p,
                None => default_path().map_err(|e| (e, 1))?,
            };
            init_config(&path, force).map_err(|e| (e.to_string(), 1))?;
            println!("wrote default config to {}", path.display());
            Ok(ExitCode::SUCCESS)
        }
        Command::List => {
            let pads = list_touchpads();
            if pads.is_empty() {
                println!(
                    "No readable touchpads found. Check permissions (input group or udev ACL) for /dev/input/event*."
                );
            } else {
                for info in pads {
                    println!("{}", format_touchpad_line(&info));
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Run {
            headless,
            dry_run,
            verbose,
            show_pad_map,
        } => {
            let (path, cfg) = match parsed.config {
                Some(p) => {
                    let cfg = load_config(&p).map_err(|e| (e.to_string(), 1))?;
                    (p, cfg)
                }
                None => {
                    let p = default_path().map_err(|e| (e, 1))?;
                    ensure_default_config(&p).map_err(|e| (e.to_string(), 1))?;
                    let cfg = load_config(&p).map_err(|e| (e.to_string(), 1))?;
                    (p, cfg)
                }
            };
            run_daemon(&path, &cfg, dry_run, verbose, headless, show_pad_map)
                .map_err(|e| (e, 1))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Replay {
            trace,
            dry_run,
            verbose,
        } => {
            let (path, cfg) = load_existing(parsed.config).map_err(|e| (e, 1))?;
            let text = fs::read_to_string(&trace)
                .map_err(|e| (format!("cannot read trace {trace}: {e}"), 1))?;
            run_replay(
                &cfg,
                config_dir(&path),
                &text,
                ReplayOptions { dry_run, verbose },
            )
            .map_err(|e| (e, 1))?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn print_summary(cfg: &Config) {
    println!(
        "OK: {} bindings, {} sequences, {} axes, {} zones, {} docks",
        cfg.bindings.len(),
        cfg.sequences.len(),
        cfg.axes.len(),
        cfg.zones.len(),
        cfg.docks.len()
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => code,
        Err((msg, code)) => {
            eprintln!("touchpad-toolkit: {msg}");
            ExitCode::from(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_commands_and_flags() {
        assert_eq!(
            parse_args(&args(&["--config", "a.toml", "check"])).unwrap(),
            Parsed {
                command: Command::Check,
                config: Some(PathBuf::from("a.toml"))
            }
        );
        assert_eq!(
            parse_args(&args(&["init", "--force", "--config=a.toml"])).unwrap(),
            Parsed {
                command: Command::Init { force: true },
                config: Some(PathBuf::from("a.toml"))
            }
        );
        assert_eq!(
            parse_args(&args(&["run", "--headless", "--dry-run", "--verbose"]))
                .unwrap()
                .command,
            Command::Run {
                headless: true,
                dry_run: true,
                verbose: true,
                show_pad_map: false
            }
        );
        assert_eq!(
            parse_args(&args(&["replay", "--dry-run", "t.trace", "--verbose"]))
                .unwrap()
                .command,
            Command::Replay {
                trace: "t.trace".into(),
                dry_run: true,
                verbose: true
            }
        );
        assert_eq!(
            parse_args(&args(&["run", "--show-pad-map"]))
                .unwrap()
                .command,
            Command::Run {
                headless: false,
                dry_run: false,
                verbose: false,
                show_pad_map: true
            }
        );
        assert!(parse_args(&args(&["run", "--headless", "--show-pad-map"])).is_err());
        assert_eq!(parse_args(&args(&["list"])).unwrap().command, Command::List);
        assert_eq!(parse_args(&args(&["-h"])).unwrap().command, Command::Help);
        assert_eq!(
            parse_args(&args(&["--version"])).unwrap().command,
            Command::Version
        );
    }

    #[test]
    fn usage_errors() {
        for bad in [
            vec![],
            vec!["bogus"],
            vec!["--bogus"],
            vec!["--config"],
            vec!["--config="],
            vec!["check", "--force"],
            vec!["check", "extra"],
            vec!["init", "--bogus"],
            vec!["--config", "a.toml"],
            vec!["replay"],
            vec!["replay", "a", "b"],
            vec!["run", "--force"],
            vec!["replay", "--headless", "a"],
            vec!["check", "--verbose"],
        ] {
            let err = parse_args(&args(&bad)).unwrap_err();
            assert!(
                err.contains("usage")
                    || err.contains("requires")
                    || err.contains("unknown")
                    || err.contains("unexpected")
                    || err.contains("missing")
                    || err.contains("only valid")
                    || err.contains("not valid")
                    || err.contains("only --config"),
                "{bad:?}: {err}"
            );
        }
    }
}
