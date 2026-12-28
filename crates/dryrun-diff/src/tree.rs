//! Pure tree-level diffing with exact-content rename detection.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::binary::{
    BinaryFileInfo, BinaryKind, BinarySummary, detect_binary_kind, summarize_binary_change,
};
use crate::limits::DiffLimits;
use crate::pdf::{PdfDiff, diff_pdf_bytes_with_limits};
use crate::text::{TextDiff, diff_text_bytes_with_limits, is_text_bytes};
use crate::xlsx::{XlsxDiff, diff_xlsx_bytes_with_limits};

/// High-level classification of a file's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Valid UTF-8 text without NUL bytes.
    Text,
    /// Binary data with a detected format.
    Binary(BinaryKind),
}

/// Size and type summary of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileInfo {
    /// Whether the file is text or a specific binary format.
    pub kind: FileKind,
    /// File length in bytes.
    pub size: usize,
}

impl FileInfo {
    /// Classifies `bytes` as text or binary with its byte length.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let kind = if is_text_bytes(bytes) {
            FileKind::Text
        } else {
            FileKind::Binary(detect_binary_kind(bytes))
        };
        Self {
            kind,
            size: bytes.len(),
        }
    }
}

/// A file that was moved or renamed without modifying its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamedFile {
    /// Original path in the old tree.
    pub from: PathBuf,
    /// New path in the new tree.
    pub to: PathBuf,
    /// Byte length and type of the identical file content.
    pub info: FileInfo,
}

/// Content-level change for a file that exists at the same path in both trees.
#[derive(Debug, Clone, PartialEq)]
pub enum FileContentChange {
    /// Both old and new versions are valid UTF-8 text.
    Text(TextDiff),
    /// Both old and new versions are XLSX spreadsheets.
    Xlsx(XlsxDiff),
    /// Both old and new versions are PDF documents.
    Pdf(PdfDiff),
    /// At least one version is binary.
    Binary(BinarySummary),
}

/// A single structured change between two file trees.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeChange {
    /// File exists only in the new tree.
    Added { path: PathBuf, info: FileInfo },
    /// File exists only in the old tree.
    Removed { path: PathBuf, info: FileInfo },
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
#[derive(Debug, Clone, PartialEq)]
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
    diff_trees_with_limits(old, new, &DiffLimits::default())
}

/// Computes a structured diff between `old` and `new` with explicit [`DiffLimits`].
pub fn diff_trees_with_limits(
    old: &BTreeMap<PathBuf, &[u8]>,
    new: &BTreeMap<PathBuf, &[u8]>,
    limits: &DiffLimits,
) -> TreeDiff {
    let mut changes = Vec::new();
    let mut removed: Vec<(&PathBuf, &[u8])> = Vec::new();
    let mut added: Vec<(&PathBuf, &[u8])> = Vec::new();

    for (path, &old_bytes) in old {
        match new.get(path) {
            Some(&new_bytes) => {
                if old_bytes != new_bytes {
                    let change = if detect_binary_kind(old_bytes) == BinaryKind::Xlsx
                        && detect_binary_kind(new_bytes) == BinaryKind::Xlsx
                    {
                        FileContentChange::Xlsx(diff_xlsx_bytes_with_limits(
                            old_bytes, new_bytes, limits,
                        ))
                    } else if detect_binary_kind(old_bytes) == BinaryKind::Pdf
                        && detect_binary_kind(new_bytes) == BinaryKind::Pdf
                    {
                        FileContentChange::Pdf(diff_pdf_bytes_with_limits(
                            old_bytes, new_bytes, limits,
                        ))
                    } else if let Some(text_diff) =
                        diff_text_bytes_with_limits(old_bytes, new_bytes, 3, limits)
                    {
                        FileContentChange::Text(text_diff)
                    } else {
                        let summary = summarize_binary_change(old_bytes, new_bytes).unwrap_or(
                            BinarySummary {
                                old: BinaryFileInfo {
                                    kind: BinaryKind::Unknown,
                                    size: old_bytes.len(),
                                },
                                new: BinaryFileInfo {
                                    kind: BinaryKind::Unknown,
                                    size: new_bytes.len(),
                                },
                                size_delta: 0,
                            },
                        );
                        FileContentChange::Binary(summary)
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
                        info: FileInfo::from_bytes(new_bytes),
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
                info: FileInfo::from_bytes(bytes),
            });
        }
    }

    for (idx, (path, bytes)) in added.into_iter().enumerate() {
        if !matched_added[idx] {
            changes.push(TreeChange::Added {
                path: path.clone(),
                info: FileInfo::from_bytes(bytes),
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
                info: FileInfo {
                    kind: FileKind::Text,
                    size: 12,
                },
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
                    info: FileInfo {
                        kind: FileKind::Text,
                        size: 5,
                    },
                },
                TreeChange::Added {
                    path: PathBuf::from("b.txt"),
                    info: FileInfo {
                        kind: FileKind::Text,
                        size: 4,
                    },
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
                    info: FileInfo {
                        kind: FileKind::Binary(BinaryKind::Unknown),
                        size: 3,
                    },
                }),
                TreeChange::Renamed(RenamedFile {
                    from: PathBuf::from("b.bin"),
                    to: PathBuf::from("y.bin"),
                    info: FileInfo {
                        kind: FileKind::Binary(BinaryKind::Unknown),
                        size: 3,
                    },
                }),
                TreeChange::Added {
                    path: PathBuf::from("z.bin"),
                    info: FileInfo {
                        kind: FileKind::Binary(BinaryKind::Unknown),
                        size: 3,
                    },
                },
            ]
        );
    }

    #[test]
    fn summarizes_binary_add_remove_and_modify_in_tree_diff() {
        let old = BTreeMap::from([
            (PathBuf::from("logo.png"), b"\x89PNG\r\n\x1a\nv1".as_slice()),
            (PathBuf::from("old.png"), b"\x89PNG\r\n\x1a\n1".as_slice()),
        ]);
        let new = BTreeMap::from([
            (
                PathBuf::from("logo.png"),
                b"\x89PNG\r\n\x1a\nv2-longer".as_slice(),
            ),
            (
                PathBuf::from("sheet.xlsx"),
                b"PK\x03\x04xl/workbook.xml".as_slice(),
            ),
        ]);

        let diff = diff_trees(&old, &new);
        assert_eq!(
            diff.changes,
            vec![
                TreeChange::Modified {
                    path: PathBuf::from("logo.png"),
                    change: FileContentChange::Binary(BinarySummary {
                        old: BinaryFileInfo {
                            kind: BinaryKind::Png,
                            size: 10,
                        },
                        new: BinaryFileInfo {
                            kind: BinaryKind::Png,
                            size: 17,
                        },
                        size_delta: 7,
                    }),
                },
                TreeChange::Removed {
                    path: PathBuf::from("old.png"),
                    info: FileInfo {
                        kind: FileKind::Binary(BinaryKind::Png),
                        size: 9,
                    },
                },
                TreeChange::Added {
                    path: PathBuf::from("sheet.xlsx"),
                    info: FileInfo {
                        kind: FileKind::Binary(BinaryKind::Xlsx),
                        size: 19,
                    },
                },
            ]
        );
    }
}
