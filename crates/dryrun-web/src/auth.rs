//! Per-session authentication, Host/Origin validation, and strict CSP headers.

use std::fmt;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};

pub const COOKIE_NAME: &str = "dryrun_token";

/// Strict Content-Security-Policy blocking inline scripts, frames, and external origins.
pub const STRICT_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'";

/// Random per-session bearer/cookie token whose value is redacted in `Debug` and `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(String);

impl SessionToken {
    /// Generates a 256-bit random session token using OS entropy.
    pub fn generate() -> Result<Self, String> {
        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes).map_err(|e| format!("failed to generate token: {e}"))?;
        let mut hex = String::with_capacity(64);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        Ok(Self(hex))
    }

    /// Creates a token from a known string (primarily for testing).
    #[must_use]
    pub fn from_raw(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Returns the raw token string for constructing the initial browser URL or cookie.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Constant-time comparison against `candidate`.
    #[must_use]
    pub fn matches(&self, candidate: &str) -> bool {
        let a = self.0.as_bytes();
        let b = candidate.as_bytes();
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for (x, y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        diff == 0
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken([REDACTED])")
    }
}

impl fmt::Display for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Validates `Host` and `Origin` headers to prevent DNS rebinding and cross-site requests.
pub fn validate_host_and_origin(headers: &HeaderMap, port: u16) -> Result<(), StatusCode> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .ok_or(StatusCode::FORBIDDEN)?;

    let expected_ip = format!("127.0.0.1:{port}");
    let expected_local = format!("localhost:{port}");
    let host_ok = host.eq_ignore_ascii_case(&expected_ip)
        || host.eq_ignore_ascii_case(&expected_local)
        || host.eq_ignore_ascii_case("127.0.0.1")
        || host.eq_ignore_ascii_case("localhost");
    if !host_ok {
        return Err(StatusCode::FORBIDDEN);
    }

    if let Some(origin_val) = headers.get(header::ORIGIN) {
        let origin = origin_val
            .to_str()
            .map(str::trim)
            .map_err(|_| StatusCode::FORBIDDEN)?;
        let expected_origin_ip = format!("http://127.0.0.1:{port}");
        let expected_origin_local = format!("http://localhost:{port}");
        if !origin.eq_ignore_ascii_case(&expected_origin_ip)
            && !origin.eq_ignore_ascii_case(&expected_origin_local)
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    Ok(())
}

/// Extracts a candidate token from `Authorization: Bearer`, `X-Dryrun-Token`, or `Cookie`.
#[must_use]
pub fn extract_header_token(headers: &HeaderMap) -> Option<String> {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        && let Some(bearer) = auth.strip_prefix("Bearer ")
    {
        return Some(bearer.trim().to_owned());
    }

    if let Some(custom) = headers.get("x-dryrun-token").and_then(|v| v.to_str().ok()) {
        return Some(custom.trim().to_owned());
    }

    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_hdr.split(';') {
            let trimmed = part.trim();
            if let Some((name, val)) = trimmed.split_once('=')
                && name.trim() == COOKIE_NAME
            {
                return Some(val.trim().to_owned());
            }
        }
    }

    None
}

/// Applies strict security headers (CSP, frame denial, nosniff, no-store) to `headers`.
pub fn apply_security_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(STRICT_CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}
