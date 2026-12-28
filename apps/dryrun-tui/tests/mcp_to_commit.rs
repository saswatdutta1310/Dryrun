//! End-to-end integration test: stage changes via `dryrun-mcp` tools, then preview and commit with the `dryrun` CLI.

use std::fs;
use std::process::Command;

use dryrun_core::StoreConfig;
use dryrun_mcp::{ApprovedRoots, DryrunMcpServer};
use serde_json::{Map, Value};
use tempfile::TempDir;

fn json_obj(pairs: &[(&str, &str)]) -> Map<String, Value> {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert((*k).to_owned(), Value::String((*v).to_owned()));
    }
    map
}

#[test]
fn stage_via_mcp_then_preview_and_commit_with_cli() {
    let dir = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let root = dir.path().join("root");
    let data = dir.path().join("data");
    fs::create_dir_all(&root).unwrap_or_else(|e| panic!("mkdir root: {e}"));
    fs::create_dir_all(&data).unwrap_or_else(|e| panic!("mkdir data: {e}"));
    fs::write(root.join("notes.txt"), b"original\n").unwrap_or_else(|e| panic!("write: {e}"));

    {
        let approved =
            ApprovedRoots::new(vec![root.clone()]).unwrap_or_else(|e| panic!("roots: {e}"));
        let server = DryrunMcpServer::new(approved, StoreConfig::new(&data));

        server
            .invoke_tool("begin", None)
            .unwrap_or_else(|e| panic!("mcp begin: {e:?}"));
        server
            .invoke_tool(
                "write",
                Some(&json_obj(&[
                    ("tx", "tx-1"),
                    ("path", "notes.txt"),
                    ("contents", "updated via mcp\n"),
                ])),
            )
            .unwrap_or_else(|e| panic!("mcp write: {e:?}"));
        server
            .invoke_tool("preview", Some(&json_obj(&[("tx", "tx-1")])))
            .unwrap_or_else(|e| panic!("mcp preview: {e:?}"));
    }

    // Real workspace must still be untouched after MCP staging & preview.
    assert_eq!(
        fs::read_to_string(root.join("notes.txt")).unwrap_or_else(|e| panic!("read: {e}")),
        "original\n"
    );

    let bin = env!("CARGO_BIN_EXE_dryrun");

    let preview_out = Command::new(bin)
        .args([
            "--root",
            root.to_str().unwrap_or_else(|| panic!("utf8 root")),
            "--data-dir",
            data.to_str().unwrap_or_else(|| panic!("utf8 data")),
            "preview",
            "--tx",
            "tx-1",
            "--no-color",
        ])
        .output()
        .unwrap_or_else(|e| panic!("run dryrun preview: {e}"));
    assert!(
        preview_out.status.success(),
        "preview failed: {}",
        String::from_utf8_lossy(&preview_out.stderr)
    );
    let preview_stdout = String::from_utf8_lossy(&preview_out.stdout);
    assert!(preview_stdout.contains("=== Review Card: tx-1 ==="));
    assert!(preview_stdout.contains("notes.txt"));
    assert!(preview_stdout.contains("+ updated via mcp"));

    let commit_out = Command::new(bin)
        .args([
            "--root",
            root.to_str().unwrap_or_else(|| panic!("utf8 root")),
            "--data-dir",
            data.to_str().unwrap_or_else(|| panic!("utf8 data")),
            "commit",
            "--tx",
            "tx-1",
            "--yes",
            "--no-color",
        ])
        .output()
        .unwrap_or_else(|e| panic!("run dryrun commit: {e}"));
    assert!(
        commit_out.status.success(),
        "commit failed: {}",
        String::from_utf8_lossy(&commit_out.stderr)
    );
    let commit_stdout = String::from_utf8_lossy(&commit_out.stdout);
    assert!(commit_stdout.contains("[COMMITTED] tx-1 committed 1 file(s)"));

    assert_eq!(
        fs::read_to_string(root.join("notes.txt")).unwrap_or_else(|e| panic!("read: {e}")),
        "updated via mcp\n"
    );
}
