//! Plain-language summaries built strictly from structured diff data.

use std::fmt;
use std::path::PathBuf;

use crate::binary::BinarySummary;
use crate::pdf::{PdfDiff, PdfTextStatus};
use crate::risk::{RiskFlag, detect_risk_flags};
use crate::tree::{FileContentChange, FileInfo, FileKind, TreeChange, TreeDiff};
use crate::xlsx::{SheetChangeKind, XlsxDiff};

/// A plain-language description of a single file change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSummaryLine {
    /// Primary path of the affected file.
    pub path: PathBuf,
    /// Human-readable description derived from the structured diff.
    pub description: String,
}

/// Complete plain-language summary of a [`TreeDiff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffSummary {
    /// Short one-line overview of the diff.
    pub headline: String,
    /// Number of added files.
    pub added_files: usize,
    /// Number of removed files.
    pub removed_files: usize,
    /// Number of modified files.
    pub modified_files: usize,
    /// Number of renamed files.
    pub renamed_files: usize,
    /// Per-file plain-language descriptions.
    pub items: Vec<FileSummaryLine>,
    /// Risk flags detected from the diff data.
    pub risk_flags: Vec<RiskFlag>,
}

impl fmt::Display for DiffSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.headline)?;
        for item in &self.items {
            writeln!(f, "- {}", item.description)?;
        }
        if !self.risk_flags.is_empty() {
            writeln!(f, "Risk flags:")?;
            for flag in &self.risk_flags {
                writeln!(f, "! {}", flag.reason)?;
            }
        }
        Ok(())
    }
}

/// Builds a deterministic plain-language summary from `diff` data alone.
pub fn summarize_tree_diff(diff: &TreeDiff) -> DiffSummary {
    let mut added_files = 0usize;
    let mut removed_files = 0usize;
    let mut modified_files = 0usize;
    let mut renamed_files = 0usize;
    let mut items = Vec::with_capacity(diff.changes.len());

    for change in &diff.changes {
        match change {
            TreeChange::Added { path, info } => {
                added_files += 1;
                items.push(FileSummaryLine {
                    path: path.clone(),
                    description: format!(
                        "Added {} '{}' ({}).",
                        describe_file_kind(info),
                        path.display(),
                        format_bytes(info.size)
                    ),
                });
            }
            TreeChange::Removed { path, info } => {
                removed_files += 1;
                items.push(FileSummaryLine {
                    path: path.clone(),
                    description: format!(
                        "Removed {} '{}' ({}).",
                        describe_file_kind(info),
                        path.display(),
                        format_bytes(info.size)
                    ),
                });
            }
            TreeChange::Renamed(renamed) => {
                renamed_files += 1;
                items.push(FileSummaryLine {
                    path: renamed.to.clone(),
                    description: format!(
                        "Renamed '{}' to '{}' ({}, identical content).",
                        renamed.from.display(),
                        renamed.to.display(),
                        format_bytes(renamed.info.size)
                    ),
                });
            }
            TreeChange::Modified { path, change } => {
                modified_files += 1;
                items.push(FileSummaryLine {
                    path: path.clone(),
                    description: describe_modified_file(path, change),
                });
            }
        }
    }

    let total = added_files + removed_files + modified_files + renamed_files;
    let headline = if total == 0 {
        "No changes.".to_owned()
    } else {
        let mut parts = Vec::new();
        if added_files > 0 {
            parts.push(format!("{added_files} added"));
        }
        if modified_files > 0 {
            parts.push(format!("{modified_files} modified"));
        }
        if removed_files > 0 {
            parts.push(format!("{removed_files} removed"));
        }
        if renamed_files > 0 {
            parts.push(format!("{renamed_files} renamed"));
        }
        let noun = if total == 1 { "file" } else { "files" };
        format!("{total} {noun} changed: {}.", parts.join(", "))
    };

    let risk_flags = detect_risk_flags(diff);

    DiffSummary {
        headline,
        added_files,
        removed_files,
        modified_files,
        renamed_files,
        items,
        risk_flags,
    }
}

fn describe_file_kind(info: &FileInfo) -> String {
    match info.kind {
        FileKind::Text => "text file".to_owned(),
        FileKind::Binary(kind) => format!("{kind} file"),
    }
}

fn describe_modified_file(path: &std::path::Path, change: &FileContentChange) -> String {
    match change {
        FileContentChange::Text(text) => {
            if text.truncated {
                format!(
                    "Modified text file '{}' (line diff truncated due to size limits).",
                    path.display()
                )
            } else {
                format!(
                    "Modified text file '{}' (+{} added, -{} removed lines).",
                    path.display(),
                    text.added_lines,
                    text.removed_lines
                )
            }
        }
        FileContentChange::Xlsx(xlsx) => describe_xlsx(path, xlsx),
        FileContentChange::Pdf(pdf) => describe_pdf(path, pdf),
        FileContentChange::Binary(bin) => describe_binary(path, bin),
    }
}

fn describe_xlsx(path: &std::path::Path, xlsx: &XlsxDiff) -> String {
    if let Some(err) = &xlsx.error {
        return format!(
            "Modified spreadsheet '{}' (could not parse: {err}).",
            path.display()
        );
    }
    if xlsx.bytes_differ_without_parsed_diff {
        return format!(
            "Modified spreadsheet '{}' (raw bytes changed; cell values and formulas unchanged).",
            path.display()
        );
    }

    let added_sheets = xlsx
        .sheets
        .iter()
        .filter(|s| s.kind == SheetChangeKind::Added)
        .count();
    let removed_sheets = xlsx
        .sheets
        .iter()
        .filter(|s| s.kind == SheetChangeKind::Removed)
        .count();
    let changed_cells: usize = xlsx.sheets.iter().map(|s| s.cell_diffs.len()).sum();

    format!(
        "Modified spreadsheet '{}' ({} sheet(s) affected: {} added, {} removed; {} cell(s) changed).",
        path.display(),
        xlsx.sheets.len(),
        added_sheets,
        removed_sheets,
        changed_cells
    )
}

fn describe_pdf(path: &std::path::Path, pdf: &PdfDiff) -> String {
    let page_part = match (pdf.old.page_count, pdf.new.page_count) {
        (Some(o), Some(n)) if o != n => format!("{o} -> {n} pages"),
        (Some(n), Some(_)) => format!("{n} page(s)"),
        _ => "unknown page count".to_owned(),
    };

    if let Some(text_diff) = &pdf.text_diff
        && !text_diff.is_empty()
    {
        return format!(
            "Modified PDF '{}' ({page_part}; +{} added, -{} removed extracted lines).",
            path.display(),
            text_diff.added_lines,
            text_diff.removed_lines
        );
    }

    match (&pdf.old.text_status, &pdf.new.text_status) {
        (_, PdfTextStatus::Failed { reason }) | (PdfTextStatus::Failed { reason }, _) => {
            format!("Modified PDF '{}' ({page_part}; {reason}).", path.display())
        }
        (_, PdfTextStatus::EmptyOrUnextractable { reason })
        | (PdfTextStatus::EmptyOrUnextractable { reason }, _) => {
            format!("Modified PDF '{}' ({page_part}; {reason}).", path.display())
        }
        _ => format!(
            "Modified PDF '{}' ({page_part}; raw bytes changed with identical extracted text).",
            path.display()
        ),
    }
}

fn describe_binary(path: &std::path::Path, bin: &BinarySummary) -> String {
    let delta_str = if bin.size_delta > 0 {
        format!("+{} bytes", bin.size_delta)
    } else {
        format!("{} bytes", bin.size_delta)
    };
    format!(
        "Modified {} file '{}' ({} -> {}, {delta_str}).",
        bin.new.kind,
        path.display(),
        format_bytes(bin.old.size),
        format_bytes(bin.new.size)
    )
}

fn format_bytes(size: usize) -> String {
    if size == 1 {
        "1 byte".to_owned()
    } else {
        format!("{size} bytes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::diff_trees;
    use std::collections::BTreeMap;

    #[test]
    fn summarizes_empty_tree_diff() {
        let empty = BTreeMap::new();
        let diff = diff_trees(&empty, &empty);
        let summary = summarize_tree_diff(&diff);
        assert_eq!(summary.headline, "No changes.");
        assert!(summary.items.is_empty());
    }

    #[test]
    fn summarizes_added_removed_renamed_and_modified_files() {
        let old = BTreeMap::from([
            (PathBuf::from("notes.txt"), b"line1\nline2\n".as_slice()),
            (PathBuf::from("move.txt"), b"same-content".as_slice()),
            (PathBuf::from("gone.png"), b"\x89PNG\r\n\x1a\n1".as_slice()),
        ]);
        let new = BTreeMap::from([
            (
                PathBuf::from("notes.txt"),
                b"line1\nline2-edited\nline3\n".as_slice(),
            ),
            (
                PathBuf::from("archive/move.txt"),
                b"same-content".as_slice(),
            ),
            (PathBuf::from("new.txt"), b"hello".as_slice()),
        ]);

        let diff = diff_trees(&old, &new);
        let summary = summarize_tree_diff(&diff);

        assert_eq!(
            summary.headline,
            "4 files changed: 1 added, 1 modified, 1 removed, 1 renamed."
        );
        assert_eq!(summary.added_files, 1);
        assert_eq!(summary.modified_files, 1);
        assert_eq!(summary.removed_files, 1);
        assert_eq!(summary.renamed_files, 1);

        let rendered = summary.to_string();
        assert!(rendered.contains("Removed png file 'gone.png' (9 bytes)."));
        assert!(rendered.contains("Renamed 'move.txt' to 'archive/move.txt'"));
        assert!(rendered.contains("Added text file 'new.txt' (5 bytes)."));
        assert!(rendered.contains("Modified text file 'notes.txt' (+2 added, -1 removed lines)."));
    }
}
