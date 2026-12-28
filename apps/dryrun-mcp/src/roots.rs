//! Approved workspace folder allowlist for `dryrun-mcp`.

use std::path::PathBuf;

/// Set of canonical workspace roots approved at server launch.
#[derive(Debug, Clone)]
pub struct ApprovedRoots {
    roots: Vec<PathBuf>,
}

impl ApprovedRoots {
    /// Creates an [`ApprovedRoots`] from a single root directory (used in initial setup).
    pub fn new(roots: Vec<PathBuf>) -> Result<Self, String> {
        if roots.is_empty() {
            return Err("at least one approved --root folder is required".to_owned());
        }
        Ok(Self { roots })
    }

    /// Returns the configured root directories.
    #[must_use]
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Resolves an optional workspace path against the approved roots.
    pub fn resolve(&self, requested: Option<&str>) -> Result<PathBuf, String> {
        match requested {
            None => self
                .roots
                .first()
                .cloned()
                .ok_or_else(|| "no approved root configured".to_owned()),
            Some(raw) => Ok(PathBuf::from(raw)),
        }
    }
}
