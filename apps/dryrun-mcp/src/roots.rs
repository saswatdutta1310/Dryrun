//! Approved workspace folder allowlist for `dryrun-mcp`.

use std::fs;
use std::path::{Path, PathBuf};

/// Set of canonical workspace roots approved at server launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedRoots {
    roots: Vec<PathBuf>,
}

impl ApprovedRoots {
    /// Validates and canonicalizes the approved workspace folders given at launch.
    pub fn new(roots: Vec<PathBuf>) -> Result<Self, String> {
        if roots.is_empty() {
            return Err("at least one approved --root folder is required".to_owned());
        }

        let mut canonical_roots = Vec::with_capacity(roots.len());
        for root in roots {
            let canonical = fs::canonicalize(&root).map_err(|e| {
                format!(
                    "approved folder '{}' is not accessible: {e}",
                    root.display()
                )
            })?;
            if !canonical.is_dir() {
                return Err(format!(
                    "approved path '{}' is not a directory",
                    root.display()
                ));
            }
            if !canonical_roots.contains(&canonical) {
                canonical_roots.push(canonical);
            }
        }

        Ok(Self {
            roots: canonical_roots,
        })
    }

    /// Returns the canonicalized approved root directories.
    #[must_use]
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Resolves `requested` against the approved roots, rejecting any unapproved folder.
    pub fn resolve(&self, requested: Option<&str>) -> Result<PathBuf, String> {
        match requested {
            None => {
                if self.roots.len() == 1 {
                    Ok(self.roots[0].clone())
                } else {
                    let list: Vec<String> =
                        self.roots.iter().map(|r| r.display().to_string()).collect();
                    Err(format!(
                        "multiple approved folders configured; pass 'workspace' as one of: {}",
                        list.join(", ")
                    ))
                }
            }
            Some(raw) => {
                let canonical = fs::canonicalize(Path::new(raw)).map_err(|_| {
                    format!("access denied: folder '{raw}' is not an approved workspace")
                })?;
                if self.roots.iter().any(|approved| approved == &canonical) {
                    Ok(canonical)
                } else {
                    Err(format!(
                        "access denied: folder '{raw}' is outside the approved folders"
                    ))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_base(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "dryrun_roots_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn rejects_empty_and_non_directory_roots() {
        assert!(ApprovedRoots::new(Vec::new()).is_err());
        let base = temp_base("non_dir");
        let file = base.join("file.txt");
        let _ = fs::write(&file, b"hi");
        assert!(ApprovedRoots::new(vec![file]).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn restricts_access_to_approved_folders_only() {
        let base = temp_base("restrict");
        let allowed_a = base.join("allowed_a");
        let allowed_b = base.join("allowed_b");
        let forbidden = base.join("forbidden");
        let _ = fs::create_dir_all(&allowed_a);
        let _ = fs::create_dir_all(&allowed_b);
        let _ = fs::create_dir_all(&forbidden);

        let single = ApprovedRoots::new(vec![allowed_a.clone()]).unwrap_or_else(|e| panic!("{e}"));
        assert!(single.resolve(None).is_ok());
        assert!(
            single
                .resolve(Some(&allowed_a.display().to_string()))
                .is_ok()
        );
        assert!(
            single
                .resolve(Some(&forbidden.display().to_string()))
                .is_err()
        );
        assert!(single.resolve(Some(&base.display().to_string())).is_err());
        assert!(single.resolve(Some("/etc")).is_err());

        let multi = ApprovedRoots::new(vec![allowed_a.clone(), allowed_b.clone()])
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(multi.resolve(None).is_err());
        assert!(
            multi
                .resolve(Some(&allowed_b.display().to_string()))
                .is_ok()
        );
        assert!(
            multi
                .resolve(Some(&forbidden.display().to_string()))
                .is_err()
        );

        let _ = fs::remove_dir_all(&base);
    }
}
