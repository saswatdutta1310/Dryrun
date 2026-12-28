//! Pure secret-pattern detection that never exposes matched secret values.

use std::path::Path;

use crate::risk::{RiskFlag, RiskKind};
use crate::text::is_text_bytes;

/// Scans UTF-8 `bytes` for likely secrets and returns [`RiskFlag`]s that never include
/// the secret value itself.
pub fn detect_secrets_in_bytes(path: &Path, bytes: &[u8]) -> Vec<RiskFlag> {
    if !is_text_bytes(bytes) {
        return Vec::new();
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };

    let mut flags = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        if let Some(category) = detect_secret_in_line(line) {
            flags.push(RiskFlag {
                kind: RiskKind::LikelySecret,
                path: path.to_path_buf(),
                reason: format!(
                    "Likely secret ({category}) detected in '{}' at line {}.",
                    path.display(),
                    idx + 1
                ),
            });
        }
    }
    flags
}

/// Returns a static secret category label if `line` appears to contain a secret.
///
/// Never returns the matched secret substring.
pub(crate) fn detect_secret_in_line(line: &str) -> Option<&'static str> {
    if contains_private_key_header(line) {
        return Some("private key header");
    }
    if contains_aws_access_key(line) {
        return Some("AWS access key ID");
    }
    if contains_prefixed_token(
        line,
        &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"],
        20,
    ) {
        return Some("GitHub token");
    }
    if contains_prefixed_token(line, &["xoxb-", "xoxp-", "xoxa-", "xoxr-"], 16) {
        return Some("Slack token");
    }
    if contains_prefixed_token(line, &["sk_live_", "pk_live_", "rk_live_", "sk-"], 20) {
        return Some("API key token");
    }
    if contains_credential_assignment(line) {
        return Some("credential assignment");
    }
    None
}

fn contains_private_key_header(line: &str) -> bool {
    const HEADERS: &[&str] = &[
        "-----BEGIN RSA PRIVATE KEY-----",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
        "-----BEGIN EC PRIVATE KEY-----",
        "-----BEGIN PRIVATE KEY-----",
        "-----BEGIN PGP PRIVATE KEY BLOCK-----",
    ];
    HEADERS.iter().any(|h| line.contains(h))
}

fn contains_aws_access_key(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.len() < 20 {
        return false;
    }
    for i in 0..=bytes.len() - 20 {
        if &bytes[i..i + 4] == b"AKIA"
            && bytes[i + 4..i + 20]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let next_ok = i + 20 == bytes.len() || !bytes[i + 20].is_ascii_alphanumeric();
            if prev_ok && next_ok {
                return true;
            }
        }
    }
    false
}

fn contains_prefixed_token(line: &str, prefixes: &[&str], min_suffix_len: usize) -> bool {
    for prefix in prefixes {
        let mut search_from = 0usize;
        while let Some(rel_idx) = line[search_from..].find(prefix) {
            let start = search_from + rel_idx;
            let prev_ok = start == 0
                || !line.as_bytes()[start - 1].is_ascii_alphanumeric()
                    && line.as_bytes()[start - 1] != b'_';
            let rest = &line[start + prefix.len()..];
            let token_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
                .count();
            if prev_ok && token_len >= min_suffix_len {
                return true;
            }
            search_from = start + prefix.len();
        }
    }
    false
}

fn contains_credential_assignment(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    const KEYS: &[&str] = &[
        "password",
        "secret",
        "api_key",
        "apikey",
        "access_token",
        "auth_token",
        "private_key",
        "client_secret",
    ];

    for key in KEYS {
        if let Some(pos) = lower.find(key) {
            let before_ok = pos == 0 || !lower.as_bytes()[pos - 1].is_ascii_alphanumeric();
            if !before_ok {
                continue;
            }
            let after_key = line[pos + key.len()..].trim_start();
            let rest = if let Some(r) = after_key.strip_prefix('=') {
                r
            } else if let Some(r) = after_key.strip_prefix(':') {
                r
            } else {
                continue;
            };
            let val = rest
                .trim()
                .trim_end_matches([',', ';'])
                .trim_matches(['"', '\'']);
            if is_plausible_secret_value(val) {
                return true;
            }
        }
    }
    false
}

fn is_plausible_secret_value(val: &str) -> bool {
    if val.len() < 8 {
        return false;
    }
    let lower = val.to_ascii_lowercase();
    const PLACEHOLDERS: &[&str] = &[
        "changeme",
        "example",
        "placeholder",
        "your_key",
        "your-key",
        "redacted",
        "********",
    ];
    if PLACEHOLDERS.iter().any(|p| lower.contains(p)) {
        return false;
    }
    if val.starts_with('<') && val.ends_with('>') {
        return false;
    }
    if val.starts_with("${") && val.ends_with('}') {
        return false;
    }
    !val.chars().all(|c| c == '*' || c == 'x' || c == 'X')
}
