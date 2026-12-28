//! CLI and review-card interface for `dryrun` built against [`dryrun_api::ShadowEngine`].

pub mod cli;
#[cfg(feature = "agent")]
pub mod llm;
pub mod render;
pub mod tui;

pub use cli::{CliError, OutputConfig, parse_web_args, run_with_io};
#[cfg(feature = "agent")]
pub use cli::{parse_run_args, run_one_shot_task};
