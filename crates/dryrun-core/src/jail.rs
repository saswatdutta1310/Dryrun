use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use dryrun_api::{Error, RelPath};

use crate::policy::ensure_not_sensitive;

/// Confines all path resolution to a canonical transaction root directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootJail {
    canonical_root: PathBuf,
}

impl RootJail {
    /// Creates a new [`RootJail`] rooted at the canonicalized `root` directory.
    pub fn new(root: &Path) -> Result<Self, Error> {
        let canonical_root = fs::canonicalize(root).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to canonicalize root `{}`: {e}", root.display()),
        })?;

        if !canonical_root.is_dir() {
            return Err(Error::Engine {
                path: None,
                message: format!(
                    "transaction root `{}` is not a directory",
                    canonical_root.display()
                ),
            });
        }

        Ok(Self { canonical_root })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.canonical_root
    }

    /// Parses `raw` as a [`RelPath`] and resolves it inside the canonical root.
    pub fn resolve_raw(&self, raw: &str) -> Result<(RelPath, PathBuf), Error> {
        let rel = RelPath::new(raw)?;
        let resolved = self.resolve(&rel)?;
        Ok((rel, resolved))
    }

    /// Resolves `rel` inside the canonical root, blocking escaping symlinks and junctions.
    pub fn resolve(&self, rel: &RelPath) -> Result<PathBuf, Error> {
        ensure_not_sensitive(rel)?;
        let segments: Vec<&str> = rel.as_str().split('/').collect();
        let mut cur = self.canonical_root.clone();

        for (idx, segment) in segments.iter().enumerate() {
            let has_more = idx + 1 < segments.len();
            cur.push(segment);

            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if is_symlink_or_junction(&meta) {
                        cur = self.resolve_link(&cur, rel)?;
                        if has_more && !cur.is_dir() {
                            return Err(Error::Engine {
                                path: Some(rel.clone()),
                                message: format!("non-directory component in path `{rel}`"),
                            });
                        }
                    } else if has_more && !meta.is_dir() {
                        return Err(Error::Engine {
                            path: Some(rel.clone()),
                            message: format!("non-directory component in path `{rel}`"),
                        });
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    for rest in &segments[idx + 1..] {
                        cur.push(rest);
                    }
                    break;
                }
                Err(e) => {
                    return Err(Error::Engine {
                        path: Some(rel.clone()),
                        message: format!("failed to inspect path `{rel}`: {e}"),
                    });
                }
            }
        }

        if !cur.starts_with(&self.canonical_root) {
            return Err(Error::Engine {
                path: Some(rel.clone()),
                message: format!("path `{rel}` escapes transaction root"),
            });
        }

        if let Ok(resolved_rel) = self.path_to_rel(&cur) {
            ensure_not_sensitive(&resolved_rel)?;
        }

        Ok(cur)
    }

    /// Confines an existing filesystem path to this root and returns its [`RelPath`].
    pub fn confine_existing(&self, candidate: &Path) -> Result<RelPath, Error> {
        let canonical = fs::canonicalize(candidate).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to canonicalize `{}`: {e}", candidate.display()),
        })?;

        let rel = self.path_to_rel(&canonical)?;
        ensure_not_sensitive(&rel)?;
        Ok(rel)
    }

    fn path_to_rel(&self, path: &Path) -> Result<RelPath, Error> {
        let relative = path
            .strip_prefix(&self.canonical_root)
            .map_err(|_| Error::Engine {
                path: None,
                message: format!(
                    "path `{}` escapes transaction root `{}`",
                    path.display(),
                    self.canonical_root.display()
                ),
            })?;

        let mut parts = Vec::new();
        for comp in relative.components() {
            match comp {
                Component::Normal(seg) => {
                    let s = seg.to_str().ok_or_else(|| Error::Engine {
                        path: None,
                        message: format!("non-UTF-8 path component in `{}`", path.display()),
                    })?;
                    parts.push(s);
                }
                _ => {
                    return Err(Error::Engine {
                        path: None,
                        message: format!("invalid path component in `{}`", path.display()),
                    });
                }
            }
        }

        RelPath::new(parts.join("/"))
    }

    fn resolve_link(&self, link_path: &Path, rel: &RelPath) -> Result<PathBuf, Error> {
        match fs::canonicalize(link_path) {
            Ok(target) => {
                if !target.starts_with(&self.canonical_root) {
                    return Err(Error::Engine {
                        path: Some(rel.clone()),
                        message: format!(
                            "symlink or junction `{rel}` escapes transaction root `{}`",
                            self.canonical_root.display()
                        ),
                    });
                }
                Ok(target)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let raw_target = fs::read_link(link_path).map_err(|read_err| Error::Engine {
                    path: Some(rel.clone()),
                    message: format!("failed to read symlink `{rel}`: {read_err}"),
                })?;

                let base = link_path.parent().unwrap_or(&self.canonical_root);
                let resolved_dangling = normalize_lexical(base, &raw_target);
                if !resolved_dangling.starts_with(&self.canonical_root) {
                    return Err(Error::Engine {
                        path: Some(rel.clone()),
                        message: format!("dangling symlink `{rel}` escapes transaction root"),
                    });
                }
                Ok(resolved_dangling)
            }
            Err(e) => Err(Error::Engine {
                path: Some(rel.clone()),
                message: format!("failed to resolve symlink `{rel}`: {e}"),
            }),
        }
    }
}

fn is_symlink_or_junction(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }

    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn normalize_lexical(base: &Path, target: &Path) -> PathBuf {
    let combined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    };

    let mut out = PathBuf::new();
    for comp in combined.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::RootJail;
    #[cfg(unix)]
    use dryrun_api::RelPath;
    use dryrun_api::{Error, PathErrorReason};
    use tempfile::TempDir;

    #[test]
    fn resolves_valid_relative_and_nonexistent_paths_within_root() {
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let sub = workspace.path().join("src");
        std::fs::create_dir_all(&sub).unwrap_or_else(|e| panic!("mkdir: {e}"));

        let jail = RootJail::new(workspace.path()).unwrap_or_else(|e| panic!("jail: {e}"));
        let (rel, resolved) = jail
            .resolve_raw("src/new_dir/file.rs")
            .unwrap_or_else(|e| panic!("resolve: {e}"));
        assert_eq!(rel.as_str(), "src/new_dir/file.rs");
        assert_eq!(resolved, jail.root().join("src/new_dir/file.rs"));
    }

    #[test]
    fn blocks_traversal_and_absolute_paths() {
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let jail = RootJail::new(workspace.path()).unwrap_or_else(|e| panic!("jail: {e}"));

        for (raw, reason) in [
            ("../secret", PathErrorReason::ParentTraversal),
            ("a/../../secret", PathErrorReason::ParentTraversal),
            ("/etc/passwd", PathErrorReason::Absolute),
            ("C:/Windows/System32", PathErrorReason::Absolute),
            (r"a\b", PathErrorReason::Backslash),
            ("./a", PathErrorReason::CurrentDirSegment),
        ] {
            let res = jail.resolve_raw(raw);
            assert_eq!(
                res,
                Err(Error::InvalidPath {
                    path: raw.to_owned(),
                    reason,
                })
            );
        }
    }

    #[test]
    fn confine_existing_rejects_outside_paths() {
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let outside = TempDir::new().unwrap_or_else(|e| panic!("outside: {e}"));
        let outside_file = outside.path().join("secret.txt");
        std::fs::write(&outside_file, b"nope").unwrap_or_else(|e| panic!("write: {e}"));

        let inside_file = workspace.path().join("ok.txt");
        std::fs::write(&inside_file, b"ok").unwrap_or_else(|e| panic!("write: {e}"));

        let jail = RootJail::new(workspace.path()).unwrap_or_else(|e| panic!("jail: {e}"));
        assert_eq!(
            jail.confine_existing(&inside_file).map(|r| r.into_string()),
            Ok("ok.txt".to_owned())
        );
        assert!(jail.confine_existing(&outside_file).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn blocks_escaping_symlinks_and_allows_in_root_symlinks() {
        use std::os::unix::fs::symlink;

        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let outside = TempDir::new().unwrap_or_else(|e| panic!("outside: {e}"));
        let outside_file = outside.path().join("secret.txt");
        std::fs::write(&outside_file, b"secret").unwrap_or_else(|e| panic!("write: {e}"));

        let inside_dir = workspace.path().join("real");
        std::fs::create_dir_all(&inside_dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        let inside_file = inside_dir.join("ok.txt");
        std::fs::write(&inside_file, b"ok").unwrap_or_else(|e| panic!("write: {e}"));

        // Escaping file symlink
        symlink(&outside_file, workspace.path().join("escape_file"))
            .unwrap_or_else(|e| panic!("symlink: {e}"));
        // Escaping dir symlink (also tests non-existent child through escaping dir)
        symlink(outside.path(), workspace.path().join("escape_dir"))
            .unwrap_or_else(|e| panic!("symlink: {e}"));
        // Dangling escaping symlink
        symlink(
            outside.path().join("missing.txt"),
            workspace.path().join("dangling_escape"),
        )
        .unwrap_or_else(|e| panic!("symlink: {e}"));
        // In-root symlink
        symlink(&inside_dir, workspace.path().join("link_in"))
            .unwrap_or_else(|e| panic!("symlink: {e}"));

        let jail = RootJail::new(workspace.path()).unwrap_or_else(|e| panic!("jail: {e}"));

        assert!(jail.resolve_raw("escape_file").is_err());
        assert!(jail.resolve_raw("escape_dir/new_child.txt").is_err());
        assert!(jail.resolve_raw("dangling_escape").is_err());

        let resolved_in = jail
            .resolve(&RelPath::new("link_in/ok.txt").unwrap_or_else(|e| panic!("rel: {e}")))
            .unwrap_or_else(|e| panic!("in-root symlink: {e}"));
        assert_eq!(
            resolved_in,
            std::fs::canonicalize(&inside_file).unwrap_or_else(|e| panic!("canon: {e}"))
        );

        // Symlink inside root pointing to a sensitive file must also be blocked.
        let env_file = workspace.path().join(".env");
        std::fs::write(&env_file, b"SECRET=1").unwrap_or_else(|e| panic!("write env: {e}"));
        symlink(&env_file, workspace.path().join("alias_env"))
            .unwrap_or_else(|e| panic!("symlink env: {e}"));
        assert!(jail.resolve_raw("alias_env").is_err());
    }
}
