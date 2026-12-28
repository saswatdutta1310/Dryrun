//! Line-level diffing for UTF-8 text byte slices.

use crate::binary::{BinaryKind, detect_binary_kind};
use crate::limits::DiffLimits;

/// Classification of a single line within a [`TextHunk`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineChangeKind {
    /// Line is unchanged and shown as surrounding context.
    Context,
    /// Line was added in the new version.
    Added,
    /// Line was removed from the old version.
    Removed,
}

/// A single line entry in a [`TextHunk`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    /// Whether this line is context, added, or removed.
    pub kind: LineChangeKind,
    /// 1-based line number in the old text, if applicable.
    pub old_line: Option<usize>,
    /// 1-based line number in the new text, if applicable.
    pub new_line: Option<usize>,
    /// Line text without the trailing newline character.
    pub content: String,
}

/// A contiguous group of changes with surrounding context lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextHunk {
    /// 1-based starting line in the old text (0 when the old file is empty).
    pub old_start: usize,
    /// Number of old-text lines covered by this hunk.
    pub old_count: usize,
    /// 1-based starting line in the new text (0 when the new file is empty).
    pub new_start: usize,
    /// Number of new-text lines covered by this hunk.
    pub new_count: usize,
    /// Ordered lines in this hunk.
    pub lines: Vec<DiffLine>,
}

/// Structured line diff between two text byte slices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDiff {
    /// Unified-style hunks of changes and context.
    pub hunks: Vec<TextHunk>,
    /// Total number of added lines across all hunks.
    pub added_lines: usize,
    /// Total number of removed lines across all hunks.
    pub removed_lines: usize,
    /// `true` when the input exceeded [`DiffLimits`] and line-level LCS was skipped.
    pub truncated: bool,
}

impl TextDiff {
    /// Returns `true` when there are no added, removed, or truncated changes.
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty() && !self.truncated
    }
}

/// Returns `true` if `bytes` is valid UTF-8 without NUL bytes and not a known binary format.
pub fn is_text_bytes(bytes: &[u8]) -> bool {
    !bytes.contains(&0)
        && std::str::from_utf8(bytes).is_ok()
        && detect_binary_kind(bytes) == BinaryKind::Unknown
}

/// Computes a structured line diff between `old` and `new` with 3 lines of context.
///
/// Returns `None` if either `old` or `new` is not valid text according to [`is_text_bytes`].
pub fn diff_text_bytes(old: &[u8], new: &[u8]) -> Option<TextDiff> {
    diff_text_bytes_with_context(old, new, 3)
}

/// Computes a structured line diff between `old` and `new` with `context_lines` of context.
///
/// Returns `None` if either `old` or `new` is not valid text according to [`is_text_bytes`].
pub fn diff_text_bytes_with_context(
    old: &[u8],
    new: &[u8],
    context_lines: usize,
) -> Option<TextDiff> {
    diff_text_bytes_with_limits(old, new, context_lines, &DiffLimits::default())
}

/// Computes a structured line diff between `old` and `new`, bounded by `limits`.
///
/// Returns `None` if either `old` or `new` is not valid text according to [`is_text_bytes`].
pub fn diff_text_bytes_with_limits(
    old: &[u8],
    new: &[u8],
    context_lines: usize,
    limits: &DiffLimits,
) -> Option<TextDiff> {
    if !is_text_bytes(old) || !is_text_bytes(new) {
        return None;
    }

    if old == new {
        return Some(TextDiff {
            hunks: Vec::new(),
            added_lines: 0,
            removed_lines: 0,
            truncated: false,
        });
    }

    if old.len() > limits.max_file_bytes || new.len() > limits.max_file_bytes {
        return Some(TextDiff {
            hunks: Vec::new(),
            added_lines: 0,
            removed_lines: 0,
            truncated: true,
        });
    }

    let old_str = std::str::from_utf8(old).ok()?;
    let new_str = std::str::from_utf8(new).ok()?;

    let old_lines = split_lines(old_str);
    let new_lines = split_lines(new_str);

    let prefix_len = old_lines
        .iter()
        .zip(new_lines.iter())
        .take_while(|(a, b)| a == b)
        .count();

    let suffix_len = old_lines[prefix_len..]
        .iter()
        .rev()
        .zip(new_lines[prefix_len..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();

    let old_mid = &old_lines[prefix_len..old_lines.len() - suffix_len];
    let new_mid = &new_lines[prefix_len..new_lines.len() - suffix_len];

    if old_mid.len() > limits.max_text_lines || new_mid.len() > limits.max_text_lines {
        return Some(TextDiff {
            hunks: Vec::new(),
            added_lines: new_mid.len(),
            removed_lines: old_mid.len(),
            truncated: true,
        });
    }

    let mut ops = Vec::with_capacity(old_lines.len() + new_lines.len());
    for (idx, line) in old_lines[..prefix_len].iter().enumerate() {
        ops.push(DiffLine {
            kind: LineChangeKind::Context,
            old_line: Some(idx + 1),
            new_line: Some(idx + 1),
            content: (*line).to_owned(),
        });
    }

    let mid_ops = compute_lcs_ops(old_mid, new_mid, prefix_len);
    ops.extend(mid_ops);

    let old_suffix_start = old_lines.len() - suffix_len;
    let new_suffix_start = new_lines.len() - suffix_len;
    for (offset, line) in old_lines[old_suffix_start..].iter().enumerate() {
        ops.push(DiffLine {
            kind: LineChangeKind::Context,
            old_line: Some(old_suffix_start + offset + 1),
            new_line: Some(new_suffix_start + offset + 1),
            content: (*line).to_owned(),
        });
    }

    let mut added_lines = 0usize;
    let mut removed_lines = 0usize;
    for op in &ops {
        match op.kind {
            LineChangeKind::Added => added_lines += 1,
            LineChangeKind::Removed => removed_lines += 1,
            LineChangeKind::Context => {}
        }
    }

    let hunks = group_into_hunks(&ops, context_lines);
    Some(TextDiff {
        hunks,
        added_lines,
        removed_lines,
        truncated: false,
    })
}

fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.lines().collect()
}

fn compute_lcs_ops(old: &[&str], new: &[&str], line_offset: usize) -> Vec<DiffLine> {
    let n = old.len();
    let m = new.len();

    // DP table of LCS lengths from the suffix `(i, j)`.
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old[i] == new[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut ops = Vec::with_capacity(n + m);
    let mut i = 0usize;
    let mut j = 0usize;

    while i < n && j < m {
        if old[i] == new[j] {
            ops.push(DiffLine {
                kind: LineChangeKind::Context,
                old_line: Some(line_offset + i + 1),
                new_line: Some(line_offset + j + 1),
                content: old[i].to_owned(),
            });
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            ops.push(DiffLine {
                kind: LineChangeKind::Removed,
                old_line: Some(line_offset + i + 1),
                new_line: None,
                content: old[i].to_owned(),
            });
            i += 1;
        } else {
            ops.push(DiffLine {
                kind: LineChangeKind::Added,
                old_line: None,
                new_line: Some(line_offset + j + 1),
                content: new[j].to_owned(),
            });
            j += 1;
        }
    }

    while i < n {
        ops.push(DiffLine {
            kind: LineChangeKind::Removed,
            old_line: Some(line_offset + i + 1),
            new_line: None,
            content: old[i].to_owned(),
        });
        i += 1;
    }

    while j < m {
        ops.push(DiffLine {
            kind: LineChangeKind::Added,
            old_line: None,
            new_line: Some(line_offset + j + 1),
            content: new[j].to_owned(),
        });
        j += 1;
    }

    ops
}

fn group_into_hunks(ops: &[DiffLine], context_lines: usize) -> Vec<TextHunk> {
    let change_indices: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, line)| match line.kind {
            LineChangeKind::Context => None,
            LineChangeKind::Added | LineChangeKind::Removed => Some(idx),
        })
        .collect();

    if change_indices.is_empty() {
        return Vec::new();
    }

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for idx in change_indices {
        let start = idx.saturating_sub(context_lines);
        let end = (idx + context_lines + 1).min(ops.len());
        if let Some((_, prev_end)) = ranges.last_mut()
            && start <= *prev_end
        {
            *prev_end = (*prev_end).max(end);
        } else {
            ranges.push((start, end));
        }
    }

    ranges
        .into_iter()
        .map(|(start, end)| build_hunk(&ops[start..end]))
        .collect()
}

fn build_hunk(slice: &[DiffLine]) -> TextHunk {
    let old_count = slice.iter().filter(|l| l.old_line.is_some()).count();
    let new_count = slice.iter().filter(|l| l.new_line.is_some()).count();
    let old_start = slice.iter().find_map(|l| l.old_line).unwrap_or(0);
    let new_start = slice.iter().find_map(|l| l.new_line).unwrap_or(0);

    TextHunk {
        old_start,
        old_count,
        new_start,
        new_count,
        lines: slice.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_text_produces_empty_diff() {
        let data = b"alpha\nbeta\ngamma\n";
        let diff = diff_text_bytes(data, data);
        assert!(matches!(diff, Some(ref d) if d.is_empty()));
    }

    #[test]
    fn computes_added_removed_and_context_lines() {
        let old = b"one\ntwo\nthree\nfour\nfive\n";
        let new = b"one\ntwo-updated\nthree\nfour\nfive\nsix\n";

        let Some(diff) = diff_text_bytes_with_context(old, new, 1) else {
            panic!("expected valid text diff");
        };

        assert_eq!(diff.added_lines, 2);
        assert_eq!(diff.removed_lines, 1);
        assert_eq!(diff.hunks.len(), 2);

        let first = &diff.hunks[0];
        assert_eq!(first.old_start, 1);
        assert_eq!(first.old_count, 3);
        assert_eq!(first.new_start, 1);
        assert_eq!(first.new_count, 3);
        assert_eq!(
            first.lines,
            vec![
                DiffLine {
                    kind: LineChangeKind::Context,
                    old_line: Some(1),
                    new_line: Some(1),
                    content: "one".to_owned(),
                },
                DiffLine {
                    kind: LineChangeKind::Removed,
                    old_line: Some(2),
                    new_line: None,
                    content: "two".to_owned(),
                },
                DiffLine {
                    kind: LineChangeKind::Added,
                    old_line: None,
                    new_line: Some(2),
                    content: "two-updated".to_owned(),
                },
                DiffLine {
                    kind: LineChangeKind::Context,
                    old_line: Some(3),
                    new_line: Some(3),
                    content: "three".to_owned(),
                },
            ]
        );

        let second = &diff.hunks[1];
        assert_eq!(second.old_start, 5);
        assert_eq!(second.old_count, 1);
        assert_eq!(second.new_start, 5);
        assert_eq!(second.new_count, 2);
    }

    #[test]
    fn handles_empty_to_nonempty_and_nonempty_to_empty() {
        let Some(added) = diff_text_bytes(b"", b"hello\nworld\n") else {
            panic!("expected valid text diff");
        };
        assert_eq!(added.added_lines, 2);
        assert_eq!(added.removed_lines, 0);
        assert_eq!(added.hunks[0].old_start, 0);
        assert_eq!(added.hunks[0].new_start, 1);

        let Some(removed) = diff_text_bytes(b"hello\n", b"") else {
            panic!("expected valid text diff");
        };
        assert_eq!(removed.added_lines, 0);
        assert_eq!(removed.removed_lines, 1);
        assert_eq!(removed.hunks[0].old_start, 1);
        assert_eq!(removed.hunks[0].new_start, 0);
    }

    #[test]
    fn rejects_binary_bytes_with_nul_or_invalid_utf8() {
        assert!(!is_text_bytes(b"abc\x00def"));
        assert!(!is_text_bytes(&[0xFF, 0xFE, 0x00]));
        assert!(diff_text_bytes(b"hello", b"hello\x00").is_none());
        assert!(diff_text_bytes(&[0xFF], b"hello").is_none());
    }

    #[test]
    fn bounds_large_text_without_oom() {
        let old = "a\nb\nc\nd\ne\nf\n".as_bytes();
        let new = "a\nx\ny\nz\nw\nf\n".as_bytes();
        let tight_lines = DiffLimits {
            max_text_lines: 2,
            ..DiffLimits::default()
        };
        let Some(diff) = diff_text_bytes_with_limits(old, new, 1, &tight_lines) else {
            panic!("expected bounded text diff");
        };
        assert!(diff.truncated);
        assert!(!diff.is_empty());

        let tight_bytes = DiffLimits {
            max_file_bytes: 4,
            ..DiffLimits::default()
        };
        let Some(byte_diff) = diff_text_bytes_with_limits(old, new, 1, &tight_bytes) else {
            panic!("expected bounded text diff");
        };
        assert!(byte_diff.truncated);
        assert!(!byte_diff.is_empty());
    }
}
