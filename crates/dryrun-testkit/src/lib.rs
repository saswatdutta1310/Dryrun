//! Deterministic test fixtures and helpers for dryrun.

mod fixtures;
mod pdf;
mod snapshot;
mod xlsx;
mod zip;

pub use fixtures::{MessyFolderManifest, generate_messy_folder};
pub use snapshot::{
    FolderSnapshot, SnapshotDiff, SnapshotDifference, SnapshotEntry, assert_folders_byte_equal,
    compare_folders,
};
