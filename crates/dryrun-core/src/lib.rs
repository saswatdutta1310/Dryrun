mod migrations;
pub mod store;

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
