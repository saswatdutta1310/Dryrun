/// Triggers a hard process abort when the `failpoints` feature is enabled
/// and `DRYRUN_FAILPOINT` matches `name`.
#[cfg(feature = "failpoints")]
pub fn hit(name: &str) {
    if std::env::var("DRYRUN_FAILPOINT").is_ok_and(|v| v == name) {
        std::process::abort();
    }
}

#[cfg(not(feature = "failpoints"))]
pub fn hit(_name: &str) {}
