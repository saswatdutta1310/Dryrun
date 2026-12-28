use dryrun_api::{Error, RelPath};

const BLOCKED_SEGMENTS: &[&str] = &[
    ".env",
    ".ssh",
    ".vscode",
    ".dryrun",
    ".dryrun_stage",
    ".dryrun_undo",
];

/// Returns `true` if `rel` targets a sensitive file or directory, matched case-insensitively.
#[must_use]
pub fn is_sensitive_path(rel: &RelPath) -> bool {
    let mut prev_was_git = false;

    for segment in rel.as_str().split('/') {
        let lower = segment.to_lowercase();
        if BLOCKED_SEGMENTS.contains(&lower.as_str()) {
            return true;
        }
        if prev_was_git && lower == "hooks" {
            return true;
        }
        prev_was_git = lower == ".git";
    }

    false
}

/// Rejects `rel` if it points to or inside a blocked sensitive file or directory.
pub fn ensure_not_sensitive(rel: &RelPath) -> Result<(), Error> {
    if is_sensitive_path(rel) {
        return Err(Error::Engine {
            path: Some(rel.clone()),
            message: format!("access to sensitive path `{rel}` is blocked"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ensure_not_sensitive, is_sensitive_path};
    use dryrun_api::RelPath;

    fn rel(raw: &str) -> RelPath {
        RelPath::new(raw).unwrap_or_else(|e| panic!("valid relpath `{raw}`: {e}"))
    }

    #[test]
    fn blocks_all_sensitive_paths_and_case_variants() {
        let blocked = [
            ".git/hooks",
            ".git/hooks/pre-commit",
            ".GIT/HOOKS/post-checkout",
            "sub/.Git/Hooks",
            ".env",
            ".ENV",
            "config/.env",
            ".ssh",
            ".SSH/id_ed25519",
            ".vscode",
            ".VsCode/settings.json",
            ".dryrun",
            ".DryRun/dryrun.db",
            ".dryrun_stage",
            ".DRYRUN_STAGE/tmp",
            ".dryrun_undo",
            ".dryrun_undo/tx-1",
        ];

        for path in blocked {
            let r = rel(path);
            assert!(is_sensitive_path(&r), "expected `{path}` to be blocked");
            assert!(ensure_not_sensitive(&r).is_err());
        }
    }

    #[test]
    fn allows_non_sensitive_paths() {
        let allowed = [
            "src/main.rs",
            ".gitignore",
            ".git/config",
            ".env.example",
            "docs/ssh_guide.md",
            "dryrun/state.rs",
        ];

        for path in allowed {
            let r = rel(path);
            assert!(!is_sensitive_path(&r), "expected `{path}` to be allowed");
            assert!(ensure_not_sensitive(&r).is_ok());
        }
    }
}
