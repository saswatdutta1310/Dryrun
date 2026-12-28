//! Output formatting helpers and review card rendering.

use std::collections::BTreeMap;
use std::path::PathBuf;

use dryrun_api::{Change, CommitReport, Error, ReadView, ShadowEngine, TxId, TxRecord, TxStatus};
use dryrun_diff::{
    DiffSummary, RiskFlag, RiskKind, detect_secrets_in_bytes, diff_trees, summarize_tree_diff,
};

use crate::cli::OutputConfig;

/// Structured review card data for a transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCard {
    pub tx: TxId,
    pub summary: DiffSummary,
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
    let _ = config;
    let mut out = String::new();
    out.push_str(&format!("=== Review Card: {} ===\n", card.tx));

    // 1. Summary
    out.push_str("Summary:\n");
    out.push_str(&format!("  {}\n", card.summary.headline));
    for item in &card.summary.items {
        out.push_str(&format!("  - {}\n", item.description));
    }

    // 2. Risk flags
    out.push_str("Risk Flags:\n");
    if card.risk_flags.is_empty() {
        out.push_str("  [NONE] No risk flags detected.\n");
    } else {
        for flag in &card.risk_flags {
            let tag = match flag.kind {
                RiskKind::ManyDeletions => "MANY_DELETIONS",
                RiskKind::FormulasReplacedByValues => "FORMULAS_REPLACED",
                RiskKind::LargeRewrite => "LARGE_REWRITE",
                RiskKind::LikelySecret => "LIKELY_SECRET",
            };
            out.push_str(&format!("  [RISK: {tag}] {}\n", flag.reason));
        }
    }

    // 3. Files grouped by action
    out.push_str("Changes by Action:\n");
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
            out.push_str(&format!("    [+] {path}\n"));
        }
    }
    if !card.modified.is_empty() {
        out.push_str(&format!("  Modified ({}):\n", card.modified.len()));
        for path in &card.modified {
            out.push_str(&format!("    [~] {path}\n"));
        }
    }
    if !card.renamed.is_empty() {
        out.push_str(&format!("  Renamed ({}):\n", card.renamed.len()));
        for (from, to) in &card.renamed {
            out.push_str(&format!("    [R] {from} -> {to}\n"));
        }
    }
    if !card.deleted.is_empty() {
        out.push_str(&format!("  Deleted ({}):\n", card.deleted.len()));
        for path in &card.deleted {
            out.push_str(&format!("    [-] {path}\n"));
        }
    }

    out
}

pub fn render_begin(tx: TxId, config: &OutputConfig) -> String {
    let _ = config;
    format!("[OK] Started transaction {tx}.")
}

pub fn render_status(status: &TxStatus, config: &OutputConfig) -> String {
    let _ = config;
    let cp = status
        .checkpoint
        .map_or_else(|| "none".to_owned(), |c| c.to_string());
    format!(
        "[STATUS] {} state={} checkpoint={cp}",
        status.id, status.state
    )
}

pub fn render_commit_report(report: &CommitReport, config: &OutputConfig) -> String {
    let _ = config;
    if !report.conflicts.is_empty() {
        let paths: Vec<&str> = report.conflicts.iter().map(|c| c.path.as_str()).collect();
        return format!(
            "[CONFLICT] {} blocked by {} conflict(s): {}. Next: run 'dryrun resolve <path> --keep-mine|--keep-agent|--keep-both'.",
            report.tx,
            report.conflicts.len(),
            paths.join(", ")
        );
    }
    format!(
        "[COMMITTED] {} committed {} file(s), skipped {} file(s).",
        report.tx,
        report.committed.len(),
        report.skipped.len()
    )
}

pub fn render_history(records: &[TxRecord], config: &OutputConfig) -> String {
    let _ = config;
    if records.is_empty() {
        return "No transactions recorded.".to_owned();
    }
    let mut out = String::from("Transaction history:\n");
    for rec in records {
        let note = rec.summary.as_deref().unwrap_or("-");
        out.push_str(&format!("- {} [{}] {}\n", rec.id, rec.state, note));
    }
    out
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
    use crate::fake::InMemoryEngine;
    use dryrun_api::{RelPath, Selection};

    #[test]
    fn review_card_renders_summary_then_risk_flags_then_grouped_actions() -> Result<(), Error> {
        let mut host = BTreeMap::new();
        host.insert(RelPath::new("notes.txt")?, b"line1\n".to_vec());
        host.insert(RelPath::new("old.txt")?, b"remove me".to_vec());
        host.insert(RelPath::new("move.txt")?, b"same".to_vec());

        let mut engine = InMemoryEngine::with_files(host);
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

        let _ = Selection::All;
        Ok(())
    }
}
