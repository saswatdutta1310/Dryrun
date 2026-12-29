use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use dryrun_api::{Error, RelPath};

const IGNORED_SEGMENTS: &[&str] = &["node_modules", "target"];

const BLOCKED_SEGMENTS: &[&str] = &[
    ".env",
    ".ssh",
    ".vscode",
    ".dryrun",
    ".dryrun_stage",
    ".dryrun_undo",
    ".npmrc",
    ".netrc",
    ".pypirc",
    ".aws",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    "id_ed25519_sk",
    "id_ecdsa_sk",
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
        if lower.starts_with(".env") && lower != ".env.example" {
            return true;
        }
        if lower.ends_with(".pem") {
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

/// Rejects `rel` for write/delete/rename if it is sensitive or anywhere under `.git/`.
pub fn ensure_writable_path(rel: &RelPath) -> Result<(), Error> {
    ensure_not_sensitive(rel)?;
    if rel
        .as_str()
        .split('/')
        .any(|seg| seg.to_lowercase() == ".git")
    {
        return Err(Error::Engine {
            path: Some(rel.clone()),
            message: format!("writes under `.git/` (`{rel}`) are blocked"),
        });
    }
    Ok(())
}

/// Parsed `.dryrunignore` rules plus built-in skipped directories (`.git`, `node_modules`, `target`).
#[derive(Debug, Clone, Default)]
pub struct IgnoreRules {
    patterns: Vec<IgnorePattern>,
}

#[derive(Debug, Clone)]
struct IgnorePattern {
    pattern: String,
    anchored: bool,
}

impl IgnoreRules {
    /// Loads `.dryrunignore` from `root` if present.
    pub fn from_root(root: &Path) -> Result<Self, Error> {
        let ignore_path = root.join(".dryrunignore");
        let content = match fs::read_to_string(&ignore_path) {
            Ok(c) => c,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => {
                return Err(Error::Engine {
                    path: None,
                    message: format!("failed to read `{}`: {e}", ignore_path.display()),
                });
            }
        };

        let mut patterns = Vec::new();
        for raw_line in content.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let without_leading = trimmed.strip_prefix('/').unwrap_or(trimmed);
            let had_leading_slash = trimmed.starts_with('/');
            let pat = without_leading.trim_end_matches('/');
            if pat.is_empty() {
                continue;
            }
            let anchored = had_leading_slash || pat.contains('/');
            patterns.push(IgnorePattern {
                pattern: pat.to_owned(),
                anchored,
            });
        }

        Ok(Self { patterns })
    }

    /// Returns `true` if `rel` is a built-in skipped directory or matches `.dryrunignore`.
    #[must_use]
    pub fn is_ignored(&self, rel: &RelPath) -> bool {
        if is_default_ignored_path(rel) {
            return true;
        }

        let rel_str = rel.as_str();
        for rule in &self.patterns {
            if rule.anchored {
                if glob_matches(&rule.pattern, rel_str) || matches_prefix(&rule.pattern, rel_str) {
                    return true;
                }
            } else {
                for segment in rel_str.split('/') {
                    if glob_matches(&rule.pattern, segment) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Returns `true` if `rel` lies inside `.git`, `node_modules`, or `target`.
#[must_use]
pub fn is_default_ignored_path(rel: &RelPath) -> bool {
    rel.as_str()
        .split('/')
        .any(|seg| seg.eq_ignore_ascii_case(".git") || IGNORED_SEGMENTS.contains(&seg))
}

/// Rejects `rel` if it is skipped by default rules (`.git`, `node_modules`, `target`) or `.dryrunignore`.
pub fn ensure_not_ignored(root: &Path, rel: &RelPath) -> Result<(), Error> {
    let rules = IgnoreRules::from_root(root)?;
    if rules.is_ignored(rel) {
        return Err(Error::Engine {
            path: Some(rel.clone()),
            message: format!(
                "path `{rel}` is skipped (ignored by dryrun); reads and writes to skipped paths are refused"
            ),
        });
    }
    Ok(())
}

fn matches_prefix(pattern: &str, rel_str: &str) -> bool {
    let mut idx = 0;
    for part in rel_str.split('/') {
        if idx > 0 {
            idx += 1;
        }
        idx += part.len();
        if idx < rel_str.len() && glob_matches(pattern, &rel_str[..idx]) {
            return true;
        }
    }
    false
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let mut dp = vec![vec![false; t.len() + 1]; p.len() + 1];
    dp[0][0] = true;

    for i in 1..=p.len() {
        if p[i - 1] == '*' {
            dp[i][0] = dp[i - 1][0];
        }
    }

    for i in 1..=p.len() {
        let is_double_star = p[i - 1] == '*' && i >= 2 && p[i - 2] == '*';
        for j in 1..=t.len() {
            if p[i - 1] == '*' {
                let char_match = if is_double_star || t[j - 1] != '/' {
                    dp[i][j - 1]
                } else {
                    false
                };
                dp[i][j] = dp[i - 1][j] || char_match;
            } else if p[i - 1] == '?' {
                if t[j - 1] != '/' {
                    dp[i][j] = dp[i - 1][j - 1];
                }
            } else if p[i - 1] == t[j - 1] {
                dp[i][j] = dp[i - 1][j - 1];
            }
        }
    }

    dp[p.len()][t.len()]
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

    #[test]
    fn blocks_env_variants_ssh_keys_pem_rc_files_and_aws_while_allowing_env_example() {
        let blocked = [
            ".env.local",
            ".env.production",
            "app/.ENV.dev",
            "id_rsa",
            "keys/id_ed25519",
            "keys/id_ecdsa",
            "keys/id_dsa",
            "keys/id_ed25519_sk",
            "keys/id_ecdsa_sk",
            "certs/server.pem",
            "TLS/CA.PEM",
            ".npmrc",
            "sub/.NPMRC",
            ".netrc",
            ".pypirc",
            ".aws",
            ".aws/credentials",
            ".AWS/config",
        ];

        for path in blocked {
            let r = rel(path);
            assert!(is_sensitive_path(&r), "expected `{path}` to be blocked");
            assert!(ensure_not_sensitive(&r).is_err());
        }

        for allowed in [".env.example", "config/.ENV.EXAMPLE", "keys/id_ed25519.pub"] {
            let r = rel(allowed);
            assert!(!is_sensitive_path(&r), "expected `{allowed}` to be allowed");
        }
    }
}
