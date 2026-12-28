//! Deterministic test fixtures and helpers for dryrun.

mod fixtures;
mod pdf;
mod xlsx;
mod zip;

pub use fixtures::{MessyFolderManifest, generate_messy_folder};
