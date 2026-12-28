//! CLI and review-card interface for `dryrun` built against [`dryrun_api::ShadowEngine`].

pub mod cli;
pub mod llm;
pub mod render;
pub mod tui;

pub use cli::{
    CliError, OutputConfig, parse_run_args, parse_web_args, run_one_shot_task, run_with_io,
};
