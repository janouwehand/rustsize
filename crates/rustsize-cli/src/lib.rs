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
}

pub fn validate(args: &Args) -> Result<(), &'static str> {
    if args.benchmark && args.path.is_none() {
        return Err("benchmark requires a path");
    }
    Ok(())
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
}
