//! CLI flag tests for the `dryrun-mcp` binary.

use std::path::PathBuf;
use std::process::Command;

#[test]
fn help_and_version_exit_zero_without_opening_data_dir() {
    let bin = env!("CARGO_BIN_EXE_dryrun-mcp");
    let non_existent_data = PathBuf::from("/nonexistent/dryrun-mcp-should-not-create/data");

    for flag in ["--help", "-h", "--version", "-V"] {
        let out = Command::new(bin)
            .args([flag, "--data-dir"])
            .arg(&non_existent_data)
            .output()
            .unwrap_or_else(|e| panic!("failed to run dryrun-mcp {flag}: {e}"));
        assert!(out.status.success(), "expected exit 0 for {flag}");
        assert!(!non_existent_data.exists());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(!stdout.trim().is_empty());
    }
}
