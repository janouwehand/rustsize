use clap::{Parser, ValueEnum};
use std::path::PathBuf;

pub mod worker;
pub use rustsize_core as core;
pub use rustsize_scan as scan;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum Engine {
    Auto,
    Mft,
    Traversal,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum Metric {
    Logical,
    Allocated,
}

/// Internal marker appended to the arguments of an elevated relaunch so the
/// relaunched process can detect a failed elevation instead of relaunching again.
pub const ELEVATION_RELAUNCH_FLAG: &str = "--elevation-relaunch";

#[derive(Debug, Parser)]
#[command(name = "rustsize", about = "Disk space analyzer")]
pub struct Args {
    pub path: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = Engine::Auto)]
    pub engine: Engine,
    #[arg(long, value_enum, default_value_t = Metric::Allocated)]
    pub metric: Metric,
    #[arg(long)]
    pub benchmark: bool,
    /// Run as Administrator, relaunching through UAC if needed (Windows only)

    #[arg(long)]
    pub elevated: bool,
    #[arg(long, hide = true)]
    pub elevation_relaunch: bool,
}

pub fn validate(args: &Args) -> Result<(), &'static str> {
    if args.benchmark && args.path.is_none() {
        return Err("benchmark requires a path");
    }
    if args.elevated && !cfg!(windows) {
        return Err("--elevated requires Windows");
    }
    Ok(())
}

/// What to do about elevation before the TUI or benchmark starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElevationStep {
    /// Not requested, or already running as Administrator.
    Proceed,
    /// Not elevated; relaunch through UAC.
    Relaunch,
    /// The relaunched process is still not elevated; stop instead of looping.
    RelaunchFailed,
}

/// Decides the elevation step for `--elevated`, given whether the current
/// process token is already elevated. A process started by an elevation
/// relaunch carries `--elevation-relaunch`; if it is still not elevated, the
/// relaunch failed and must not be repeated.
pub fn elevation_step(args: &Args, elevated: bool) -> ElevationStep {
    match (args.elevated, elevated, args.elevation_relaunch) {
        (false, _, _) | (true, true, _) => ElevationStep::Proceed,
        (true, false, false) => ElevationStep::Relaunch,
        (true, false, true) => ElevationStep::RelaunchFailed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_engine_and_metric() {
        let args =
            Args::try_parse_from(["rustsize", "C:\\", "--engine", "mft", "--metric", "logical"])
                .unwrap();
        assert_eq!(args.engine, Engine::Mft);
        assert_eq!(args.metric, Metric::Logical);
        assert!(validate(&args).is_ok());
        assert!(Args::try_parse_from(["rustsize", "--engine", "bad"]).is_err());
        let args = Args::try_parse_from(["rustsize", "--engine", "traversal"]).unwrap();
        assert!(validate(&args).is_ok());
    }

    #[test]
    fn parses_mft_subdirectory() {
        let args = Args::try_parse_from(["rustsize", "C:\\dev", "--engine", "mft"]).unwrap();
        assert_eq!(args.path.unwrap(), PathBuf::from("C:\\dev"));
        assert_eq!(args.engine, Engine::Mft);
    }

    #[test]
    fn elevated_is_optional_and_combines_with_paths() {
        let plain = Args::try_parse_from(["rustsize", "C:\\"]).unwrap();
        assert!(!plain.elevated);
        assert!(!plain.elevation_relaunch);

        let root = Args::try_parse_from(["rustsize", "--elevated", "C:\\"]).unwrap();
        assert!(root.elevated);
        assert_eq!(root.path.unwrap(), PathBuf::from("C:\\"));

        let spaced = Args::try_parse_from(["rustsize", "--elevated", "C:\\Program Files"]).unwrap();
        assert!(spaced.elevated);
        assert_eq!(spaced.path.unwrap(), PathBuf::from("C:\\Program Files"));

        let picker = Args::try_parse_from(["rustsize", "--elevated"]).unwrap();
        assert!(picker.elevated);
        assert!(picker.path.is_none());

        let trailing =
            Args::try_parse_from(["rustsize", "C:\\", "--elevated", "--metric", "logical"])
                .unwrap();
        assert!(trailing.elevated);
        assert_eq!(trailing.metric, Metric::Logical);
        assert!(validate(&trailing).is_ok() || !cfg!(windows));
    }

    #[test]
    fn elevation_step_relaunches_once() {
        let plain = Args::try_parse_from(["rustsize", "C:\\"]).unwrap();
        assert_eq!(elevation_step(&plain, false), ElevationStep::Proceed);

        let requested = Args::try_parse_from(["rustsize", "--elevated", "C:\\"]).unwrap();
        assert_eq!(elevation_step(&requested, true), ElevationStep::Proceed);
        assert_eq!(elevation_step(&requested, false), ElevationStep::Relaunch);

        // The relaunched copy carries the marker; if still not elevated, stop.
        let relaunched =
            Args::try_parse_from(["rustsize", "--elevated", "C:\\", ELEVATION_RELAUNCH_FLAG])
                .unwrap();
        assert!(relaunched.elevation_relaunch);
        assert_eq!(
            elevation_step(&relaunched, false),
            ElevationStep::RelaunchFailed
        );
        assert_eq!(elevation_step(&relaunched, true), ElevationStep::Proceed);
    }

    #[test]
    fn elevation_marker_is_hidden_from_help() {
        let help = <Args as clap::CommandFactory>::command()
            .render_help()
            .to_string();
        assert!(help.contains("--elevated"));
        assert!(!help.contains(ELEVATION_RELAUNCH_FLAG));
    }
}
