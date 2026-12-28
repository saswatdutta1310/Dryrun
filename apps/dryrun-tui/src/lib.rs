//! CLI and review-card interface for `dryrun` built against [`dryrun_api::ShadowEngine`].

pub mod cli;
pub mod fake;
pub mod render;

pub use cli::{CliError, OutputConfig, run_with_io};
pub use fake::InMemoryEngine;
