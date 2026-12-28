//! Localhost-only HTTP server with per-session token auth, Host/Origin checks, and strict CSP.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde::Deserialize;
use tokio::net::TcpListener;

use crate::assets::lookup_asset;
use crate::auth::{
    COOKIE_NAME, SessionToken, apply_security_headers, extract_header_token,
    validate_host_and_origin,
};

/// Shared state for the authenticated local web server.
#[derive(Clone)]
pub struct WebState {
    pub token: SessionToken,
    pub port: u16,
    pub root: PathBuf,
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

/// Builds the authenticated axum [`Router`] for `state`.
pub fn build_router(state: Arc<WebState>) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/api/health", get(api_health))
        .fallback(serve_static)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_middleware,
        ))
        .with_state(state)
}

/// Binds to `127.0.0.1:<port>` and returns `(listener, local_addr, token)`.
pub async fn bind_local(port: u16) -> Result<(TcpListener, SocketAddr, SessionToken), String> {
    let token = SessionToken::generate()?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("failed to bind 127.0.0.1:{port}: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("failed to inspect bound address: {e}"))?;
    Ok((listener, local_addr, token))
}

/// Opens `url` in the user's default browser without printing the URL or token.
pub fn open_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

async fn security_middleware(
    State(state): State<Arc<WebState>>,
    req: Request,
    next: Next,
) -> Response {
    if let Err(status) = validate_host_and_origin(req.headers(), state.port) {
        return error_response(status, "Forbidden: invalid Host or Origin header.");
    }

    let path = req.uri().path();
    let is_root = path == "/" || path == "/index.html";

    let header_ok = extract_header_token(req.headers())
        .is_some_and(|candidate| state.token.matches(&candidate));

    let query_token_ok = if is_root {
        req.uri()
            .query()
            .and_then(extract_query_token)
            .is_some_and(|t| state.token.matches(&t))
    } else {
        false
    };

    if !header_ok && !query_token_ok {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "Unauthorized: missing or invalid session token.",
        );
    }

    let mut resp = next.run(req).await;
    apply_security_headers(resp.headers_mut());
    resp
}

fn extract_query_token(query: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == "token"
        {
            return Some(v.to_owned());
        }
    }
    None
}

async fn serve_index(
    State(state): State<Arc<WebState>>,
    Query(query): Query<TokenQuery>,
) -> Response {
    let Some(asset) = lookup_asset("index.html") else {
        return error_response(StatusCode::NOT_FOUND, "index.html not found");
    };

    let mut resp = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, asset.content_type)],
        asset.bytes,
    )
        .into_response();

    if let Some(tok) = query.token
        && state.token.matches(&tok)
    {
        let cookie = format!(
            "{COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/",
            state.token.expose()
        );
        if let Ok(val) = HeaderValue::from_str(&cookie) {
            resp.headers_mut().insert(header::SET_COOKIE, val);
        }
    }

    resp
}

async fn serve_static(req: Request) -> Response {
    let path = req.uri().path();
    let Some(asset) = lookup_asset(path) else {
        return error_response(StatusCode::NOT_FOUND, "Asset not found");
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, asset.content_type)],
        asset.bytes,
    )
        .into_response()
}

async fn api_health(State(state): State<Arc<WebState>>) -> Response {
    Json(serde_json::json!({
        "ok": true,
        "workspace": state.root.display().to_string(),
    }))
    .into_response()
}

fn error_response(status: StatusCode, msg: &'static str) -> Response {
    let mut resp = (status, msg).into_response();
    apply_security_headers(resp.headers_mut());
    resp
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    use super::{WebState, build_router};
    use crate::auth::{STRICT_CSP, SessionToken};

    fn test_state() -> Arc<WebState> {
        Arc::new(WebState {
            token: SessionToken::from_raw("test-secret-token-123456"),
            port: 43210,
            root: PathBuf::from("/tmp/workspace"),
        })
    }

    #[test]
    fn session_token_redacts_debug_and_display() {
        let token = SessionToken::from_raw("super-secret-value");
        assert!(!format!("{token:?}").contains("super-secret-value"));
        assert!(!format!("{token}").contains("super-secret-value"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn refuses_missing_or_wrong_token_and_bad_host_or_origin() {
        let app = build_router(test_state());

        // 1. Missing token on root -> 401
        let req = Request::builder()
            .uri("/")
            .header(header::HOST, "127.0.0.1:43210")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let resp = app
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 2. Wrong token on API -> 401
        let req = Request::builder()
            .uri("/api/health")
            .header(header::HOST, "127.0.0.1:43210")
            .header(header::AUTHORIZATION, "Bearer wrong-token")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let resp = app
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 3. DNS rebinding Host header -> 403 even with valid token
        let req = Request::builder()
            .uri("/api/health")
            .header(header::HOST, "evil.example.com:43210")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123456")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let resp = app
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 4. Cross-site Origin header -> 403 even with valid token
        let req = Request::builder()
            .uri("/api/health")
            .header(header::HOST, "127.0.0.1:43210")
            .header(header::ORIGIN, "https://attacker.example")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123456")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let resp = app
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn authenticates_valid_session_and_sets_strict_csp_and_cookie() {
        let app = build_router(test_state());

        let req = Request::builder()
            .uri("/?token=test-secret-token-123456")
            .header(header::HOST, "127.0.0.1:43210")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let resp = app
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some(STRICT_CSP)
        );
        let set_cookie = resp
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("SameSite=Strict"));
    }
}
