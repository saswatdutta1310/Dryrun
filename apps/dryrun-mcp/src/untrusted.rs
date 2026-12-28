//! Untrusted-data framing helpers (expanded in the untrusted-data commit).

/// Formats file contents returned by `read`.
#[must_use]
pub fn format_read_payload(path: &str, view: &str, text: &str) -> serde_json::Value {
    serde_json::json!({
        "path": path,
        "view": view,
        "contents": text,
    })
}
