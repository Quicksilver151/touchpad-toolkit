//! Hand-parsed CLI. Phase 1 implements help/version/check/init; list/run/replay are
//! wired in Phase 2.

use std::path::PathBuf;
use std::process::ExitCode;

use touchpad_toolkit::config::{Config, default_config_path, init_config, load_config};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
Touchpad Toolkit — spatial touchpad gestures, combinations, edge controls, and HUD

USAGE:
    touchpad-toolkit [--config PATH] <COMMAND> [OPTIONS]

COMMANDS:
    run     [--headless] [--dry-run] [--verbose]   Run the foreground daemon (Phase 2+)
    list                                           List touchpad candidates (Phase 2)
    check                                          Validate the configuration
    init    [--force]                              Write the default configuration
    replay  [--dry-run] [--verbose] TRACE          Replay a synthetic contact trace (Phase 2)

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
    Init { force: bool },
    NotYetImplemented(&'static str),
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
    let mut command_name: Option<String> = None;
    let mut force = false;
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
        if arg == "--force" {
            force = true;
            i += 1;
            continue;
        }
        if arg.starts_with('-') {
            return Err(usage_error(&format!("unknown option '{arg}'")));
        }
        if command_name.is_some() {
            return Err(usage_error(&format!("unexpected argument '{arg}'")));
        }
        command_name = Some(arg.clone());
        i += 1;
    }
    let Some(name) = command_name else {
        return Err(usage_error("missing command"));
    };
    let command = match name.as_str() {
        "check" => {
            if force {
                return Err(usage_error("--force is only valid with init"));
            }
            Command::Check
        }
        "init" => Command::Init { force },
        "list" => {
            if force {
                return Err(usage_error("--force is only valid with init"));
            }
            Command::NotYetImplemented("list")
        }
        "run" => {
            if force {
                return Err(usage_error("--force is only valid with init"));
            }
            Command::NotYetImplemented("run")
        }
        "replay" => {
            if force {
                return Err(usage_error("--force is only valid with init"));
            }
            Command::NotYetImplemented("replay")
        }
        other => return Err(usage_error(&format!("unknown command '{other}'"))),
    };
    Ok(Parsed { command, config })
}

fn resolve_path(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    match explicit {
        Some(p) => Ok(p),
        None => default_config_path().map_err(|e| e.to_string()),
    }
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
            let path = resolve_path(parsed.config).map_err(|e| (e, 1))?;
            let cfg = load_config(&path).map_err(|e| (e.to_string(), 1))?;
            print_summary(&cfg);
            Ok(ExitCode::SUCCESS)
        }
        Command::Init { force } => {
            let path = resolve_path(parsed.config).map_err(|e| (e, 1))?;
            init_config(&path, force).map_err(|e| (e.to_string(), 1))?;
            println!("wrote default config to {}", path.display());
            Ok(ExitCode::SUCCESS)
        }
        Command::NotYetImplemented(name) => Err((
            format!(
                "'{name}' is not implemented yet (Phase 2); only check and init are available in Phase 1"
            ),
            1,
        )),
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
    fn parses_global_and_local_options() {
        assert_eq!(
            parse_args(&args(&["check"])).unwrap(),
            Parsed {
                command: Command::Check,
                config: None
            }
        );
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
        assert_eq!(parse_args(&args(&["-h"])).unwrap().command, Command::Help);
        assert_eq!(
            parse_args(&args(&["--version"])).unwrap().command,
            Command::Version
        );
        assert_eq!(
            parse_args(&args(&["list"])).unwrap().command,
            Command::NotYetImplemented("list")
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
        ] {
            let err = parse_args(&args(&bad)).unwrap_err();
            assert!(
                err.contains("usage")
                    || err.contains("requires")
                    || err.contains("unknown")
                    || err.contains("unexpected")
                    || err.contains("missing")
                    || err.contains("only valid"),
                "{bad:?}: {err}"
            );
        }
    }
}
