use std::collections::BTreeSet;
#[cfg(not(windows))]
use std::fs::TryLockError;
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

    pub fn find_mut(&mut self, rel: &RelPath) -> Option<&mut HeldFileLock> {
        self.locks.iter_mut().find(|l| l.rel_path() == rel)
    }

    #[cfg(windows)]
    pub(crate) fn release(&mut self, rel: &RelPath) {
        if let Some(held) = self.find_mut(rel) {
            held.file = None;
        }
    }
}

/// Acquires locks for all `paths` in deterministic sorted order.
///
/// - On Windows, existing files are opened via `CreateFileW` (`OpenOptionsExt`)
///   with exclusive share mode (`0`) and `DELETE` access, keeping the handles
///   open in [`LockGuard`] until the commit finishes.
/// - On POSIX systems, existing files are locked with `flock` (`File::try_lock`),
///   which is **advisory** (processes that do not check `flock` are not blocked
///   by the kernel). To catch common desktop editors on POSIX, this also checks
///   for Microsoft Office (`~$<name>`) and LibreOffice (`.~lock.<name>#`) lock
///   files in the same directory.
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
    check_office_lock_files(rel, abs_path)?;

    let file = match OpenOptions::new().read(true).open(abs_path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(Error::Engine {
                path: Some(rel.clone()),
                message: format!("failed to open `{rel}` for locking: {e}"),
            });
        }
    };

    // Advisory flock(LOCK_EX | LOCK_NB) via std::fs::File::try_lock.
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Err(Error::Engine {
            path: Some(rel.clone()),
            message: format!("file `{rel}` is locked by another process"),
        }),
        Err(TryLockError::Error(e)) => Err(Error::Engine {
            path: Some(rel.clone()),
            message: format!("failed to lock `{rel}`: {e}"),
        }),
    }
}

#[cfg(not(windows))]
fn check_office_lock_files(rel: &RelPath, abs_path: &Path) -> Result<(), Error> {
    let Some(parent) = abs_path.parent() else {
        return Ok(());
    };
    let Some(file_name) = abs_path.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };

    let ms_office_lock = format!("~${file_name}");
    let libre_office_lock = format!(".~lock.{file_name}#");

    for candidate in [&ms_office_lock, &libre_office_lock] {
        if parent.join(candidate).exists() {
            return Err(Error::Engine {
                path: Some(rel.clone()),
                message: format!("file `{rel}` is locked by an editor lock file (`{candidate}`)"),
            });
        }
    }

    Ok(())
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

    #[cfg(not(windows))]
    #[test]
    fn posix_flock_blocks_contending_lock_and_names_exact_file() {
        use std::fs::File;

        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let target = workspace.path().join("busy.txt");
        std::fs::write(&target, b"content").unwrap_or_else(|e| panic!("write: {e}"));

        let held = File::open(&target).unwrap_or_else(|e| panic!("open: {e}"));
        held.try_lock()
            .unwrap_or_else(|e| panic!("initial try_lock: {e}"));

        let jail = RootJail::new(workspace.path()).unwrap_or_else(|e| panic!("jail: {e}"));
        let err = acquire_locks(&jail, &[rel("busy.txt")])
            .err()
            .unwrap_or_else(|| panic!("expected lock contention error"));
        assert_eq!(err.path(), Some("busy.txt"));
        assert!(err.to_string().contains("busy.txt"));

        drop(held);
        assert!(acquire_locks(&jail, &[rel("busy.txt")]).is_ok());
    }

    #[cfg(not(windows))]
    #[test]
    fn detects_office_and_libreoffice_lock_files_and_names_exact_file() {
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("report.docx"), b"docx")
            .unwrap_or_else(|e| panic!("write docx: {e}"));
        std::fs::write(workspace.path().join("~$report.docx"), b"lock")
            .unwrap_or_else(|e| panic!("write ms lock: {e}"));

        std::fs::write(workspace.path().join("sheet.ods"), b"ods")
            .unwrap_or_else(|e| panic!("write ods: {e}"));
        std::fs::write(workspace.path().join(".~lock.sheet.ods#"), b"lock")
            .unwrap_or_else(|e| panic!("write libre lock: {e}"));

        let jail = RootJail::new(workspace.path()).unwrap_or_else(|e| panic!("jail: {e}"));

        let err_ms = acquire_locks(&jail, &[rel("report.docx")])
            .err()
            .unwrap_or_else(|| panic!("expected MS Office lock error"));
        assert_eq!(err_ms.path(), Some("report.docx"));
        assert!(err_ms.to_string().contains("report.docx"));

        let err_libre = acquire_locks(&jail, &[rel("sheet.ods")])
            .err()
            .unwrap_or_else(|| panic!("expected LibreOffice lock error"));
        assert_eq!(err_libre.path(), Some("sheet.ods"));
        assert!(err_libre.to_string().contains("sheet.ods"));
    }
}
