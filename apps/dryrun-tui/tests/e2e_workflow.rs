//! End-to-end tests over `dryrun-testkit` messy folder fixtures using `WorkspaceEngine`.

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use dryrun_api::RelPath;
use dryrun_core::lock::acquire_locks;
use dryrun_core::shadow::WorkspaceEngine;
use dryrun_core::{RootJail, StoreConfig};
use dryrun_testkit::{FolderSnapshot, generate_messy_folder};
use dryrun_tui::{CliError, OutputConfig, run_with_io};

fn e2e_dirs(label: &str) -> std::io::Result<(PathBuf, PathBuf)> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!(
        "dryrun_e2e_{label}_{}_{}",
        std::process::id(),
        nanos
    ));
    let root = base.join("workspace");
    let data = base.join("data");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&root)?;
    fs::create_dir_all(&data)?;
    Ok((root, data))
}

fn exec(args: &[&str], engine: &mut WorkspaceEngine, stdin_data: &str) -> Result<String, CliError> {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let mut input = Cursor::new(stdin_data.as_bytes());
    let mut output = Vec::new();
    let cfg = OutputConfig {
        json: false,
        no_color: true,
    };
    run_with_io(&owned, engine, &mut input, &mut output, &cfg)?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

#[test]
fn preview_leaves_messy_folder_untouched_and_partial_commit_applies_selection()
-> Result<(), CliError> {
    let (root, data) = e2e_dirs("preview_partial").map_err(|e| CliError::new(e.to_string(), ""))?;
    generate_messy_folder(&root).map_err(|e| CliError::new(e.to_string(), ""))?;

    let before_snap =
        FolderSnapshot::capture(&root).map_err(|e| CliError::new(e.to_string(), ""))?;

    let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;
    exec(&["begin"], &mut engine, "")?;
    exec(
        &["write", "notes.txt", "Updated ops notes\n"],
        &mut engine,
        "",
    )?;
    exec(&["rm", "archive/notes.txt"], &mut engine, "")?;
    exec(
        &["mv", "misc/untitled (1).txt", "misc/renamed.txt"],
        &mut engine,
        "",
    )?;

    let preview_out = exec(&["preview"], &mut engine, "")?;
    assert!(preview_out.contains("=== Review Card: tx-1 ==="));
    assert!(preview_out.contains("Summary:"));
    assert!(preview_out.contains("Risk Flags:"));
    assert!(preview_out.contains("Changes by Action:"));
    assert!(preview_out.contains("Document Diffs:"));

    // Preview must leave the real messy folder byte-for-byte untouched.
    let after_preview =
        FolderSnapshot::capture(&root).map_err(|e| CliError::new(e.to_string(), ""))?;
    before_snap.assert_matches(&after_preview);

    // Partial commit: only commit notes.txt.
    let commit_out = exec(&["commit", "--only", "notes.txt", "--yes"], &mut engine, "")?;
    assert!(commit_out.contains("committed 1 file(s), skipped 2 file(s)"));
    assert_eq!(
        fs::read_to_string(root.join("notes.txt")).map_err(|e| CliError::new(e.to_string(), ""))?,
        "Updated ops notes\n"
    );
    assert!(root.join("archive/notes.txt").is_file());
    assert!(root.join("misc/untitled (1).txt").is_file());
    assert!(!root.join("misc/renamed.txt").exists());

    let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
    Ok(())
}

#[test]
fn locked_file_blocks_commit_cleanly() -> Result<(), CliError> {
    let (root, data) = e2e_dirs("locked").map_err(|e| CliError::new(e.to_string(), ""))?;
    generate_messy_folder(&root).map_err(|e| CliError::new(e.to_string(), ""))?;

    let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;
    exec(&["begin"], &mut engine, "")?;
    exec(
        &["write", "notes.txt", "should not land\n"],
        &mut engine,
        "",
    )?;

    let jail = RootJail::new(&root)?;
    let _guard = acquire_locks(&jail, &[RelPath::new("notes.txt")?])?;

    let res = exec(&["commit", "--yes"], &mut engine, "");
    assert!(res.is_err(), "expected commit to fail while file is locked");
    let orig =
        fs::read_to_string(root.join("notes.txt")).map_err(|e| CliError::new(e.to_string(), ""))?;
    assert!(orig.contains("Meadowbrook Bakery"));

    drop(_guard);
    let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
    Ok(())
}

#[test]
fn outside_edit_triggers_conflict_and_resolution() -> Result<(), CliError> {
    let (root, data) = e2e_dirs("outside_edit").map_err(|e| CliError::new(e.to_string(), ""))?;
    generate_messy_folder(&root).map_err(|e| CliError::new(e.to_string(), ""))?;

    let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;
    exec(&["begin"], &mut engine, "")?;
    exec(&["write", "notes.txt", "agent version\n"], &mut engine, "")?;

    // External edit on disk while transaction is open.
    fs::write(root.join("notes.txt"), b"human outside edit\n")
        .map_err(|e| CliError::new(e.to_string(), ""))?;

    let blocked = exec(&["commit", "--yes"], &mut engine, "")?;
    assert!(blocked.contains("[CONFLICT]"));
    assert_eq!(
        fs::read_to_string(root.join("notes.txt")).map_err(|e| CliError::new(e.to_string(), ""))?,
        "human outside edit\n"
    );

    exec(&["resolve", "notes.txt", "--keep-agent"], &mut engine, "")?;
    let committed = exec(&["commit", "--yes"], &mut engine, "")?;
    assert!(committed.contains("[COMMITTED]"));
    assert_eq!(
        fs::read_to_string(root.join("notes.txt")).map_err(|e| CliError::new(e.to_string(), ""))?,
        "agent version\n"
    );

    let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
    Ok(())
}

#[test]
fn undo_restores_byte_for_byte_identical_messy_folder() -> Result<(), CliError> {
    let (root, data) = e2e_dirs("undo_bytes").map_err(|e| CliError::new(e.to_string(), ""))?;
    generate_messy_folder(&root).map_err(|e| CliError::new(e.to_string(), ""))?;

    let before_snap =
        FolderSnapshot::capture(&root).map_err(|e| CliError::new(e.to_string(), ""))?;

    let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;
    exec(&["begin"], &mut engine, "")?;
    exec(&["write", "notes.txt", "modified notes\n"], &mut engine, "")?;
    exec(&["write", "extra_new.txt", "added file\n"], &mut engine, "")?;
    exec(&["rm", "archive/notes.txt"], &mut engine, "")?;
    exec(
        &["mv", "misc/untitled (1).txt", "misc/renamed.txt"],
        &mut engine,
        "",
    )?;
    exec(&["commit", "--yes"], &mut engine, "")?;

    let during_snap =
        FolderSnapshot::capture(&root).map_err(|e| CliError::new(e.to_string(), ""))?;
    assert!(!before_snap.is_byte_equal(&during_snap));

    let undo_out = exec(&["undo", "tx-1"], &mut engine, "")?;
    assert!(undo_out.contains("tx-2"));

    exec(&["preview", "--tx", "tx-2"], &mut engine, "")?;
    exec(&["commit", "--tx", "tx-2", "--yes"], &mut engine, "")?;

    let after_undo =
        FolderSnapshot::capture(&root).map_err(|e| CliError::new(e.to_string(), ""))?;
    let user_entries_before: Vec<_> = before_snap.entries().iter().collect();
    let user_entries_after: Vec<_> = after_undo
        .entries()
        .iter()
        .filter(|(p, _)| {
            let first = p.iter().next().and_then(|s| s.to_str());
            first != Some(".dryrun_stage") && first != Some(".dryrun_undo")
        })
        .collect();
    assert_eq!(user_entries_before, user_entries_after);

    let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
    Ok(())
}
