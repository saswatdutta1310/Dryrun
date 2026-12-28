use std::collections::BTreeMap;
use std::path::Path;

use dryrun_api::{ReadView, RelPath};
use dryrun_core::{Store, StoreConfig};
use tempfile::TempDir;

fn rel(raw: &str) -> RelPath {
    RelPath::new(raw).unwrap_or_else(|e| panic!("valid relpath `{raw}`: {e}"))
}

fn snapshot_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
            .map(|r| r.unwrap_or_else(|e| panic!("dir entry: {e}")))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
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
fn real_folder_remains_byte_identical_through_writes_deletes_renames_rewind_and_rollback() {
    let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
    let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));

    std::fs::create_dir_all(workspace.path().join("src/nested"))
        .unwrap_or_else(|e| panic!("mkdir: {e}"));
    std::fs::write(workspace.path().join("README.md"), b"# Dryrun\n")
        .unwrap_or_else(|e| panic!("write readme: {e}"));
    std::fs::write(
        workspace.path().join("src/lib.rs"),
        b"pub fn answer() -> u32 { 42 }\n",
    )
    .unwrap_or_else(|e| panic!("write lib: {e}"));
    std::fs::write(
        workspace.path().join("src/nested/data.bin"),
        [0_u8, 159, 146, 150, 255, 0, 1, 2],
    )
    .unwrap_or_else(|e| panic!("write bin: {e}"));

    let before = snapshot_tree(workspace.path());

    let mut store = Store::open(StoreConfig::new(data_dir.path()))
        .unwrap_or_else(|e| panic!("open store: {e}"));
    let tx = store
        .begin_at(workspace.path())
        .unwrap_or_else(|e| panic!("begin: {e}"));

    store
        .write(tx, &rel("README.md"), b"# Modified in shadow\n")
        .unwrap_or_else(|e| panic!("write readme: {e}"));
    let cp1 = store
        .checkpoint(tx)
        .unwrap_or_else(|e| panic!("checkpoint: {e}"));
    store
        .write(tx, &rel("src/new_file.rs"), b"pub fn extra() {}\n")
        .unwrap_or_else(|e| panic!("write new_file: {e}"));
    store
        .rename(tx, &rel("src/lib.rs"), &rel("src/core_lib.rs"))
        .unwrap_or_else(|e| panic!("rename: {e}"));
    store
        .delete(tx, &rel("src/nested/data.bin"))
        .unwrap_or_else(|e| panic!("delete: {e}"));

    assert_eq!(
        store.read(tx, &rel("README.md"), ReadView::Shadow),
        Ok(b"# Modified in shadow\n".to_vec())
    );
    assert_eq!(
        store.read(tx, &rel("README.md"), ReadView::Original),
        Ok(b"# Dryrun\n".to_vec())
    );
    assert!(
        !store
            .changes(tx)
            .unwrap_or_else(|e| panic!("changes: {e}"))
            .is_empty()
    );

    // Rewind and branch.
    store
        .rewind(tx, cp1)
        .unwrap_or_else(|e| panic!("rewind: {e}"));
    store
        .write(tx, &rel("branched.txt"), b"branch content")
        .unwrap_or_else(|e| panic!("branch write: {e}"));

    assert_eq!(snapshot_tree(workspace.path()), before);

    store
        .rollback(tx)
        .unwrap_or_else(|e| panic!("rollback: {e}"));

    assert_eq!(snapshot_tree(workspace.path()), before);
}
