//! Output formatting helpers (populated with review card & JSON/NO_COLOR in subsequent steps).

use dryrun_api::{CommitReport, Error, TxId, TxRecord, TxStatus};

use crate::cli::OutputConfig;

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
