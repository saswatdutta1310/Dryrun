//! Output formatting helpers and review card rendering.

use std::collections::BTreeMap;
use std::path::PathBuf;

use dryrun_api::{Change, CommitReport, Error, ReadView, ShadowEngine, TxId, TxRecord, TxStatus};
use dryrun_diff::{
    CellSnapshot, CellValue, DiffSummary, FileContentChange, LineChangeKind, PdfDiff,
    PdfTextStatus, RiskFlag, RiskKind, SheetChangeKind, TextDiff, TreeChange, TreeDiff, XlsxDiff,
    detect_secrets_in_bytes, diff_trees, summarize_tree_diff,
};

use crate::cli::OutputConfig;

/// Structured review card data for a transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewCard {
    pub tx: TxId,
    pub summary: DiffSummary,
    pub tree_diff: TreeDiff,
    pub risk_flags: Vec<RiskFlag>,
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub renamed: Vec<(String, String)>,
    pub deleted: Vec<String>,
}

/// Builds a [`ReviewCard`] from `engine` for transaction `tx`.
pub fn build_review_card(engine: &dyn ShadowEngine, tx: TxId) -> Result<ReviewCard, Error> {
    let changes = engine.changes(tx)?;
    let mut old_blobs: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    let mut new_blobs: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();

    let mut added = Vec::new();
    let mut modified = Vec::new();
    let mut renamed = Vec::new();
    let mut deleted = Vec::new();
    let mut extra_secret_flags = Vec::new();

    for change in &changes {
        match change {
            Change::Added { path } => {
                added.push(path.as_str().to_owned());
                let bytes = engine.read(tx, path, ReadView::Shadow)?;
                let pb = PathBuf::from(path.as_str());
                extra_secret_flags.extend(detect_secrets_in_bytes(&pb, &bytes));
                new_blobs.insert(pb, bytes);
            }
            Change::Modified { path } => {
                modified.push(path.as_str().to_owned());
                let old_bytes = engine.read(tx, path, ReadView::Original)?;
                let new_bytes = engine.read(tx, path, ReadView::Shadow)?;
                let pb = PathBuf::from(path.as_str());
                old_blobs.insert(pb.clone(), old_bytes);
                new_blobs.insert(pb, new_bytes);
            }
            Change::Deleted { path } => {
                deleted.push(path.as_str().to_owned());
                let old_bytes = engine.read(tx, path, ReadView::Original)?;
                old_blobs.insert(PathBuf::from(path.as_str()), old_bytes);
            }
            Change::Renamed { from, to } => {
                renamed.push((from.as_str().to_owned(), to.as_str().to_owned()));
                let old_bytes = engine.read(tx, from, ReadView::Original)?;
                let new_bytes = engine.read(tx, to, ReadView::Shadow)?;
                old_blobs.insert(PathBuf::from(from.as_str()), old_bytes);
                new_blobs.insert(PathBuf::from(to.as_str()), new_bytes);
            }
        }
    }

    let old_refs: BTreeMap<PathBuf, &[u8]> = old_blobs
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let new_refs: BTreeMap<PathBuf, &[u8]> = new_blobs
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();

    let tree_diff = diff_trees(&old_refs, &new_refs);
    let summary = summarize_tree_diff(&tree_diff);

    let mut risk_flags = summary.risk_flags.clone();
    risk_flags.extend(extra_secret_flags);

    Ok(ReviewCard {
        tx,
        summary,
        tree_diff,
        risk_flags,
        added,
        modified,
        renamed,
        deleted,
    })
}

/// Renders a [`ReviewCard`] with Summary first, then Risk Flags, then Files grouped by action.
#[must_use]
pub fn render_review_card(card: &ReviewCard, config: &OutputConfig) -> String {
    if config.json {
        return render_review_card_json(card);
    }

    let mut out = String::new();
    out.push_str(&paint(
        &format!("=== Review Card: {} ===", card.tx),
        "1",
        config,
    ));
    out.push('\n');

    // 1. Summary
    out.push_str(&paint("Summary:", "1", config));
    out.push('\n');
    out.push_str(&format!("  {}\n", card.summary.headline));
    for item in &card.summary.items {
        out.push_str(&format!("  - {}\n", item.description));
    }

    // 2. Risk flags
    out.push_str(&paint("Risk Flags:", "1", config));
    out.push('\n');
    if card.risk_flags.is_empty() {
        out.push_str("  [NONE] No risk flags detected.\n");
    } else {
        for flag in &card.risk_flags {
            let tag = risk_kind_tag(flag.kind);
            let badge = paint(&format!("[RISK: {tag}]"), "33;1", config);
            out.push_str(&format!("  {badge} {}\n", flag.reason));
        }
    }

    // 3. Files grouped by action
    out.push_str(&paint("Changes by Action:", "1", config));
    out.push('\n');
    if card.added.is_empty()
        && card.modified.is_empty()
        && card.renamed.is_empty()
        && card.deleted.is_empty()
    {
        out.push_str("  (no file changes)\n");
        return out;
    }

    if !card.added.is_empty() {
        out.push_str(&format!("  Added ({}):\n", card.added.len()));
        for path in &card.added {
            let marker = paint("[+]", "32", config);
            out.push_str(&format!("    {marker} {path}\n"));
        }
    }
    if !card.modified.is_empty() {
        out.push_str(&format!("  Modified ({}):\n", card.modified.len()));
        for path in &card.modified {
            let marker = paint("[~]", "33", config);
            out.push_str(&format!("    {marker} {path}\n"));
        }
    }
    if !card.renamed.is_empty() {
        out.push_str(&format!("  Renamed ({}):\n", card.renamed.len()));
        for (from, to) in &card.renamed {
            let marker = paint("[R]", "36", config);
            out.push_str(&format!("    {marker} {from} -> {to}\n"));
        }
    }
    if !card.deleted.is_empty() {
        out.push_str(&format!("  Deleted ({}):\n", card.deleted.len()));
        for path in &card.deleted {
            let marker = paint("[-]", "31", config);
            out.push_str(&format!("    {marker} {path}\n"));
        }
    }

    render_document_diffs(&card.tree_diff, config, &mut out);
    out
}

fn render_document_diffs(tree_diff: &TreeDiff, config: &OutputConfig, out: &mut String) {
    let modified: Vec<(&std::path::Path, &FileContentChange)> = tree_diff
        .changes
        .iter()
        .filter_map(|c| match c {
            TreeChange::Modified { path, change } => Some((path.as_path(), change)),
            _ => None,
        })
        .collect();

    if modified.is_empty() {
        return;
    }

    out.push_str(&paint("Document Diffs:", "1", config));
    out.push('\n');

    for (path, change) in modified {
        out.push_str(&format!("  --- {} ---\n", path.display()));
        match change {
            FileContentChange::Text(text) => render_text_diff_lines(text, config, out),
            FileContentChange::Xlsx(xlsx) => render_xlsx_diff_lines(xlsx, out),
            FileContentChange::Pdf(pdf) => render_pdf_diff_lines(pdf, config, out),
            FileContentChange::Binary(bin) => {
                let delta = if bin.size_delta > 0 {
                    format!("+{}", bin.size_delta)
                } else {
                    bin.size_delta.to_string()
                };
                out.push_str(&format!(
                    "    [BINARY: {}] {} -> {} bytes ({delta} bytes)\n",
                    bin.new.kind, bin.old.size, bin.new.size
                ));
            }
        }
    }
}

fn render_text_diff_lines(text: &TextDiff, config: &OutputConfig, out: &mut String) {
    if text.truncated {
        out.push_str("    [TRUNCATED] Line diff exceeded size bounds.\n");
        return;
    }
    for hunk in &text.hunks {
        out.push_str(&format!(
            "    @@ -{},{} +{},{} @@\n",
            hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
        ));
        for line in &hunk.lines {
            match line.kind {
                LineChangeKind::Context => {
                    out.push_str(&format!("      {}\n", line.content));
                }
                LineChangeKind::Removed => {
                    let marker = paint("-", "31", config);
                    out.push_str(&format!("    {marker} {}\n", line.content));
                }
                LineChangeKind::Added => {
                    let marker = paint("+", "32", config);
                    let display_line = if detect_secrets_in_bytes(
                        std::path::Path::new("line"),
                        line.content.as_bytes(),
                    )
                    .is_empty()
                    {
                        line.content.as_str()
                    } else {
                        "[REDACTED: likely secret]"
                    };
                    out.push_str(&format!("    {marker} {display_line}\n"));
                }
            }
        }
    }
}

fn render_xlsx_diff_lines(xlsx: &XlsxDiff, out: &mut String) {
    if let Some(err) = &xlsx.error {
        out.push_str(&format!("    [ERROR] {err}\n"));
        return;
    }
    if xlsx.bytes_differ_without_parsed_diff {
        out.push_str("    [NOTE] Raw bytes differ; cell values and formulas are identical.\n");
        return;
    }
    for sheet in &xlsx.sheets {
        let kind = match sheet.kind {
            SheetChangeKind::Added => "added",
            SheetChangeKind::Removed => "removed",
            SheetChangeKind::Modified => "modified",
        };
        out.push_str(&format!("    Sheet '{}' ({kind}):\n", sheet.name));
        for cell in &sheet.cell_diffs {
            let old_str = cell
                .old
                .as_ref()
                .map_or_else(|| "<empty>".to_owned(), format_cell_snapshot);
            let new_str = cell
                .new
                .as_ref()
                .map_or_else(|| "<empty>".to_owned(), format_cell_snapshot);
            out.push_str(&format!("      {}: {old_str} -> {new_str}\n", cell.address));
        }
    }
}

fn format_cell_snapshot(cell: &CellSnapshot) -> String {
    let val = match &cell.value {
        CellValue::Empty => "<empty>".to_owned(),
        CellValue::Int(v) => v.to_string(),
        CellValue::Float(v) => v.to_string(),
        CellValue::Text(s) => format!("\"{s}\""),
        CellValue::Bool(b) => b.to_string(),
        CellValue::DateTime(s) | CellValue::Error(s) => s.clone(),
    };
    match &cell.formula {
        Some(f) => format!("{val} (formula: ={f})"),
        None => val,
    }
}

fn render_pdf_diff_lines(pdf: &PdfDiff, config: &OutputConfig, out: &mut String) {
    out.push_str(&format!(
        "    Pages: {} -> {}\n",
        pdf.old
            .page_count
            .map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
        pdf.new
            .page_count
            .map_or_else(|| "unknown".to_owned(), |n| n.to_string())
    ));
    for (label, status) in [("Old", &pdf.old.text_status), ("New", &pdf.new.text_status)] {
        match status {
            PdfTextStatus::Extracted => {}
            PdfTextStatus::EmptyOrUnextractable { reason } | PdfTextStatus::Failed { reason } => {
                out.push_str(&format!("    {label} text: {reason}\n"));
            }
        }
    }
    if let Some(text) = &pdf.text_diff
        && !text.is_empty()
    {
        render_text_diff_lines(text, config, out);
    } else if pdf.bytes_differ_without_extracted_diff {
        out.push_str("    [NOTE] Raw PDF bytes differ without extracted text/page changes.\n");
    }
}

pub fn render_begin(tx: TxId, config: &OutputConfig) -> String {
    if config.json {
        return format!(
            "{{\"ok\":true,\"command\":\"begin\",\"tx\":{}}}",
            json_str(&tx.to_string())
        );
    }
    let tag = paint("[OK]", "32;1", config);
    format!("{tag} Started transaction {tx}.")
}

pub fn render_status(status: &TxStatus, config: &OutputConfig) -> String {
    if config.json {
        let cp = status
            .checkpoint
            .map_or_else(|| "null".to_owned(), |c| json_str(&c.to_string()));
        return format!(
            "{{\"ok\":true,\"command\":\"status\",\"tx\":{},\"state\":{},\"checkpoint\":{cp}}}",
            json_str(&status.id.to_string()),
            json_str(&status.state.to_string())
        );
    }
    let cp = status
        .checkpoint
        .map_or_else(|| "none".to_owned(), |c| c.to_string());
    let tag = paint("[STATUS]", "36;1", config);
    format!("{tag} {} state={} checkpoint={cp}", status.id, status.state)
}

pub fn render_ack(
    command: &str,
    tx: TxId,
    path: Option<&str>,
    target: Option<&str>,
    config: &OutputConfig,
) -> String {
    if config.json {
        let path_json = path.map_or_else(|| "null".to_owned(), json_str);
        let target_json = target.map_or_else(|| "null".to_owned(), json_str);
        return format!(
            "{{\"ok\":true,\"command\":{},\"tx\":{},\"path\":{path_json},\"target\":{target_json}}}",
            json_str(command),
            json_str(&tx.to_string())
        );
    }
    let tag = paint("[OK]", "32;1", config);
    match (command, path, target) {
        ("write", Some(p), _) => format!("{tag} Wrote '{p}' in {tx}."),
        ("rm", Some(p), _) => format!("{tag} Marked '{p}' for removal in {tx}."),
        ("mv", Some(f), Some(t)) => format!("{tag} Renamed '{f}' -> '{t}' in {tx}."),
        ("resolve", Some(p), _) => format!("{tag} Resolved conflict at '{p}' in {tx}."),
        ("rollback", _, _) => format!("{tag} Rolled back {tx}."),
        ("undo", _, Some(orig)) => format!(
            "{tag} Created undo transaction {tx} for {orig}. Run 'dryrun preview --tx {tx}' to review."
        ),
        _ => format!("{tag} {command} {tx}."),
    }
}

pub fn render_commit_report(report: &CommitReport, config: &OutputConfig) -> String {
    if config.json {
        let committed: Vec<String> = report
            .committed
            .iter()
            .map(|p| json_str(p.as_str()))
            .collect();
        let skipped: Vec<String> = report
            .skipped
            .iter()
            .map(|p| json_str(p.as_str()))
            .collect();
        let conflicts: Vec<String> = report
            .conflicts
            .iter()
            .map(|c| json_str(c.path.as_str()))
            .collect();
        return format!(
            "{{\"ok\":{},\"command\":\"commit\",\"tx\":{},\"committed\":[{}],\"skipped\":[{}],\"conflicts\":[{}]}}",
            report.conflicts.is_empty(),
            json_str(&report.tx.to_string()),
            committed.join(","),
            skipped.join(","),
            conflicts.join(",")
        );
    }

    if !report.conflicts.is_empty() {
        let paths: Vec<&str> = report.conflicts.iter().map(|c| c.path.as_str()).collect();
        let tag = paint("[CONFLICT]", "31;1", config);
        return format!(
            "{tag} {} blocked by {} conflict(s): {}. Next: run 'dryrun resolve <path> --keep-mine|--keep-agent|--keep-both'.",
            report.tx,
            report.conflicts.len(),
            paths.join(", ")
        );
    }
    let tag = paint("[COMMITTED]", "32;1", config);
    format!(
        "{tag} {} committed {} file(s), skipped {} file(s).",
        report.tx,
        report.committed.len(),
        report.skipped.len()
    )
}

pub fn render_history(records: &[TxRecord], config: &OutputConfig) -> String {
    if config.json {
        let entries: Vec<String> = records
            .iter()
            .map(|rec| {
                let summary = rec
                    .summary
                    .as_deref()
                    .map_or_else(|| "null".to_owned(), json_str);
                format!(
                    "{{\"tx\":{},\"state\":{},\"summary\":{summary}}}",
                    json_str(&rec.id.to_string()),
                    json_str(&rec.state.to_string())
                )
            })
            .collect();
        return format!(
            "{{\"ok\":true,\"command\":\"history\",\"records\":[{}]}}\n",
            entries.join(",")
        );
    }

    if records.is_empty() {
        return "No transactions recorded.\n".to_owned();
    }
    let mut out = String::from("Transaction history:\n");
    for rec in records {
        let note = rec.summary.as_deref().unwrap_or("-");
        out.push_str(&format!("- {} [{}] {}\n", rec.id, rec.state, note));
    }
    out
}

pub(crate) fn paint(text: &str, ansi_code: &str, config: &OutputConfig) -> String {
    if config.no_color || config.json {
        text.to_owned()
    } else {
        format!("\x1b[{ansi_code}m{text}\x1b[0m")
    }
}

pub(crate) fn json_str(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn risk_kind_tag(kind: RiskKind) -> &'static str {
    match kind {
        RiskKind::ManyDeletions => "MANY_DELETIONS",
        RiskKind::FormulasReplacedByValues => "FORMULAS_REPLACED",
        RiskKind::LargeRewrite => "LARGE_REWRITE",
        RiskKind::LikelySecret => "LIKELY_SECRET",
    }
}

fn render_review_card_json(card: &ReviewCard) -> String {
    let items: Vec<String> = card
        .summary
        .items
        .iter()
        .map(|item| {
            format!(
                "{{\"path\":{},\"description\":{}}}",
                json_str(&item.path.to_string_lossy()),
                json_str(&item.description)
            )
        })
        .collect();
    let flags: Vec<String> = card
        .risk_flags
        .iter()
        .map(|f| {
            format!(
                "{{\"kind\":{},\"path\":{},\"reason\":{}}}",
                json_str(risk_kind_tag(f.kind)),
                json_str(&f.path.to_string_lossy()),
                json_str(&f.reason)
            )
        })
        .collect();
    let added: Vec<String> = card.added.iter().map(|p| json_str(p)).collect();
    let modified: Vec<String> = card.modified.iter().map(|p| json_str(p)).collect();
    let renamed: Vec<String> = card
        .renamed
        .iter()
        .map(|(f, t)| format!("{{\"from\":{},\"to\":{}}}", json_str(f), json_str(t)))
        .collect();
    let deleted: Vec<String> = card.deleted.iter().map(|p| json_str(p)).collect();

    format!(
        "{{\"ok\":true,\"command\":\"preview\",\"tx\":{},\"summary\":{{\"headline\":{},\"items\":[{}]}},\"risk_flags\":[{}],\"changes\":{{\"added\":[{}],\"modified\":[{}],\"renamed\":[{}],\"deleted\":[{}]}}}}
",
        json_str(&card.tx.to_string()),
        json_str(&card.summary.headline),
        items.join(","),
        flags.join(","),
        added.join(","),
        modified.join(","),
        renamed.join(","),
        deleted.join(",")
    )
}

pub fn format_engine_error(err: &Error) -> (String, String) {
    match err {
        Error::TxNotFound(id) => (
            format!("Transaction {id} was not found."),
            "Run 'dryrun history' to see existing transactions or 'dryrun begin' to start a new one.".to_owned(),
        ),
        Error::PathNotFound { path } => (
            format!("Path '{path}' was not found in the transaction."),
            "Run 'dryrun status' or check the relative path and try again.".to_owned(),
        ),
        Error::InvalidPath { path, reason } => (
            format!("Invalid path '{path}': {reason}."),
            "Use a workspace-relative path with forward slashes (e.g., 'notes/todo.txt').".to_owned(),
        ),
        Error::Conflict { path } => (
            format!("Conflict at '{path}'."),
            format!(
                "Run 'dryrun resolve {path} --keep-mine|--keep-agent|--keep-both' before committing."
            ),
        ),
        Error::InvalidState {
            id,
            state,
            expected,
        } => (
            format!("{id} is in state {state}, expected {expected}."),
            "Run 'dryrun history' to inspect transaction states or 'dryrun begin' for a new transaction.".to_owned(),
        ),
        Error::CheckpointNotFound { tx, checkpoint } => (
            format!("Checkpoint {checkpoint} was not found in {tx}."),
            "Run 'dryrun status' to inspect the active checkpoint.".to_owned(),
        ),
        Error::Engine { path, message } => {
            let loc = path
                .as_ref()
                .map_or_else(String::new, |p| format!(" at '{p}'"));
            (
                format!("Engine error{loc}: {message}."),
                "Check the file state and retry the command.".to_owned(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dryrun_api::RelPath;
    use dryrun_core::StoreConfig;
    use dryrun_core::shadow::WorkspaceEngine;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_dirs(label: &str) -> (PathBuf, PathBuf) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "dryrun_render_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        let root = base.join("root");
        let data = base.join("data");
        let _ = fs::remove_dir_all(&base);
        let _ = fs::create_dir_all(&root);
        let _ = fs::create_dir_all(&data);
        (root, data)
    }

    #[test]
    fn review_card_renders_summary_then_risk_flags_then_grouped_actions() -> Result<(), Error> {
        let (root, data) = test_dirs("card");
        let _ = fs::write(root.join("notes.txt"), b"line1\n");
        let _ = fs::write(root.join("old.txt"), b"remove me");
        let _ = fs::write(root.join("move.txt"), b"same");

        let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;
        let tx = engine.begin()?;
        engine.write(
            tx,
            &RelPath::new("notes.txt")?,
            b"line1\nAKIAIOSFODNN7EXAMPLE\n",
        )?;
        engine.write(tx, &RelPath::new("added.txt")?, b"new file")?;
        engine.delete(tx, &RelPath::new("old.txt")?)?;
        engine.rename(tx, &RelPath::new("move.txt")?, &RelPath::new("moved.txt")?)?;

        let card = build_review_card(&engine, tx)?;
        let rendered = render_review_card(
            &card,
            &OutputConfig {
                json: false,
                no_color: true,
            },
        );

        let sum_pos = rendered.find("Summary:").unwrap_or(usize::MAX);
        let risk_pos = rendered.find("Risk Flags:").unwrap_or(usize::MAX);
        let act_pos = rendered.find("Changes by Action:").unwrap_or(usize::MAX);
        assert!(sum_pos < risk_pos && risk_pos < act_pos);

        assert!(rendered.contains("[RISK: LIKELY_SECRET]"));
        assert!(!rendered.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(rendered.contains("Added (1):\n    [+] added.txt"));
        assert!(rendered.contains("Modified (1):\n    [~] notes.txt"));
        assert!(rendered.contains("Renamed (1):\n    [R] move.txt -> moved.txt"));
        assert!(rendered.contains("Deleted (1):\n    [-] old.txt"));

        let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
        Ok(())
    }

    #[test]
    fn json_and_no_color_modes_behave_correctly() -> Result<(), Error> {
        let (root, data) = test_dirs("modes");
        let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;
        let tx = engine.begin()?;
        engine.write(tx, &RelPath::new("a.txt")?, b"hello")?;
        let card = build_review_card(&engine, tx)?;

        let json_out = render_review_card(
            &card,
            &OutputConfig {
                json: true,
                no_color: false,
            },
        );
        assert!(json_out.starts_with("{\"ok\":true,\"command\":\"preview\""));
        assert!(!json_out.contains('\x1b'));

        let color_out = render_review_card(
            &card,
            &OutputConfig {
                json: false,
                no_color: false,
            },
        );
        assert!(color_out.contains("\x1b["));
        assert!(color_out.contains("[+]"));

        let no_color_out = render_review_card(
            &card,
            &OutputConfig {
                json: false,
                no_color: true,
            },
        );
        assert!(!no_color_out.contains('\x1b'));
        assert!(no_color_out.contains("[+]"));
        assert!(no_color_out.contains("[NONE]"));

        let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
        Ok(())
    }
}
