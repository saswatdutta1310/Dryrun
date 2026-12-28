#![cfg(feature = "failpoints")]

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use dryrun_api::{RelPath, Selection, TxState};
use dryrun_core::{Store, StoreConfig};
use tempfile::TempDir;

const FAILPOINTS: &[&str] = &[
    "after_lock_and_rehash",
    "after_stage",
    "after_journal",
    "after_committing_state",
    "after_undo_move",
    "before_apply",
    "after_apply_one",
    "after_apply_all",
    "before_mark_committed",
];

fn rel(raw: &str) -> RelPath {
    RelPath::new(raw).unwrap_or_else(|e| panic!("valid relpath `{raw}`: {e}"))
}

fn snapshot_workspace(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
            .map(|r| r.unwrap_or_else(|e| panic!("dir entry: {e}")))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str == ".dryrun_stage" || name_str == ".dryrun_undo" {
                continue;
            }
            let path = entry.path();
            let rel_path = path
                .strip_prefix(base)
                .unwrap_or_else(|e| panic!("strip_prefix: {e}"))
                .to_string_lossy()
                .replace('\\', "/");
            let meta = std::fs::symlink_metadata(&path)
                .unwrap_or_else(|e| panic!("metadata {}: {e}", path.display()));
            if meta.is_dir() {
                out.insert(format!("{rel_path}/"), Vec::new());
                walk(base, &path, out);
            } else {
                let bytes =
                    std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
                out.insert(rel_path, bytes);
            }
        }
    }

    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn crash_child_runner() {
    if std::env::var("DRYRUN_CRASH_CHILD").ok().as_deref() != Some("1") {
        return;
    }

    let data_dir =
        std::env::var("DRYRUN_DATA_DIR").unwrap_or_else(|e| panic!("DRYRUN_DATA_DIR missing: {e}"));
    let root = std::env::var("DRYRUN_ROOT").unwrap_or_else(|e| panic!("DRYRUN_ROOT missing: {e}"));

    let mut store =
        Store::open(StoreConfig::new(data_dir)).unwrap_or_else(|e| panic!("child open store: {e}"));
    let tx = store
        .begin_at(Path::new(&root))
        .unwrap_or_else(|e| panic!("child begin_at: {e}"));

    store
        .write(tx, &rel("modify.txt"), b"new-modify")
        .unwrap_or_else(|e| panic!("child write modify: {e}"));
    store
        .write(tx, &rel("sub/added.txt"), b"new-added")
        .unwrap_or_else(|e| panic!("child write added: {e}"));
    store
        .delete(tx, &rel("delete.txt"))
        .unwrap_or_else(|e| panic!("child delete: {e}"));
    store
        .rename(tx, &rel("rename_from.txt"), &rel("rename_to.txt"))
        .unwrap_or_else(|e| panic!("child rename: {e}"));

    let _ = store.commit(tx, &Selection::All);
}

#[test]
fn recovers_to_fully_old_or_fully_new_after_crash_at_every_commit_step() {
    let exe = std::env::current_exe().unwrap_or_else(|e| panic!("current_exe: {e}"));

    for &failpoint in FAILPOINTS {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));

        std::fs::write(workspace.path().join("keep.txt"), b"untouched")
            .unwrap_or_else(|e| panic!("write keep: {e}"));
        std::fs::write(workspace.path().join("modify.txt"), b"old-modify")
            .unwrap_or_else(|e| panic!("write modify: {e}"));
        std::fs::write(workspace.path().join("delete.txt"), b"old-delete")
            .unwrap_or_else(|e| panic!("write delete: {e}"));
        std::fs::write(workspace.path().join("rename_from.txt"), b"renamed-bytes")
            .unwrap_or_else(|e| panic!("write rename_from: {e}"));

        let old_snapshot = snapshot_workspace(workspace.path());

        let mut expected_new_snapshot = BTreeMap::new();
        expected_new_snapshot.insert("keep.txt".to_owned(), b"untouched".to_vec());
        expected_new_snapshot.insert("modify.txt".to_owned(), b"new-modify".to_vec());
        expected_new_snapshot.insert("rename_to.txt".to_owned(), b"renamed-bytes".to_vec());
        expected_new_snapshot.insert("sub/".to_owned(), Vec::new());
        expected_new_snapshot.insert("sub/added.txt".to_owned(), b"new-added".to_vec());

        let status = Command::new(&exe)
            .args(["--exact", "crash_child_runner", "--nocapture"])
            .env("DRYRUN_CRASH_CHILD", "1")
            .env("DRYRUN_FAILPOINT", failpoint)
            .env("DRYRUN_DATA_DIR", data_dir.path())
            .env("DRYRUN_ROOT", workspace.path())
            .status()
            .unwrap_or_else(|e| panic!("spawn child for `{failpoint}`: {e}"));

        assert!(
            !status.success(),
            "expected child to abort at failpoint `{failpoint}`"
        );

        let store = Store::open(StoreConfig::new(data_dir.path()))
            .unwrap_or_else(|e| panic!("recover store after `{failpoint}`: {e}"));

        let recovered_snapshot = snapshot_workspace(workspace.path());
        let expects_new = matches!(
            failpoint,
            "before_apply" | "after_apply_one" | "after_apply_all" | "before_mark_committed"
        );

        if expects_new {
            assert_eq!(
                recovered_snapshot, expected_new_snapshot,
                "failpoint `{failpoint}` should recover to fully new state"
            );
            assert_eq!(
                store.transaction_state(dryrun_api::TxId::new(1)),
                Ok(TxState::Committed)
            );
        } else {
            assert_eq!(
                recovered_snapshot, old_snapshot,
                "failpoint `{failpoint}` should recover to fully old state"
            );
        }

        assert!(
            !workspace.path().join(".dryrun_stage/tx-1").exists(),
            "stage dir should be cleaned up after recovery for `{failpoint}`"
        );
    }
}
