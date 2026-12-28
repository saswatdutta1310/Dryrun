use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::Path;

use dryrun_api::{Error, RelPath};

use crate::jail::RootJail;

/// A held file lock for a single transaction-relative path.
#[derive(Debug)]
pub struct HeldFileLock {
    rel_path: RelPath,
    file: Option<File>,
}

impl HeldFileLock {
    #[must_use]
    pub fn rel_path(&self) -> &RelPath {
        &self.rel_path
    }

    #[must_use]
    pub fn file_mut(&mut self) -> Option<&mut File> {
        self.file.as_mut()
    }
}

/// Set of held file locks kept alive for the duration of a commit.
#[derive(Debug, Default)]
pub struct LockGuard {
    locks: Vec<HeldFileLock>,
}

impl LockGuard {
    #[must_use]
    pub fn locks(&self) -> &[HeldFileLock] {
        &self.locks
    }

    pub fn locks_mut(&mut self) -> &mut [HeldFileLock] {
        &mut self.locks
    }
}

/// Acquires locks for all `paths` in deterministic sorted order.
///
/// On Windows, existing files are opened via `CreateFileW` (`OpenOptionsExt`)
/// with exclusive share mode (`0`) and `DELETE` access, keeping the handles
/// open in [`LockGuard`] until the commit finishes.
pub fn acquire_locks(jail: &RootJail, paths: &[RelPath]) -> Result<LockGuard, Error> {
    let unique: BTreeSet<&RelPath> = paths.iter().collect();
    let mut locks = Vec::with_capacity(unique.len());

    for rel in unique {
        let abs_path = jail.resolve(rel)?;
        let file = open_locked_file(rel, &abs_path)?;
        locks.push(HeldFileLock {
            rel_path: rel.clone(),
            file,
        });
    }

    Ok(LockGuard { locks })
}

#[cfg(windows)]
fn open_locked_file(rel: &RelPath, abs_path: &Path) -> Result<Option<File>, Error> {
    use std::os::windows::fs::OpenOptionsExt;

    // FILE_GENERIC_READ (0x0012_0089) | FILE_GENERIC_WRITE (0x0012_0116) | DELETE (0x0001_0000)
    const GENERIC_RW_DELETE: u32 = 0x0013_019F;

    match OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .access_mode(GENERIC_RW_DELETE)
        .open(abs_path)
    {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::Engine {
            path: Some(rel.clone()),
            message: format!("file `{rel}` is locked or inaccessible: {e}"),
        }),
    }
}

#[cfg(not(windows))]
fn open_locked_file(rel: &RelPath, abs_path: &Path) -> Result<Option<File>, Error> {
    match OpenOptions::new().read(true).open(abs_path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::Engine {
            path: Some(rel.clone()),
            message: format!("failed to open `{rel}` for locking: {e}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::acquire_locks;
    use crate::jail::RootJail;
    use dryrun_api::RelPath;
    use tempfile::TempDir;

    fn rel(raw: &str) -> RelPath {
        RelPath::new(raw).unwrap_or_else(|e| panic!("valid rel `{raw}`: {e}"))
    }

    #[test]
    fn acquires_locks_for_existing_and_nonexistent_paths_in_sorted_order() {
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("b.txt"), b"b")
            .unwrap_or_else(|e| panic!("write b: {e}"));
        std::fs::write(workspace.path().join("a.txt"), b"a")
            .unwrap_or_else(|e| panic!("write a: {e}"));

        let jail = RootJail::new(workspace.path()).unwrap_or_else(|e| panic!("jail: {e}"));
        let guard = acquire_locks(
            &jail,
            &[rel("b.txt"), rel("c.txt"), rel("a.txt"), rel("b.txt")],
        )
        .unwrap_or_else(|e| panic!("acquire_locks: {e}"));

        let locked_paths: Vec<&str> = guard
            .locks()
            .iter()
            .map(|l| l.rel_path().as_str())
            .collect();
        assert_eq!(locked_paths, vec!["a.txt", "b.txt", "c.txt"]);
        assert!(guard.locks()[0].file.is_some());
        assert!(guard.locks()[1].file.is_some());
        assert!(guard.locks()[2].file.is_none());
    }
}
