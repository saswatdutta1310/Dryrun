pub mod blob;
pub mod event;
pub mod failpoint;
pub mod jail;
pub mod journal;
pub mod lock;
pub mod manifest;
mod migrations;
pub mod policy;
pub mod shadow;
pub mod state;
pub mod store;

pub use blob::{BlobHash, BlobStore};
pub use event::{EVENT_KIND_STATE_TRANSITION, TxEvent};
pub use jail::RootJail;
pub use manifest::{
    EntryKind, ManifestEntry, SAMPLED_HASH_THRESHOLD_BYTES, scan_directory,
    scan_directory_with_threshold,
};
pub use policy::{ensure_not_sensitive, ensure_writable_path, is_sensitive_path};
pub use shadow::WorkspaceEngine;
pub use state::{ALL_STATES, is_transition_allowed, validate_transition};
pub use store::{Store, StoreConfig, default_data_dir};

#[must_use]
pub fn crate_name() -> &'static str {
    "dryrun-core"
}

#[cfg(test)]
mod tests {
    use super::crate_name;

    #[test]
    fn returns_crate_name() {
        assert_eq!(crate_name(), "dryrun-core");
    }
}
