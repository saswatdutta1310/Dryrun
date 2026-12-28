//! Localhost-only HTTP server with per-session token auth, Host/Origin checks, and strict CSP.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
#[cfg(feature = "agent")]
use dryrun_agent::CancelHandle;
use dryrun_core::WorkspaceEngine;
#[cfg(feature = "agent")]
use dryrun_llm::LlmProvider;
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use crate::api::{TaskProgressState, commit_tx, get_review, get_state, rollback_tx, undo_tx};
#[cfg(feature = "agent")]
use crate::api::{cancel_task, start_task};
use crate::assets::lookup_asset;
use crate::auth::{
    COOKIE_NAME, SessionToken, apply_security_headers, extract_header_token,
    validate_host_and_origin,
};

/// Shared state for the authenticated local web server.
pub struct WebState {
    pub token: SessionToken,
    pub port: u16,
    pub root: PathBuf,
    pub engine: Arc<Mutex<WorkspaceEngine>>,
    pub task_state: Arc<Mutex<TaskProgressState>>,
    #[cfg(feature = "agent")]
    pub cancel_handle: Arc<Mutex<Option<CancelHandle>>>,
    #[cfg(feature = "agent")]
    pub provider_override: Option<Arc<dyn LlmProvider + Send + Sync>>,
    query_token_used: AtomicBool,
}

impl WebState {
    /// Creates a new [`WebState`] for `root` and `engine`.
    #[must_use]
    pub fn new(token: SessionToken, port: u16, root: PathBuf, engine: WorkspaceEngine) -> Self {
        Self {
            token,
            port,
            root,
            engine: Arc::new(Mutex::new(engine)),
            task_state: Arc::new(Mutex::new(TaskProgressState::default())),
            #[cfg(feature = "agent")]
            cancel_handle: Arc::new(Mutex::new(None)),
            #[cfg(feature = "agent")]
            provider_override: None,
            query_token_used: AtomicBool::new(false),
        }
    }
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

/// Builds the authenticated axum [`Router`] for `state`.
pub fn build_router(state: Arc<WebState>) -> Router {
    let router = Router::new()
        .route("/", get(serve_index))
        .route("/api/health", get(api_health))
        .route("/api/state", get(get_state))
        .route("/api/transactions/{id}/review", get(get_review))
        .route("/api/transactions/{id}/commit", post(commit_tx))
        .route("/api/transactions/{id}/rollback", post(rollback_tx))
        .route("/api/transactions/{id}/undo", post(undo_tx));

    #[cfg(feature = "agent")]
    let router = router
        .route("/api/task", post(start_task))
        .route("/api/task/cancel", post(cancel_task));

    router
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

/// Starts the localhost-only authenticated web server for `root` and `engine`.
pub fn serve_local_web(
    root: PathBuf,
    engine: WorkspaceEngine,
    port: u16,
    should_open_browser: bool,
) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to initialize async runtime: {e}"))?;

    rt.block_on(async move {
        let (listener, addr, token) = bind_local(port).await?;
        let bound_port = addr.port();
        let browser_url = format!("http://127.0.0.1:{bound_port}/?token={}", token.expose());
        let state = Arc::new(WebState::new(token, bound_port, root, engine));
        let app = build_router(state);

        // Never log the session token; only print the one-time link to the terminal when --no-open is used.
        for line in startup_messages(bound_port, &browser_url, should_open_browser) {
            println!("{line}");
        }

        if should_open_browser {
            let _ = open_browser(&browser_url);
        }

        axum::serve(listener, app)
            .await
            .map_err(|e| format!("web server error: {e}"))
    })
}

/// Builds terminal-only startup lines, including the one-time link when `--no-open` is set.
#[must_use]
pub fn startup_messages(
    bound_port: u16,
    browser_url: &str,
    should_open_browser: bool,
) -> Vec<String> {
    let mut lines = vec![format!(
        "Dryrun web interface listening on http://127.0.0.1:{bound_port} (press Ctrl+C to stop)."
    )];
    if !should_open_browser {
        lines.push(format!("One-time browser link: {browser_url}"));
    }
    lines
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

    let query_token_ok = if !header_ok && is_root {
        let candidate_ok = req
            .uri()
            .query()
            .and_then(extract_query_token)
            .is_some_and(|t| state.token.matches(&t));
        candidate_ok
            && state
                .query_token_used
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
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

    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode, header};
    use dryrun_api::{RelPath, ShadowEngine};
    use dryrun_core::{StoreConfig, WorkspaceEngine};
    use tempfile::TempDir;
    use tower::ServiceExt;

    use super::{WebState, build_router};
    use crate::auth::{STRICT_CSP, SessionToken};

    fn test_dirs(_label: &str) -> (TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let root = dir.path().join("root");
        let data = dir.path().join("data");
        let _ = std::fs::create_dir_all(&root);
        let _ = std::fs::create_dir_all(&data);
        (dir, root, data)
    }

    fn test_state() -> (TempDir, Arc<WebState>) {
        let (dir, root, data) = test_dirs("auth");
        let engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)
            .unwrap_or_else(|e| panic!("open engine: {e}"));
        let state = Arc::new(WebState::new(
            SessionToken::from_raw("test-secret-token-123456"),
            43210,
            root,
            engine,
        ));
        (dir, state)
    }

    #[test]
    fn session_token_redacts_debug_and_display() {
        let token = SessionToken::from_raw("super-secret-value");
        assert!(!format!("{token:?}").contains("super-secret-value"));
        assert!(!format!("{token}").contains("super-secret-value"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn refuses_missing_or_wrong_token_and_bad_host_or_origin() {
        let (_dir, state) = test_state();
        let app = build_router(state);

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
        let (_dir, state) = test_state();
        let app = build_router(state);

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

        // Second request with the same query token (without cookie) is rejected.
        let second_req = Request::builder()
            .uri("/?token=test-secret-token-123456")
            .header(header::HOST, "127.0.0.1:43210")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let second_resp = app
            .clone()
            .oneshot(second_req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(second_resp.status(), StatusCode::UNAUTHORIZED);

        // Subsequent requests carrying the session cookie remain authenticated.
        let cookie_req = Request::builder()
            .uri("/api/health")
            .header(header::HOST, "127.0.0.1:43210")
            .header(header::COOKIE, "dryrun_token=test-secret-token-123456")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let cookie_resp = app
            .oneshot(cookie_req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(cookie_resp.status(), StatusCode::OK);
    }

    #[test]
    fn startup_messages_prints_one_time_link_only_for_no_open() {
        let url = "http://127.0.0.1:43210/?token=secret-token";
        let open_lines = super::startup_messages(43210, url, true);
        assert_eq!(open_lines.len(), 1);
        assert!(!open_lines[0].contains("secret-token"));

        let no_open_lines = super::startup_messages(43210, url, false);
        assert_eq!(no_open_lines.len(), 2);
        assert!(no_open_lines[1].contains(url));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn engine_state_review_and_commit_flow() {
        let (_dir, state) = test_state();
        let root = state.root.clone();
        {
            let mut eng = state.engine.lock().await;
            let tx = eng.begin().unwrap_or_else(|e| panic!("begin: {e}"));
            eng.write(
                tx,
                &RelPath::new("hello.txt").unwrap_or_else(|e| panic!("relpath: {e}")),
                b"hello world\n",
            )
            .unwrap_or_else(|e| panic!("write: {e}"));
        }

        let app = build_router(state);

        let state_req = Request::builder()
            .uri("/api/state")
            .header(header::HOST, "127.0.0.1:43210")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123456")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let state_resp = app
            .clone()
            .oneshot(state_req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(state_resp.status(), StatusCode::OK);
        let body = to_bytes(state_resp.into_body(), 1024 * 1024)
            .await
            .unwrap_or_else(|e| panic!("read body: {e}"));
        let json: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or_else(|e| panic!("json: {e}"));
        assert_eq!(json["agentEnabled"], cfg!(feature = "agent"));
        assert_eq!(json["transaction"]["id"], "tx-1");
        assert_eq!(json["transaction"]["files"][0]["rawPath"], "hello.txt");
        assert!(!root.join("hello.txt").exists());

        let commit_req = Request::builder()
            .method("POST")
            .uri("/api/transactions/tx-1/commit")
            .header(header::HOST, "127.0.0.1:43210")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123456")
            .body(Body::from(r#"{"selectedPaths":["hello.txt"]}"#))
            .unwrap_or_else(|e| panic!("build commit req: {e}"));
        let commit_resp = app
            .oneshot(commit_req)
            .await
            .unwrap_or_else(|e| panic!("oneshot commit: {e}"));
        assert_eq!(commit_resp.status(), StatusCode::OK);
        assert!(root.join("hello.txt").is_file());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn review_includes_blocked_agent_file_access_flag() {
        let (_dir, state) = test_state();
        {
            let mut eng = state.engine.lock().await;
            let tx = eng.begin().unwrap_or_else(|e| panic!("begin: {e}"));
            eng.store_mut()
                .record_event(
                    tx,
                    "agent_tool_call",
                    Some(
                        r#"tool=shadow_read args={"path":".env"} output={"error":"access to sensitive path `.env` is blocked"}"#,
                    ),
                )
                .unwrap_or_else(|e| panic!("record_event: {e}"));
        }

        let app = build_router(state);
        let req = Request::builder()
            .uri("/api/transactions/tx-1/review")
            .header(header::HOST, "127.0.0.1:43210")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123456")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build req: {e}"));
        let resp = app
            .oneshot(req)
            .await
            .unwrap_or_else(|e| panic!("oneshot: {e}"));
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap_or_else(|e| panic!("read body: {e}"));
        let json: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or_else(|e| panic!("json: {e}"));
        let flags = json["riskFlags"]
            .as_array()
            .unwrap_or_else(|| panic!("riskFlags array"));
        assert!(
            flags
                .iter()
                .any(|f| f["kind"] == "blocked_access" && f["path"] == ".env")
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn undo_creates_new_transaction_ready_for_preview() {
        let (_dir, state) = test_state();
        {
            let mut eng = state.engine.lock().await;
            let tx = eng.begin().unwrap_or_else(|e| panic!("begin: {e}"));
            eng.write(
                tx,
                &RelPath::new("hello.txt").unwrap_or_else(|e| panic!("relpath: {e}")),
                b"hello\n",
            )
            .unwrap_or_else(|e| panic!("write: {e}"));
            eng.commit(tx, &dryrun_api::Selection::All)
                .unwrap_or_else(|e| panic!("commit: {e}"));
        }

        let app = build_router(state);
        let undo_req = Request::builder()
            .method("POST")
            .uri("/api/transactions/tx-1/undo")
            .header(header::HOST, "127.0.0.1:43210")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123456")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build undo req: {e}"));
        let undo_resp = app
            .clone()
            .oneshot(undo_req)
            .await
            .unwrap_or_else(|e| panic!("oneshot undo: {e}"));
        assert_eq!(undo_resp.status(), StatusCode::OK);
        let undo_body = to_bytes(undo_resp.into_body(), 1024 * 1024)
            .await
            .unwrap_or_else(|e| panic!("read undo body: {e}"));
        let undo_json: serde_json::Value =
            serde_json::from_slice(&undo_body).unwrap_or_else(|e| panic!("undo json: {e}"));
        assert_eq!(undo_json["txId"], "tx-2");
        assert_eq!(undo_json["state"], "PREVIEW");

        let state_req = Request::builder()
            .uri("/api/state")
            .header(header::HOST, "127.0.0.1:43210")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123456")
            .body(Body::empty())
            .unwrap_or_else(|e| panic!("build state req: {e}"));
        let state_resp = app
            .oneshot(state_req)
            .await
            .unwrap_or_else(|e| panic!("oneshot state: {e}"));
        assert_eq!(state_resp.status(), StatusCode::OK);
        let state_body = to_bytes(state_resp.into_body(), 1024 * 1024)
            .await
            .unwrap_or_else(|e| panic!("read state body: {e}"));
        let state_json: serde_json::Value =
            serde_json::from_slice(&state_body).unwrap_or_else(|e| panic!("state json: {e}"));
        assert_eq!(state_json["activeTask"]["status"], "preview");
        assert_eq!(state_json["transaction"]["id"], "tx-2");
        assert_eq!(state_json["transaction"]["state"], "PREVIEW");
    }
}
