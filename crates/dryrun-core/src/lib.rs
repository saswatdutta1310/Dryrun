pub mod event;
pub mod jail;
mod migrations;
pub mod policy;
pub mod state;
pub mod store;

pub use event::{EVENT_KIND_STATE_TRANSITION, TxEvent};
pub use jail::RootJail;
pub use policy::{ensure_not_sensitive, is_sensitive_path};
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
