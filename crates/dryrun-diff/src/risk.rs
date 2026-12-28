//! Deterministic risk-flag detection over structured diff data.

use std::path::PathBuf;

use crate::secrets::detect_secret_in_line;
use crate::text::LineChangeKind;
use crate::tree::{FileContentChange, TreeChange, TreeDiff};
use crate::xlsx::CellValue;

/// Category of risk detected in a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiskKind {
    /// Many files or lines were deleted.
    ManyDeletions,
    /// Spreadsheet formulas were replaced by static values.
    FormulasReplacedByValues,
    /// A file underwent a large rewrite.
    LargeRewrite,
    /// A likely secret or credential was introduced.
    LikelySecret,
}

/// A single risk warning tied to a specific file and reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskFlag {
    /// Risk category.
    pub kind: RiskKind,
    /// Affected file path.
    pub path: PathBuf,
    /// Plain-language explanation naming the file and why it was flagged.
    pub reason: String,
}

/// Thresholds controlling destructive-change risk flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RiskThresholds {
    /// Minimum removed files in one diff to flag bulk deletions.
    pub min_deleted_files: usize,
    /// Minimum deleted lines in a single file to flag many deletions.
    pub min_deleted_lines: usize,
    /// Minimum removed PDF pages in a single file to flag many deletions.
    pub min_deleted_pages: usize,
    /// Minimum changed lines (`added + removed`) in a single file to flag a large rewrite.
    pub min_rewrite_lines: usize,
    /// Minimum changed cells in a single spreadsheet to flag a large rewrite.
    pub min_rewritten_cells: usize,
    /// Minimum byte-size delta on a binary file to flag a large rewrite.
    pub min_binary_delta_bytes: u64,
}

impl Default for RiskThresholds {
    fn default() -> Self {
        Self {
            min_deleted_files: 5,
            min_deleted_lines: 20,
            min_deleted_pages: 5,
            min_rewrite_lines: 50,
            min_rewritten_cells: 25,
            min_binary_delta_bytes: 1024 * 1024,
        }
    }
}

/// Detects risk flags from `diff` using [`RiskThresholds::default`].
pub fn detect_risk_flags(diff: &TreeDiff) -> Vec<RiskFlag> {
    detect_risk_flags_with_thresholds(diff, &RiskThresholds::default())
}

/// Detects risk flags from `diff` using explicit `thresholds`.
pub fn detect_risk_flags_with_thresholds(
    diff: &TreeDiff,
    thresholds: &RiskThresholds,
) -> Vec<RiskFlag> {
    let mut flags = Vec::new();

    let removed_paths: Vec<&PathBuf> = diff
        .changes
        .iter()
        .filter_map(|c| match c {
            TreeChange::Removed { path, .. } => Some(path),
            _ => None,
        })
        .collect();

    if removed_paths.len() >= thresholds.min_deleted_files {
        for path in &removed_paths {
            flags.push(RiskFlag {
                kind: RiskKind::ManyDeletions,
                path: (*path).clone(),
                reason: format!(
                    "File '{}' was deleted as part of a bulk removal ({} files deleted).",
                    path.display(),
                    removed_paths.len()
                ),
            });
        }
    }

    for change in &diff.changes {
        if let TreeChange::Modified { path, change } = change {
            match change {
                FileContentChange::Text(text) => {
                    if text.removed_lines >= thresholds.min_deleted_lines {
                        flags.push(RiskFlag {
                            kind: RiskKind::ManyDeletions,
                            path: path.clone(),
                            reason: format!(
                                "File '{}' has {} deleted lines (threshold: {}).",
                                path.display(),
                                text.removed_lines,
                                thresholds.min_deleted_lines
                            ),
                        });
                    }
                    let total_lines = text.added_lines + text.removed_lines;
                    if text.truncated || total_lines >= thresholds.min_rewrite_lines {
                        let detail = if text.truncated {
                            "line diff exceeded size bounds".to_owned()
                        } else {
                            format!(
                                "{total_lines} changed lines (+{}/-{})",
                                text.added_lines, text.removed_lines
                            )
                        };
                        flags.push(RiskFlag {
                            kind: RiskKind::LargeRewrite,
                            path: path.clone(),
                            reason: format!(
                                "File '{}' underwent a large rewrite ({detail}).",
                                path.display()
                            ),
                        });
                    }
                    for hunk in &text.hunks {
                        for line in &hunk.lines {
                            if line.kind == LineChangeKind::Added
                                && let Some(category) = detect_secret_in_line(&line.content)
                            {
                                let loc = line
                                    .new_line
                                    .map(|n| format!(" at line {n}"))
                                    .unwrap_or_default();
                                flags.push(RiskFlag {
                                    kind: RiskKind::LikelySecret,
                                    path: path.clone(),
                                    reason: format!(
                                        "Likely secret ({category}) added in '{}'{loc}.",
                                        path.display()
                                    ),
                                });
                            }
                        }
                    }
                }
                FileContentChange::Xlsx(xlsx) => {
                    let mut replaced_refs = Vec::new();
                    let mut total_cells = 0usize;

                    for sheet in &xlsx.sheets {
                        total_cells += sheet.cell_diffs.len();
                        for cell in &sheet.cell_diffs {
                            let old_had_formula =
                                cell.old.as_ref().and_then(|c| c.formula.as_ref()).is_some();
                            let new_is_static_value = cell.new.as_ref().is_some_and(|c| {
                                c.formula.is_none() && c.value != CellValue::Empty
                            });
                            if old_had_formula && new_is_static_value {
                                replaced_refs.push(format!("{}!{}", sheet.name, cell.address));
                            }
                            if let Some(new_cell) = &cell.new
                                && let CellValue::Text(text) = &new_cell.value
                                && let Some(category) = detect_secret_in_line(text)
                            {
                                flags.push(RiskFlag {
                                    kind: RiskKind::LikelySecret,
                                    path: path.clone(),
                                    reason: format!(
                                        "Likely secret ({category}) in spreadsheet '{}' at {}!{}.",
                                        path.display(),
                                        sheet.name,
                                        cell.address
                                    ),
                                });
                            }
                        }
                    }

                    if !replaced_refs.is_empty() {
                        let preview: Vec<&str> =
                            replaced_refs.iter().take(5).map(String::as_str).collect();
                        let suffix = if replaced_refs.len() > 5 {
                            format!(", and {} more", replaced_refs.len() - 5)
                        } else {
                            String::new()
                        };
                        flags.push(RiskFlag {
                            kind: RiskKind::FormulasReplacedByValues,
                            path: path.clone(),
                            reason: format!(
                                "Spreadsheet '{}' replaced {} formula(s) with static values ({}{suffix}).",
                                path.display(),
                                replaced_refs.len(),
                                preview.join(", ")
                            ),
                        });
                    }

                    if total_cells >= thresholds.min_rewritten_cells {
                        flags.push(RiskFlag {
                            kind: RiskKind::LargeRewrite,
                            path: path.clone(),
                            reason: format!(
                                "Spreadsheet '{}' underwent a large rewrite ({total_cells} cells changed).",
                                path.display()
                            ),
                        });
                    }
                }
                FileContentChange::Pdf(pdf) => {
                    if let (Some(old_pages), Some(new_pages)) =
                        (pdf.old.page_count, pdf.new.page_count)
                        && old_pages.saturating_sub(new_pages) >= thresholds.min_deleted_pages
                    {
                        flags.push(RiskFlag {
                            kind: RiskKind::ManyDeletions,
                            path: path.clone(),
                            reason: format!(
                                "PDF '{}' lost {} pages ({old_pages} -> {new_pages}).",
                                path.display(),
                                old_pages - new_pages
                            ),
                        });
                    }
                    if let Some(text) = &pdf.text_diff {
                        if text.removed_lines >= thresholds.min_deleted_lines {
                            flags.push(RiskFlag {
                                kind: RiskKind::ManyDeletions,
                                path: path.clone(),
                                reason: format!(
                                    "PDF '{}' has {} deleted extracted lines.",
                                    path.display(),
                                    text.removed_lines
                                ),
                            });
                        }
                        let total = text.added_lines + text.removed_lines;
                        if text.truncated || total >= thresholds.min_rewrite_lines {
                            flags.push(RiskFlag {
                                kind: RiskKind::LargeRewrite,
                                path: path.clone(),
                                reason: format!(
                                    "PDF '{}' underwent a large text rewrite ({total} changed lines).",
                                    path.display()
                                ),
                            });
                        }
                    }
                }
                FileContentChange::Binary(bin) => {
                    if bin.size_delta.unsigned_abs() >= thresholds.min_binary_delta_bytes
                        || (bin.old.size > 0 && bin.new.size == 0)
                    {
                        flags.push(RiskFlag {
                            kind: RiskKind::LargeRewrite,
                            path: path.clone(),
                            reason: format!(
                                "Binary file '{}' changed size significantly ({} -> {} bytes).",
                                path.display(),
                                bin.old.size,
                                bin.new.size
                            ),
                        });
                    }
                }
            }
        }
    }

    flags
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::diff_trees;
    use crate::xlsx::{CellDiff, CellSnapshot, SheetChangeKind, SheetDiff, XlsxDiff};
    use std::collections::BTreeMap;

    #[test]
    fn flags_many_deletions_for_bulk_file_removal_and_line_deletions() {
        let mut old = BTreeMap::new();
        for i in 0..5 {
            old.insert(PathBuf::from(format!("gone_{i}.txt")), b"bye".as_slice());
        }
        let many_lines_old = (0..25).map(|i| format!("line {i}\n")).collect::<String>();
        old.insert(PathBuf::from("big.txt"), many_lines_old.as_bytes());

        let new = BTreeMap::from([(PathBuf::from("big.txt"), b"line 0\n".as_slice())]);

        let diff = diff_trees(&old, &new);
        let flags = detect_risk_flags(&diff);

        let bulk_flags: Vec<_> = flags
            .iter()
            .filter(|f| f.kind == RiskKind::ManyDeletions && f.path != *"big.txt")
            .collect();
        assert_eq!(bulk_flags.len(), 5);
        for flag in bulk_flags {
            let name = flag.path.to_string_lossy();
            assert!(flag.reason.contains(name.as_ref()));
            assert!(flag.reason.contains("deleted"));
        }

        let line_flag = flags
            .iter()
            .find(|f| f.kind == RiskKind::ManyDeletions && f.path == *"big.txt");
        assert!(matches!(
            line_flag,
            Some(f) if f.reason.contains("big.txt") && f.reason.contains("24 deleted lines")
        ));
    }

    #[test]
    fn flags_formulas_replaced_by_static_values() {
        let diff = TreeDiff {
            changes: vec![TreeChange::Modified {
                path: PathBuf::from("budgets/q1.xlsx"),
                change: FileContentChange::Xlsx(XlsxDiff {
                    sheets: vec![SheetDiff {
                        name: "Summary".to_owned(),
                        kind: SheetChangeKind::Modified,
                        cell_diffs: vec![CellDiff {
                            row: 1,
                            col: 1,
                            address: "B2".to_owned(),
                            old: Some(CellSnapshot {
                                value: CellValue::Float(100.0),
                                formula: Some("SUM(A1:A10)".to_owned()),
                            }),
                            new: Some(CellSnapshot {
                                value: CellValue::Float(100.0),
                                formula: None,
                            }),
                        }],
                    }],
                    bytes_differ_without_parsed_diff: false,
                    error: None,
                }),
            }],
        };

        let flags = detect_risk_flags(&diff);
        assert_eq!(flags.len(), 1);
        assert_eq!(flags[0].kind, RiskKind::FormulasReplacedByValues);
        assert_eq!(flags[0].path, PathBuf::from("budgets/q1.xlsx"));
        assert!(flags[0].reason.contains("budgets/q1.xlsx"));
        assert!(flags[0].reason.contains("Summary!B2"));
    }

    #[test]
    fn flags_large_text_rewrites() {
        let old_text = (0..60).map(|i| format!("old {i}\n")).collect::<String>();
        let new_text = (0..60).map(|i| format!("new {i}\n")).collect::<String>();

        let old = BTreeMap::from([(PathBuf::from("report.md"), old_text.as_bytes())]);
        let new = BTreeMap::from([(PathBuf::from("report.md"), new_text.as_bytes())]);

        let diff = diff_trees(&old, &new);
        let flags = detect_risk_flags(&diff);
        assert!(flags.iter().any(|f| {
            f.kind == RiskKind::LargeRewrite
                && f.path == *"report.md"
                && f.reason.contains("report.md")
        }));
    }

    #[test]
    fn flags_likely_secrets_without_exposing_secret_values() {
        let aws_secret = "AKIAIOSFODNN7EXAMPLE";
        let gh_secret = "ghp_1234567890abcdef1234567890abcdef1234";
        let api_secret = "super-secret-value-9876";
        let priv_header = "-----BEGIN RSA PRIVATE KEY-----";

        let old = BTreeMap::from([
            (PathBuf::from("env.txt"), b"PORT=8080\n".as_slice()),
            (
                PathBuf::from("safe.txt"),
                b"api_key = \"placeholder\"\n".as_slice(),
            ),
        ]);
        let new_env = format!(
            "PORT=8080\nAWS_KEY={aws_secret}\nGH_TOKEN={gh_secret}\napi_key = \"{api_secret}\"\n{priv_header}\n"
        );
        let new = BTreeMap::from([
            (PathBuf::from("env.txt"), new_env.as_bytes()),
            (
                PathBuf::from("safe.txt"),
                b"api_key = \"changeme\"\n".as_slice(),
            ),
        ]);

        let diff = diff_trees(&old, &new);
        let summary = crate::summarize_tree_diff(&diff);
        let secret_flags: Vec<_> = summary
            .risk_flags
            .iter()
            .filter(|f| f.kind == RiskKind::LikelySecret)
            .collect();

        assert_eq!(secret_flags.len(), 4);
        let rendered = summary.to_string();
        for secret in [aws_secret, gh_secret, api_secret, priv_header] {
            assert!(
                !rendered.contains(secret),
                "summary must never expose secret value"
            );
        }
        for flag in secret_flags {
            assert_eq!(flag.path, PathBuf::from("env.txt"));
            assert!(flag.reason.contains("env.txt"));
        }
    }
}
