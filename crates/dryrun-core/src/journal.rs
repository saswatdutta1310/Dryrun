use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use dryrun_api::{Change, Error, ReadView, RelPath, TxId, TxState};
use serde::{Deserialize, Serialize};

use crate::failpoint;
use crate::store::Store;

pub const STAGE_DIR_NAME: &str = ".dryrun_stage";
pub const UNDO_DIR_NAME: &str = ".dryrun_undo";
pub const JOURNAL_FILE_NAME: &str = "tx_journal.json";

/// Phase of a commit recorded in `tx_journal.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalPhase {
    Staged,
    BackingUp,
    Applying,
    Committed,
}

/// Single operation planned in `tx_journal.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum JournalOp {
    Write {
        path: String,
        staged_rel: String,
        existed_before: bool,
        undo_rel: Option<String>,
    },
    Delete {
        path: String,
        undo_rel: String,
    },
    Rename {
        from: String,
        to: String,
        staged_rel: String,
        undo_from_rel: String,
        to_existed_before: bool,
        undo_to_rel: Option<String>,
    },
}

/// Crash-recovery journal written before modifying the real workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxJournal {
    pub tx_id: u64,
    pub root: String,
    pub phase: JournalPhase,
    pub stage_dir: String,
    pub undo_dir: String,
    pub ops: Vec<JournalOp>,
}

/// Returns `<root>/.dryrun_stage/tx-<id>`.
#[must_use]
pub fn tx_stage_dir(root: &Path, tx: TxId) -> PathBuf {
    root.join(STAGE_DIR_NAME).join(tx.to_string())
}

/// Returns `<root>/.dryrun_undo/tx-<id>`.
#[must_use]
pub fn tx_undo_dir(root: &Path, tx: TxId) -> PathBuf {
    root.join(UNDO_DIR_NAME).join(tx.to_string())
}

/// Returns `<root>/.dryrun_undo/tx-<id>/tx_journal.json`.
#[must_use]
pub fn tx_journal_path(root: &Path, tx: TxId) -> PathBuf {
    tx_undo_dir(root, tx).join(JOURNAL_FILE_NAME)
}

/// Removes `stage_dir` and removes `<root>/.dryrun_stage` if it is now empty.
pub fn cleanup_stage_dir(root: &Path, stage_dir: &Path) {
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(stage_dir);
    }
    // `remove_dir` only succeeds when `.dryrun_stage` is empty; undo data in `.dryrun_undo` is kept.
    let _ = fs::remove_dir(root.join(STAGE_DIR_NAME));
}

/// Stages all selected changes inside `<root>/.dryrun_stage/tx-<id>`, fsyncs them,
/// and writes `<root>/.dryrun_undo/tx-<id>/tx_journal.json`.
pub fn stage_and_write_journal(
    store: &Store,
    tx: TxId,
    root: &Path,
    selected: &[Change],
) -> Result<(TxJournal, PathBuf), Error> {
    let stage_dir = tx_stage_dir(root, tx);
    let undo_dir = tx_undo_dir(root, tx);
    let journal_path = tx_journal_path(root, tx);

    fs::create_dir_all(&stage_dir).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to create stage dir `{}`: {e}", stage_dir.display()),
    })?;
    fs::create_dir_all(&undo_dir).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to create undo dir `{}`: {e}", undo_dir.display()),
    })?;

    let mut ops = Vec::with_capacity(selected.len());

    for change in selected {
        match change {
            Change::Added { path } => {
                let bytes = store.read(tx, path, ReadView::Shadow)?;
                let mode = store.effective_mode(tx, path)?;
                let staged_file = stage_dir.join(path.as_str());
                write_staged_file(&staged_file, &bytes, mode)?;
                ops.push(JournalOp::Write {
                    path: path.as_str().to_owned(),
                    staged_rel: path.as_str().to_owned(),
                    existed_before: false,
                    undo_rel: None,
                });
            }
            Change::Modified { path } => {
                let bytes = store.read(tx, path, ReadView::Shadow)?;
                let mode = store.effective_mode(tx, path)?;
                let staged_file = stage_dir.join(path.as_str());
                write_staged_file(&staged_file, &bytes, mode)?;
                ops.push(JournalOp::Write {
                    path: path.as_str().to_owned(),
                    staged_rel: path.as_str().to_owned(),
                    existed_before: true,
                    undo_rel: Some(format!("orig/{}", path.as_str())),
                });
            }
            Change::Deleted { path } => {
                ops.push(JournalOp::Delete {
                    path: path.as_str().to_owned(),
                    undo_rel: format!("orig/{}", path.as_str()),
                });
            }
            Change::Renamed { from, to } => {
                let bytes = store.read(tx, to, ReadView::Shadow)?;
                let mode = match store.effective_mode(tx, to)? {
                    Some(m) => Some(m),
                    None => store.effective_mode(tx, from)?,
                };
                let staged_file = stage_dir.join(to.as_str());
                write_staged_file(&staged_file, &bytes, mode)?;
                let to_existed = root.join(to.as_str()).exists();
                let undo_to_rel = to_existed.then(|| format!("orig/{}", to.as_str()));
                ops.push(JournalOp::Rename {
                    from: from.as_str().to_owned(),
                    to: to.as_str().to_owned(),
                    staged_rel: to.as_str().to_owned(),
                    undo_from_rel: format!("orig/{}", from.as_str()),
                    to_existed_before: to_existed,
                    undo_to_rel,
                });
            }
        }
    }

    fsync_dir(&stage_dir)?;
    failpoint::hit("after_stage");

    let journal = TxJournal {
        tx_id: tx.as_u64(),
        root: root.to_string_lossy().into_owned(),
        phase: JournalPhase::Staged,
        stage_dir: stage_dir.to_string_lossy().into_owned(),
        undo_dir: undo_dir.to_string_lossy().into_owned(),
        ops,
    };

    write_journal_atomic(&journal_path, &journal)?;
    failpoint::hit("after_journal");

    Ok((journal, journal_path))
}

pub fn write_journal_atomic(path: &Path, journal: &TxJournal) -> Result<(), Error> {
    let json = serde_json::to_vec_pretty(journal).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to serialize tx_journal.json: {e}"),
    })?;

    let tmp = path.with_extension("json.tmp");
    {
        let mut file = File::create(&tmp).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to create temp journal `{}`: {e}", tmp.display()),
        })?;
        file.write_all(&json).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to write temp journal `{}`: {e}", tmp.display()),
        })?;
        file.sync_all().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to fsync temp journal `{}`: {e}", tmp.display()),
        })?;
    }

    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        Error::Engine {
            path: None,
            message: format!("failed to rename journal `{}`: {e}", path.display()),
        }
    })?;

    if let Some(parent) = path.parent() {
        fsync_dir(parent)?;
    }

    Ok(())
}

pub fn read_journal(path: &Path) -> Result<TxJournal, Error> {
    let bytes = fs::read(path).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to read journal `{}`: {e}", path.display()),
    })?;
    serde_json::from_slice(&bytes).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to parse journal `{}`: {e}", path.display()),
    })
}

fn write_staged_file(dest: &Path, bytes: &[u8], mode: Option<u32>) -> Result<(), Error> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to create stage subdir `{}`: {e}", parent.display()),
        })?;
    }
    let mut file = File::create(dest).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to create staged file `{}`: {e}", dest.display()),
    })?;
    file.write_all(bytes).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to write staged file `{}`: {e}", dest.display()),
    })?;

    #[cfg(unix)]
    if let Some(raw_mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(raw_mode))
            .map_err(|e| Error::Engine {
                path: None,
                message: format!(
                    "failed to set permissions on staged file `{}`: {e}",
                    dest.display()
                ),
            })?;
    }
    #[cfg(not(unix))]
    let _ = mode;

    file.sync_all().map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to fsync staged file `{}`: {e}", dest.display()),
    })?;
    if let Some(parent) = dest.parent() {
        fsync_dir(parent)?;
    }
    Ok(())
}

pub fn fsync_dir(dir: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    {
        let handle = File::open(dir).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to open dir `{}` for fsync: {e}", dir.display()),
        })?;
        handle.sync_all().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to fsync dir `{}`: {e}", dir.display()),
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

/// Recovers any interrupted commits on startup to either a fully old or fully new state.
pub fn recover_interrupted_commits(store: &mut Store) -> Result<Vec<TxId>, Error> {
    let mut stmt = store
        .conn
        .prepare(
            "SELECT id, root, state FROM transactions
             WHERE state IN ('COMMITTING', 'PREFLIGHT')",
        )
        .map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to query interrupted commits: {e}"),
        })?;

    let rows: Vec<(i64, String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to iterate interrupted commits: {e}"),
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to read interrupted commit row: {e}"),
        })?;
    drop(stmt);

    let mut recovered = Vec::new();

    for (raw_id, root_str, state_str) in rows {
        let Ok(u64_id) = u64::try_from(raw_id) else {
            continue;
        };
        let tx = TxId::new(u64_id);
        let root = PathBuf::from(&root_str);
        let stage_dir = tx_stage_dir(&root, tx);
        let undo_dir = tx_undo_dir(&root, tx);
        let journal_path = tx_journal_path(&root, tx);

        if !journal_path.exists() {
            cleanup_stage_dir(&root, &stage_dir);
            if state_str == "COMMITTING" {
                store.transition(tx, TxState::RolledBack)?;
                recovered.push(tx);
            }
            continue;
        }

        let mut journal = read_journal(&journal_path)?;
        match journal.phase {
            JournalPhase::Staged | JournalPhase::BackingUp => {
                // Restore any originals already moved into undo_dir back to root.
                restore_undo_to_root(&journal, &root, &undo_dir)?;
                cleanup_stage_dir(&root, &stage_dir);
                let _ = fs::remove_dir_all(&undo_dir);
                store.transition(tx, TxState::RolledBack)?;
                recovered.push(tx);
            }
            JournalPhase::Applying => {
                // Roll forward: finish moving any remaining staged files into root.
                apply_remaining_staged(&journal, &root, &stage_dir)?;
                cleanup_stage_dir(&root, &stage_dir);
                fsync_dir(&root)?;
                journal.phase = JournalPhase::Committed;
                write_journal_atomic(&journal_path, &journal)?;
                store.transition(tx, TxState::Committed)?;
                recovered.push(tx);
            }
            JournalPhase::Committed => {
                cleanup_stage_dir(&root, &stage_dir);
                if state_str != "COMMITTED" {
                    store.transition(tx, TxState::Committed)?;
                    recovered.push(tx);
                }
            }
        }
    }

    Ok(recovered)
}

fn restore_undo_to_root(journal: &TxJournal, root: &Path, undo_dir: &Path) -> Result<(), Error> {
    for op in &journal.ops {
        match op {
            JournalOp::Write {
                path,
                existed_before: true,
                undo_rel: Some(undo_rel),
                ..
            }
            | JournalOp::Delete { path, undo_rel } => {
                move_back_if_present(&undo_dir.join(undo_rel), &root.join(path))?;
            }
            JournalOp::Write { .. } => {}
            JournalOp::Rename {
                from,
                to,
                undo_from_rel,
                to_existed_before,
                undo_to_rel,
                ..
            } => {
                move_back_if_present(&undo_dir.join(undo_from_rel), &root.join(from))?;
                if *to_existed_before && let Some(u_to) = undo_to_rel {
                    move_back_if_present(&undo_dir.join(u_to), &root.join(to))?;
                }
            }
        }
    }
    Ok(())
}

fn move_back_if_present(undo_file: &Path, target: &Path) -> Result<(), Error> {
    if undo_file.exists() && !target.exists() {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to create restore dir `{}`: {e}", parent.display()),
            })?;
        }
        fs::rename(undo_file, target).map_err(|e| Error::Engine {
            path: None,
            message: format!(
                "failed to restore `{}` from undo `{}`: {e}",
                target.display(),
                undo_file.display()
            ),
        })?;
        if let Some(parent) = target.parent() {
            fsync_dir(parent)?;
        }
    }
    Ok(())
}

fn apply_remaining_staged(journal: &TxJournal, root: &Path, stage_dir: &Path) -> Result<(), Error> {
    for op in &journal.ops {
        match op {
            JournalOp::Write {
                path, staged_rel, ..
            }
            | JournalOp::Rename {
                to: path,
                staged_rel,
                ..
            } => {
                let src = stage_dir.join(staged_rel);
                let dest = root.join(path);
                if src.exists() {
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent).map_err(|e| Error::Engine {
                            path: None,
                            message: format!(
                                "failed to create target dir `{}` during recovery: {e}",
                                parent.display()
                            ),
                        })?;
                    }
                    fs::rename(&src, &dest).map_err(|e| Error::Engine {
                        path: None,
                        message: format!(
                            "failed to apply staged `{}` during recovery: {e}",
                            dest.display()
                        ),
                    })?;
                    sync_file_writable(&dest, None)?;
                    if let Some(parent) = dest.parent() {
                        fsync_dir(parent)?;
                    }
                }
            }
            JournalOp::Delete { .. } => {}
        }
    }
    Ok(())
}

/// Opens `path` with write access so `sync_all` succeeds on Windows as well as Unix,
/// temporarily clearing and restoring the read-only attribute if needed.
pub(crate) fn sync_file_writable(path: &Path, rel: Option<&RelPath>) -> Result<(), Error> {
    let open_writable = || OpenOptions::new().write(true).open(path);
    match open_writable() {
        Ok(file) => file.sync_all().map_err(|e| Error::Engine {
            path: rel.cloned(),
            message: format!("failed to fsync `{}`: {e}", path.display()),
        }),
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            let meta = fs::metadata(path).map_err(|e| Error::Engine {
                path: rel.cloned(),
                message: format!("failed to inspect permissions on `{}`: {e}", path.display()),
            })?;
            let orig_perms = meta.permissions();
            if !orig_perms.readonly() {
                return Err(Error::Engine {
                    path: rel.cloned(),
                    message: format!("failed to open `{}` for fsync: {err}", path.display()),
                });
            }
            let mut writable_perms = orig_perms.clone();
            make_owner_writable(&mut writable_perms);
            fs::set_permissions(path, writable_perms).map_err(|e| Error::Engine {
                path: rel.cloned(),
                message: format!(
                    "failed to clear read-only flag on `{}` for fsync: {e}",
                    path.display()
                ),
            })?;

            let sync_result = (|| -> std::io::Result<()> {
                let file = open_writable()?;
                file.sync_all()?;
                Ok(())
            })();

            let restore_result = fs::set_permissions(path, orig_perms);
            sync_result.map_err(|e| Error::Engine {
                path: rel.cloned(),
                message: format!("failed to fsync `{}`: {e}", path.display()),
            })?;
            restore_result.map_err(|e| Error::Engine {
                path: rel.cloned(),
                message: format!(
                    "failed to restore read-only flag on `{}` after fsync: {e}",
                    path.display()
                ),
            })?;
            Ok(())
        }
        Err(err) => Err(Error::Engine {
            path: rel.cloned(),
            message: format!("failed to open `{}` for fsync: {err}", path.display()),
        }),
    }
}

#[cfg(unix)]
fn make_owner_writable(perms: &mut fs::Permissions) {
    use std::os::unix::fs::PermissionsExt;
    perms.set_mode(perms.mode() | 0o200);
}

#[cfg(not(unix))]
fn make_owner_writable(perms: &mut fs::Permissions) {
    perms.set_readonly(false);
}

#[cfg(test)]
mod tests {
    use super::{
        JournalOp, JournalPhase, read_journal, stage_and_write_journal, tx_journal_path,
        tx_stage_dir, tx_undo_dir,
    };
    use crate::store::{Store, StoreConfig};
    use dryrun_api::RelPath;
    use tempfile::TempDir;

    fn rel(raw: &str) -> RelPath {
        RelPath::new(raw).unwrap_or_else(|e| panic!("valid rel `{raw}`: {e}"))
    }

    #[test]
    fn stages_files_and_writes_tx_journal() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("a.txt"), b"old-a")
            .unwrap_or_else(|e| panic!("write a: {e}"));

        let mut store = Store::open(StoreConfig::new(data_dir.path()))
            .unwrap_or_else(|e| panic!("open store: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        store
            .write(tx, &rel("a.txt"), b"new-a")
            .unwrap_or_else(|e| panic!("write a: {e}"));
        store
            .write(tx, &rel("b.txt"), b"new-b")
            .unwrap_or_else(|e| panic!("write b: {e}"));

        let changes = store.changes(tx).unwrap_or_else(|e| panic!("changes: {e}"));
        let (journal, jpath) = stage_and_write_journal(&store, tx, workspace.path(), &changes)
            .unwrap_or_else(|e| panic!("stage: {e}"));

        assert_eq!(jpath, tx_journal_path(workspace.path(), tx));
        assert_eq!(journal.phase, JournalPhase::Staged);
        assert_eq!(journal.ops.len(), 2);

        let stage_dir = tx_stage_dir(workspace.path(), tx);
        assert_eq!(
            std::fs::read(stage_dir.join("a.txt")).unwrap_or_else(|e| panic!("read stage a: {e}")),
            b"new-a"
        );
        assert_eq!(
            std::fs::read(stage_dir.join("b.txt")).unwrap_or_else(|e| panic!("read stage b: {e}")),
            b"new-b"
        );

        let loaded = read_journal(&jpath).unwrap_or_else(|e| panic!("read journal: {e}"));
        assert_eq!(loaded, journal);
        assert!(matches!(loaded.ops[0], JournalOp::Write { .. }));
    }

    #[test]
    fn recovers_backing_up_to_old_state_and_applying_to_new_state() {
        use dryrun_api::TxState;

        // Case 1: Interrupted during BackingUp -> recovers to fully old state.
        {
            let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
            let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
            std::fs::write(workspace.path().join("a.txt"), b"old-a")
                .unwrap_or_else(|e| panic!("write a: {e}"));

            let tx = {
                let mut store = Store::open(StoreConfig::new(data_dir.path()))
                    .unwrap_or_else(|e| panic!("open: {e}"));
                let tx = store
                    .begin_at(workspace.path())
                    .unwrap_or_else(|e| panic!("begin: {e}"));
                store
                    .write(tx, &rel("a.txt"), b"new-a")
                    .unwrap_or_else(|e| panic!("write a: {e}"));

                let changes = store.changes(tx).unwrap_or_else(|e| panic!("changes: {e}"));
                let (mut journal, jpath) =
                    stage_and_write_journal(&store, tx, workspace.path(), &changes)
                        .unwrap_or_else(|e| panic!("stage: {e}"));
                store
                    .transition(tx, TxState::Preflight)
                    .unwrap_or_else(|e| panic!("preflight: {e}"));
                store
                    .transition(tx, TxState::Committing)
                    .unwrap_or_else(|e| panic!("committing: {e}"));

                journal.phase = JournalPhase::BackingUp;
                super::write_journal_atomic(&jpath, &journal)
                    .unwrap_or_else(|e| panic!("write journal: {e}"));

                // Simulate partial backup: a.txt moved to undo_dir.
                let undo_orig = tx_undo_dir(workspace.path(), tx).join("orig/a.txt");
                std::fs::create_dir_all(
                    undo_orig.parent().unwrap_or_else(|| panic!("undo parent")),
                )
                .unwrap_or_else(|e| panic!("mkdir undo: {e}"));
                std::fs::rename(workspace.path().join("a.txt"), &undo_orig)
                    .unwrap_or_else(|e| panic!("move to undo: {e}"));
                tx
            };

            let store = Store::open(StoreConfig::new(data_dir.path()))
                .unwrap_or_else(|e| panic!("reopen: {e}"));
            assert_eq!(store.transaction_state(tx), Ok(TxState::RolledBack));
            assert_eq!(
                std::fs::read(workspace.path().join("a.txt"))
                    .unwrap_or_else(|e| panic!("read a: {e}")),
                b"old-a"
            );
        }

        // Case 2: Interrupted during Applying -> rolls forward to fully new state.
        {
            let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
            let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
            std::fs::write(workspace.path().join("a.txt"), b"old-a")
                .unwrap_or_else(|e| panic!("write a: {e}"));

            let tx = {
                let mut store = Store::open(StoreConfig::new(data_dir.path()))
                    .unwrap_or_else(|e| panic!("open: {e}"));
                let tx = store
                    .begin_at(workspace.path())
                    .unwrap_or_else(|e| panic!("begin: {e}"));
                store
                    .write(tx, &rel("a.txt"), b"new-a")
                    .unwrap_or_else(|e| panic!("write a: {e}"));
                store
                    .write(tx, &rel("b.txt"), b"new-b")
                    .unwrap_or_else(|e| panic!("write b: {e}"));

                let changes = store.changes(tx).unwrap_or_else(|e| panic!("changes: {e}"));
                let (mut journal, jpath) =
                    stage_and_write_journal(&store, tx, workspace.path(), &changes)
                        .unwrap_or_else(|e| panic!("stage: {e}"));
                store
                    .transition(tx, TxState::Preflight)
                    .unwrap_or_else(|e| panic!("preflight: {e}"));
                store
                    .transition(tx, TxState::Committing)
                    .unwrap_or_else(|e| panic!("committing: {e}"));

                let undo_orig = tx_undo_dir(workspace.path(), tx).join("orig/a.txt");
                std::fs::create_dir_all(
                    undo_orig.parent().unwrap_or_else(|| panic!("undo parent")),
                )
                .unwrap_or_else(|e| panic!("mkdir undo: {e}"));
                std::fs::rename(workspace.path().join("a.txt"), &undo_orig)
                    .unwrap_or_else(|e| panic!("move to undo: {e}"));

                journal.phase = JournalPhase::Applying;
                super::write_journal_atomic(&jpath, &journal)
                    .unwrap_or_else(|e| panic!("write journal: {e}"));

                // Simulate crash after applying a.txt, before b.txt.
                std::fs::rename(
                    tx_stage_dir(workspace.path(), tx).join("a.txt"),
                    workspace.path().join("a.txt"),
                )
                .unwrap_or_else(|e| panic!("apply a: {e}"));
                tx
            };

            let store = Store::open(StoreConfig::new(data_dir.path()))
                .unwrap_or_else(|e| panic!("reopen: {e}"));
            assert_eq!(store.transaction_state(tx), Ok(TxState::Committed));
            assert_eq!(
                std::fs::read(workspace.path().join("a.txt"))
                    .unwrap_or_else(|e| panic!("read a: {e}")),
                b"new-a"
            );
            assert_eq!(
                std::fs::read(workspace.path().join("b.txt"))
                    .unwrap_or_else(|e| panic!("read b: {e}")),
                b"new-b"
            );
        }
    }

    #[test]
    fn sync_file_writable_handles_read_only_files_and_preserves_permissions() {
        let dir = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let path = dir.path().join("readonly.txt");
        std::fs::write(&path, b"immutable").unwrap_or_else(|e| panic!("write: {e}"));

        let mut perms = std::fs::metadata(&path)
            .unwrap_or_else(|e| panic!("metadata: {e}"))
            .permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms).unwrap_or_else(|e| panic!("set_permissions: {e}"));

        super::sync_file_writable(&path, None).unwrap_or_else(|e| panic!("sync: {e}"));

        let after_perms = std::fs::metadata(&path)
            .unwrap_or_else(|e| panic!("metadata after: {e}"))
            .permissions();
        assert!(after_perms.readonly());
        assert_eq!(
            std::fs::read(&path).unwrap_or_else(|e| panic!("read: {e}")),
            b"immutable"
        );
    }

    #[test]
    fn cleanup_stage_dir_removes_root_only_when_empty() {
        let dir = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let root = dir.path();
        let tx1_stage = super::tx_stage_dir(root, dryrun_api::TxId::new(1));
        let tx2_stage = super::tx_stage_dir(root, dryrun_api::TxId::new(2));
        let undo_dir = super::tx_undo_dir(root, dryrun_api::TxId::new(1));

        std::fs::create_dir_all(&tx1_stage).unwrap_or_else(|e| panic!("mkdir tx1: {e}"));
        std::fs::create_dir_all(&tx2_stage).unwrap_or_else(|e| panic!("mkdir tx2: {e}"));
        std::fs::create_dir_all(&undo_dir).unwrap_or_else(|e| panic!("mkdir undo: {e}"));
        std::fs::write(undo_dir.join("tx_journal.json"), b"{}")
            .unwrap_or_else(|e| panic!("write undo: {e}"));

        // Removing tx1 leaves tx2 in .dryrun_stage, so .dryrun_stage stays.
        super::cleanup_stage_dir(root, &tx1_stage);
        assert!(!tx1_stage.exists());
        assert!(root.join(super::STAGE_DIR_NAME).is_dir());

        // Removing tx2 empties .dryrun_stage, so .dryrun_stage is removed while .dryrun_undo stays.
        super::cleanup_stage_dir(root, &tx2_stage);
        assert!(!root.join(super::STAGE_DIR_NAME).exists());
        assert!(undo_dir.join("tx_journal.json").is_file());
    }
}
