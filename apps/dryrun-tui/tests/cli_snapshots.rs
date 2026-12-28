//! Exact snapshot tests for `dryrun` CLI command outputs.

use std::collections::BTreeMap;
use std::io::Cursor;

use dryrun_api::{RelPath, ShadowEngine};
use dryrun_tui::{CliError, InMemoryEngine, OutputConfig, run_with_io};

fn exec(
    args: &[&str],
    engine: &mut InMemoryEngine,
    stdin_data: &str,
    config: OutputConfig,
) -> Result<String, CliError> {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let mut input = Cursor::new(stdin_data.as_bytes());
    let mut output = Vec::new();
    run_with_io(&owned, engine, &mut input, &mut output, &config)?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

#[test]
fn snapshots_text_workflow_and_review_card() -> Result<(), CliError> {
    let mut host = BTreeMap::new();
    host.insert(RelPath::new("notes.txt")?, b"line1\n".to_vec());
    host.insert(RelPath::new("drop.txt")?, b"old".to_vec());
    host.insert(RelPath::new("old_name.txt")?, b"same".to_vec());
    let mut engine = InMemoryEngine::with_files(host);
    let cfg = OutputConfig {
        json: false,
        no_color: true,
    };

    let begin_out = exec(&["begin"], &mut engine, "", cfg)?;
    assert_eq!(begin_out, "[OK] Started transaction tx-1.\n");

    let status_out = exec(&["status"], &mut engine, "", cfg)?;
    assert_eq!(status_out, "[STATUS] tx-1 state=RUNNING checkpoint=none\n");

    let write_out = exec(
        &["write", "notes.txt", "line1\nline2\n"],
        &mut engine,
        "",
        cfg,
    )?;
    assert_eq!(write_out, "[OK] Wrote 'notes.txt' in tx-1.\n");

    let rm_out = exec(&["rm", "drop.txt"], &mut engine, "", cfg)?;
    assert_eq!(rm_out, "[OK] Marked 'drop.txt' for removal in tx-1.\n");

    let mv_out = exec(
        &["mv", "old_name.txt", "new_name.txt"],
        &mut engine,
        "",
        cfg,
    )?;
    assert_eq!(
        mv_out,
        "[OK] Renamed 'old_name.txt' -> 'new_name.txt' in tx-1.\n"
    );

    let preview_out = exec(&["preview"], &mut engine, "", cfg)?;
    let expected_preview = "\
=== Review Card: tx-1 ===
Summary:
  3 files changed: 1 modified, 1 removed, 1 renamed.
  - Removed text file 'drop.txt' (3 bytes).
  - Modified text file 'notes.txt' (+1 added, -0 removed lines).
  - Renamed 'old_name.txt' to 'new_name.txt' (4 bytes, identical content).
Risk Flags:
  [NONE] No risk flags detected.
Changes by Action:
  Modified (1):
    [~] notes.txt
  Renamed (1):
    [R] old_name.txt -> new_name.txt
  Deleted (1):
    [-] drop.txt
";
    assert_eq!(preview_out, expected_preview);

    let commit_out = exec(&["commit"], &mut engine, "y\n", cfg)?;
    let expected_commit = format!(
        "{expected_preview}Commit changes for tx-1? [y/N]: [COMMITTED] tx-1 committed 3 file(s), skipped 0 file(s).\n"
    );
    assert_eq!(commit_out, expected_commit);

    let undo_out = exec(&["undo", "tx-1"], &mut engine, "", cfg)?;
    assert_eq!(
        undo_out,
        "[OK] Created undo transaction tx-2 for tx-1. Run 'dryrun preview --tx tx-2' to review.\n"
    );

    let rollback_out = exec(&["rollback", "--tx", "tx-2"], &mut engine, "", cfg)?;
    assert_eq!(rollback_out, "[OK] Rolled back tx-2.\n");

    let history_out = exec(&["history"], &mut engine, "", cfg)?;
    assert_eq!(
        history_out,
        "Transaction history:\n- tx-1 [COMMITTED] committed 3 file(s)\n- tx-2 [ROLLED_BACK] rolled back\n"
    );

    Ok(())
}

#[test]
fn snapshots_json_outputs_and_actionable_errors() -> Result<(), CliError> {
    let mut engine = InMemoryEngine::new();
    let cfg = OutputConfig {
        json: true,
        no_color: false,
    };

    let begin_json = exec(&["begin", "--json"], &mut engine, "", cfg)?;
    assert_eq!(
        begin_json,
        "{\"ok\":true,\"command\":\"begin\",\"tx\":\"tx-1\"}\n"
    );

    exec(&["write", "a.txt", "hello"], &mut engine, "", cfg)?;

    let preview_json = exec(&["preview", "--json"], &mut engine, "", cfg)?;
    assert_eq!(
        preview_json,
        "{\"ok\":true,\"command\":\"preview\",\"tx\":\"tx-1\",\"summary\":{\"headline\":\"1 file changed: 1 added.\",\"items\":[{\"path\":\"a.txt\",\"description\":\"Added text file 'a.txt' (5 bytes).\"}]},\"risk_flags\":[],\"changes\":{\"added\":[\"a.txt\"],\"modified\":[],\"renamed\":[],\"deleted\":[]}}\n"
    );

    let err = exec(&["commit", "--json"], &mut engine, "", cfg)
        .err()
        .unwrap_or_else(|| CliError::new("unexpected ok", ""));
    let mut err_buf = Vec::new();
    let _ = err.write_to(&mut err_buf, &cfg);
    assert_eq!(
        String::from_utf8_lossy(&err_buf),
        "{\"ok\":false,\"error\":\"Commit confirmation is required in non-interactive JSON mode.\",\"next_step\":\"Re-run with '--yes' after reviewing 'dryrun preview --json'.\"}\n"
    );

    let commit_json = exec(&["commit", "--json", "--yes"], &mut engine, "", cfg)?;
    assert_eq!(
        commit_json,
        "{\"ok\":true,\"command\":\"commit\",\"tx\":\"tx-1\",\"committed\":[\"a.txt\"],\"skipped\":[],\"conflicts\":[]}\n"
    );

    let history_json = exec(&["history", "--json"], &mut engine, "", cfg)?;
    assert_eq!(
        history_json,
        "{\"ok\":true,\"command\":\"history\",\"records\":[{\"tx\":\"tx-1\",\"state\":\"COMMITTED\",\"summary\":\"committed 1 file(s)\"}]}\n"
    );

    let _ = engine.history();
    Ok(())
}
