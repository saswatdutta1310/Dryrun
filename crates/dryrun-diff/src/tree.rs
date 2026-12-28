//! Pure tree-level diffing with exact-content rename detection.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::text::{TextDiff, diff_text_bytes};

/// A file that was moved or renamed without modifying its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamedFile {
    /// Original path in the old tree.
    pub from: PathBuf,
    /// New path in the new tree.
    pub to: PathBuf,
    /// Byte length of the identical file content.
    pub size: usize,
}

/// Content-level change for a file that exists at the same path in both trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileContentChange {
    /// Both old and new versions are valid UTF-8 text.
    Text(TextDiff),
    /// At least one version is binary.
    Binary { old_size: usize, new_size: usize },
}

/// A single structured change between two file trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeChange {
    /// File exists only in the new tree.
    Added { path: PathBuf, size: usize },
    /// File exists only in the old tree.
    Removed { path: PathBuf, size: usize },
    /// File exists at the same path in both trees with different bytes.
    Modified {
        path: PathBuf,
        change: FileContentChange,
    },
    /// File was moved to a new path with identical bytes.
    Renamed(RenamedFile),
}

impl TreeChange {
    fn sort_key(&self) -> (&PathBuf, u8) {
        match self {
            Self::Added { path, .. } => (path, 0),
            Self::Modified { path, .. } => (path, 1),
            Self::Removed { path, .. } => (path, 2),
            Self::Renamed(renamed) => (&renamed.from, 3),
        }
    }
}

/// Structured diff between two in-memory file trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeDiff {
    /// Ordered list of changes between the old and new trees.
    pub changes: Vec<TreeChange>,
}

impl TreeDiff {
    /// Returns `true` when both trees are identical.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Iterates over all detected renames.
    pub fn renames(&self) -> impl Iterator<Item = &RenamedFile> {
        self.changes.iter().filter_map(|c| match c {
            TreeChange::Renamed(r) => Some(r),
            _ => None,
        })
    }
}

/// Computes a structured diff between `old` and `new`, detecting renames by identical bytes.
pub fn diff_trees(old: &BTreeMap<PathBuf, &[u8]>, new: &BTreeMap<PathBuf, &[u8]>) -> TreeDiff {
    let mut changes = Vec::new();
    let mut removed: Vec<(&PathBuf, &[u8])> = Vec::new();
    let mut added: Vec<(&PathBuf, &[u8])> = Vec::new();

    for (path, &old_bytes) in old {
        match new.get(path) {
            Some(&new_bytes) => {
                if old_bytes != new_bytes {
                    let change = match diff_text_bytes(old_bytes, new_bytes) {
                        Some(text_diff) => FileContentChange::Text(text_diff),
                        None => FileContentChange::Binary {
                            old_size: old_bytes.len(),
                            new_size: new_bytes.len(),
                        },
                    };
                    changes.push(TreeChange::Modified {
                        path: path.clone(),
                        change,
                    });
                }
            }
            None => removed.push((path, old_bytes)),
        }
    }

    for (path, &new_bytes) in new {
        if !old.contains_key(path) {
            added.push((path, new_bytes));
        }
    }

    let mut buckets: BTreeMap<(usize, u64), Vec<usize>> = BTreeMap::new();
    for (idx, (_, bytes)) in removed.iter().enumerate() {
        buckets
            .entry((bytes.len(), fnv1a_64(bytes)))
            .or_default()
            .push(idx);
    }

    let mut matched_removed = vec![false; removed.len()];
    let mut matched_added = vec![false; added.len()];

    for (add_idx, (new_path, new_bytes)) in added.iter().enumerate() {
        let key = (new_bytes.len(), fnv1a_64(new_bytes));
        if let Some(candidates) = buckets.get(&key) {
            for &rem_idx in candidates {
                if !matched_removed[rem_idx] && removed[rem_idx].1 == *new_bytes {
                    matched_removed[rem_idx] = true;
                    matched_added[add_idx] = true;
                    changes.push(TreeChange::Renamed(RenamedFile {
                        from: removed[rem_idx].0.clone(),
                        to: (*new_path).clone(),
                        size: new_bytes.len(),
                    }));
                    break;
                }
            }
        }
    }

    for (idx, (path, bytes)) in removed.into_iter().enumerate() {
        if !matched_removed[idx] {
            changes.push(TreeChange::Removed {
                path: path.clone(),
                size: bytes.len(),
            });
        }
    }

    for (idx, (path, bytes)) in added.into_iter().enumerate() {
        if !matched_added[idx] {
            changes.push(TreeChange::Added {
                path: path.clone(),
                size: bytes.len(),
            });
        }
    }

    changes.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    TreeDiff { changes }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rename_with_identical_bytes() {
        let old = BTreeMap::from([
            (PathBuf::from("notes.txt"), b"hello world\n".as_slice()),
            (PathBuf::from("stay.txt"), b"unchanged".as_slice()),
        ]);
        let new = BTreeMap::from([
            (
                PathBuf::from("archive/notes_2025.txt"),
                b"hello world\n".as_slice(),
            ),
            (PathBuf::from("stay.txt"), b"unchanged".as_slice()),
        ]);

        let diff = diff_trees(&old, &new);
        assert_eq!(
            diff.changes,
            vec![TreeChange::Renamed(RenamedFile {
                from: PathBuf::from("notes.txt"),
                to: PathBuf::from("archive/notes_2025.txt"),
                size: 12,
            })]
        );
    }

    #[test]
    fn does_not_pair_modified_content_as_rename() {
        let old = BTreeMap::from([(PathBuf::from("a.txt"), b"alpha".as_slice())]);
        let new = BTreeMap::from([(PathBuf::from("b.txt"), b"beta".as_slice())]);

        let diff = diff_trees(&old, &new);
        assert_eq!(diff.renames().count(), 0);
        assert_eq!(
            diff.changes,
            vec![
                TreeChange::Removed {
                    path: PathBuf::from("a.txt"),
                    size: 5,
                },
                TreeChange::Added {
                    path: PathBuf::from("b.txt"),
                    size: 4,
                },
            ]
        );
    }

    #[test]
    fn pairs_duplicate_renamed_files_deterministically_one_to_one() {
        let old = BTreeMap::from([
            (PathBuf::from("a.bin"), b"\x00\x01\x02".as_slice()),
            (PathBuf::from("b.bin"), b"\x00\x01\x02".as_slice()),
        ]);
        let new = BTreeMap::from([
            (PathBuf::from("x.bin"), b"\x00\x01\x02".as_slice()),
            (PathBuf::from("y.bin"), b"\x00\x01\x02".as_slice()),
            (PathBuf::from("z.bin"), b"\x00\x01\x02".as_slice()),
        ]);

        let diff = diff_trees(&old, &new);
        assert_eq!(
            diff.changes,
            vec![
                TreeChange::Renamed(RenamedFile {
                    from: PathBuf::from("a.bin"),
                    to: PathBuf::from("x.bin"),
                    size: 3,
                }),
                TreeChange::Renamed(RenamedFile {
                    from: PathBuf::from("b.bin"),
                    to: PathBuf::from("y.bin"),
                    size: 3,
                }),
                TreeChange::Added {
                    path: PathBuf::from("z.bin"),
                    size: 3,
                },
            ]
        );
    }
}
