//! Folder snapshot capture and byte-for-byte comparison helpers.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A single entry captured in a [`FolderSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotEntry {
    /// A directory entry (tracked so empty directories are also compared).
    Dir,
    /// A regular file with its exact raw bytes.
    File(Vec<u8>),
}

impl SnapshotEntry {
    fn kind_name(&self) -> &'static str {
        match self {
            Self::Dir => "dir",
            Self::File(_) => "file",
        }
    }
}

/// A deterministic, sorted snapshot of a directory tree and all file contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSnapshot {
    entries: BTreeMap<PathBuf, SnapshotEntry>,
}

impl FolderSnapshot {
    /// Captures all directories and files under `root` for byte-for-byte comparison.
    pub fn capture(root: &Path) -> io::Result<Self> {
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("snapshot root is not a directory: {}", root.display()),
            ));
        }

        let mut entries = BTreeMap::new();
        collect_dir(root, Path::new(""), &mut entries)?;
        Ok(Self { entries })
    }

    /// Returns the captured relative paths and their entries in sorted order.
    pub fn entries(&self) -> &BTreeMap<PathBuf, SnapshotEntry> {
        &self.entries
    }

    /// Computes all structural and byte-level differences between `self` (expected)
    /// and `actual`.
    pub fn diff(&self, actual: &Self) -> SnapshotDiff {
        let mut all_paths = BTreeSet::new();
        all_paths.extend(self.entries.keys().cloned());
        all_paths.extend(actual.entries.keys().cloned());

        let mut differences = Vec::new();
        for path in all_paths {
            match (self.entries.get(&path), actual.entries.get(&path)) {
                (Some(_), None) => differences.push(SnapshotDifference::Missing { path }),
                (None, Some(_)) => differences.push(SnapshotDifference::Extra { path }),
                (Some(SnapshotEntry::Dir), Some(SnapshotEntry::Dir)) => {}
                (Some(SnapshotEntry::File(exp)), Some(SnapshotEntry::File(act))) => {
                    if let Some(offset) = first_byte_diff(exp, act) {
                        differences.push(SnapshotDifference::ContentMismatch {
                            path,
                            expected_len: exp.len(),
                            actual_len: act.len(),
                            first_diff_offset: offset,
                        });
                    }
                }
                (Some(exp), Some(act)) => differences.push(SnapshotDifference::TypeMismatch {
                    path,
                    expected_kind: exp.kind_name(),
                    actual_kind: act.kind_name(),
                }),
                (None, None) => {}
            }
        }

        SnapshotDiff { differences }
    }

    /// Returns `true` when `self` and `other` have identical trees and file bytes.
    pub fn is_byte_equal(&self, other: &Self) -> bool {
        self == other
    }

    /// Panics with a detailed diff if `self` (expected) and `actual` differ.
    pub fn assert_matches(&self, actual: &Self) {
        let diff = self.diff(actual);
        assert!(diff.is_empty(), "folder snapshots differ:\n{diff}");
    }
}

/// Captures both `expected` and `actual` folders and returns their byte-for-byte diff.
pub fn compare_folders(expected: &Path, actual: &Path) -> io::Result<SnapshotDiff> {
    let expected_snap = FolderSnapshot::capture(expected)?;
    let actual_snap = FolderSnapshot::capture(actual)?;
    Ok(expected_snap.diff(&actual_snap))
}

/// Asserts that `expected` and `actual` folders are byte-for-byte identical.
pub fn assert_folders_byte_equal(expected: &Path, actual: &Path) -> io::Result<()> {
    let expected_snap = FolderSnapshot::capture(expected)?;
    let actual_snap = FolderSnapshot::capture(actual)?;
    expected_snap.assert_matches(&actual_snap);
    Ok(())
}

/// Result of comparing two [`FolderSnapshot`] instances.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotDiff {
    /// Ordered list of differences found between expected and actual snapshots.
    pub differences: Vec<SnapshotDifference>,
}

impl SnapshotDiff {
    /// Returns `true` if no differences were found.
    pub fn is_empty(&self) -> bool {
        self.differences.is_empty()
    }
}

impl fmt::Display for SnapshotDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for diff in &self.differences {
            writeln!(f, "- {diff}")?;
        }
        Ok(())
    }
}

/// A single difference between an expected and actual [`FolderSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotDifference {
    /// Entry existed in the expected snapshot but is missing in actual.
    Missing { path: PathBuf },
    /// Entry is present in actual but did not exist in expected.
    Extra { path: PathBuf },
    /// Entry changed between file and directory.
    TypeMismatch {
        path: PathBuf,
        expected_kind: &'static str,
        actual_kind: &'static str,
    },
    /// File bytes differ at `first_diff_offset`.
    ContentMismatch {
        path: PathBuf,
        expected_len: usize,
        actual_len: usize,
        first_diff_offset: usize,
    },
}

impl fmt::Display for SnapshotDifference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { path } => write!(f, "missing: {}", path.display()),
            Self::Extra { path } => write!(f, "extra: {}", path.display()),
            Self::TypeMismatch {
                path,
                expected_kind,
                actual_kind,
            } => write!(
                f,
                "type mismatch at {}: expected {expected_kind}, got {actual_kind}",
                path.display()
            ),
            Self::ContentMismatch {
                path,
                expected_len,
                actual_len,
                first_diff_offset,
            } => write!(
                f,
                "byte mismatch at {} (expected {expected_len}B, actual {actual_len}B, first diff at byte {first_diff_offset})",
                path.display()
            ),
        }
    }
}

fn collect_dir(
    abs_dir: &Path,
    rel_prefix: &Path,
    entries: &mut BTreeMap<PathBuf, SnapshotEntry>,
) -> io::Result<()> {
    for entry in fs::read_dir(abs_dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let rel_path = rel_prefix.join(entry.file_name());
        let abs_path = entry.path();

        if file_type.is_dir() {
            entries.insert(rel_path.clone(), SnapshotEntry::Dir);
            collect_dir(&abs_path, &rel_path, entries)?;
        } else if file_type.is_file() {
            let bytes = fs::read(&abs_path)?;
            entries.insert(rel_path, SnapshotEntry::File(bytes));
        } else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("unsupported entry type in snapshot: {}", abs_path.display()),
            ));
        }
    }
    Ok(())
}

fn first_byte_diff(expected: &[u8], actual: &[u8]) -> Option<usize> {
    let shared = expected.len().min(actual.len());
    for idx in 0..shared {
        if expected[idx] != actual[idx] {
            return Some(idx);
        }
    }
    if expected.len() != actual.len() {
        Some(shared)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generate_messy_folder;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "dryrun_snap_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn snapshots_identical_messy_folders_as_equal() -> io::Result<()> {
        let dir_a = temp_dir("eq_a");
        let dir_b = temp_dir("eq_b");

        generate_messy_folder(&dir_a)?;
        generate_messy_folder(&dir_b)?;

        let snap_a = FolderSnapshot::capture(&dir_a)?;
        let snap_b = FolderSnapshot::capture(&dir_b)?;
        assert!(snap_a.is_byte_equal(&snap_b));
        assert_folders_byte_equal(&dir_a, &dir_b)?;

        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
        Ok(())
    }

    #[test]
    fn detects_missing_extra_type_and_byte_differences() -> io::Result<()> {
        let expected = temp_dir("diff_exp");
        let actual = temp_dir("diff_act");

        generate_messy_folder(&expected)?;
        generate_messy_folder(&actual)?;

        // 1. Missing file in actual
        fs::remove_file(actual.join("notes.txt"))?;
        // 2. Extra file in actual
        fs::write(actual.join("unexpected.txt"), b"extra")?;
        // 3. Byte content change in actual
        fs::write(
            actual.join("misc/untitled (1).txt"),
            b"Scratchpad: modified",
        )?;
        // 4. Type mismatch (replace file with directory)
        fs::remove_file(actual.join("archive/notes.txt"))?;
        fs::create_dir(actual.join("archive/notes.txt"))?;

        let diff = compare_folders(&expected, &actual)?;
        assert!(!diff.is_empty());
        assert_eq!(
            diff.differences,
            vec![
                SnapshotDifference::TypeMismatch {
                    path: PathBuf::from("archive/notes.txt"),
                    expected_kind: "file",
                    actual_kind: "dir",
                },
                SnapshotDifference::ContentMismatch {
                    path: PathBuf::from("misc/untitled (1).txt"),
                    expected_len: 55,
                    actual_len: 20,
                    first_diff_offset: 12,
                },
                SnapshotDifference::Missing {
                    path: PathBuf::from("notes.txt"),
                },
                SnapshotDifference::Extra {
                    path: PathBuf::from("unexpected.txt"),
                },
            ]
        );

        let _ = fs::remove_dir_all(&expected);
        let _ = fs::remove_dir_all(&actual);
        Ok(())
    }
}
