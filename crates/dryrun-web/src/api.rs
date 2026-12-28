//! JSON API handlers connecting the web UI to `WorkspaceEngine` and `dryrun-agent`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
#[cfg(feature = "agent")]
use dryrun_agent::{AgentConfig, AgentError, CancelHandle, run_task_with_cancel};
use dryrun_api::{Change, ReadView, RelPath, Selection, ShadowEngine, TxId, TxState};
use dryrun_core::WorkspaceEngine;
use dryrun_diff::{
    CellSnapshot, CellValue, FileContentChange, LineChangeKind, RiskKind, SheetChangeKind,
    TreeChange, detect_secrets_in_bytes, diff_trees, summarize_tree_diff,
};
#[cfg(feature = "agent")]
use dryrun_llm::{ApiKey, LlmProvider, OpenAiConfig, OpenAiProvider};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::server::WebState;

/// Runtime task tracking state shared between the HTTP handlers and background agent task.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgressState {
    pub status: String,
    pub tx_id: Option<String>,
    pub task: String,
    pub steps: Vec<ProgressStepDto>,
    pub completed_steps: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProgressStepDto {
    pub id: String,
    pub label: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiStateResponse {
    pub workspace: String,
    pub agent_enabled: bool,
    pub active_task: TaskProgressState,
    pub transaction: Option<ReviewTransactionDto>,
    pub history: Vec<HistoryRecordDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRecordDto {
    pub id: String,
    pub state: String,
    pub workspace: String,
    pub summary: String,
    pub timestamp: String,
    pub can_undo: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewTransactionDto {
    pub id: String,
    pub workspace: String,
    pub task: String,
    pub state: String,
    pub headline: String,
    pub risk_flags: Vec<RiskFlagDto>,
    pub files: Vec<ReviewFileDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RiskFlagDto {
    pub kind: String,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFileDto {
    pub id: String,
    pub action: String,
    pub file_type: String,
    pub path: String,
    pub raw_path: String,
    pub summary: String,
    pub delta: String,
    pub selected: bool,
    pub conflict: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_by_side: Option<SideBySideDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet_diffs: Option<Vec<SheetCellDiffDto>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SideBySideDto {
    pub left_label: String,
    pub right_label: String,
    pub rows: Vec<SideBySideRowDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SideBySideRowDto {
    pub old_num: String,
    pub old_text: String,
    pub new_num: String,
    pub new_text: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetCellDiffDto {
    pub sheet: String,
    pub cell: String,
    pub old_value: String,
    pub old_formula: Option<String>,
    pub new_value: String,
    pub new_formula: Option<String>,
    pub status: String,
}

#[cfg(feature = "agent")]
#[derive(Debug, Deserialize)]
pub struct StartTaskRequest {
    pub task: String,
    pub model: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitRequest {
    pub selected_paths: Option<Vec<String>>,
}

/// `GET /api/state`
pub async fn get_state(State(state): State<Arc<WebState>>) -> Response {
    let active_task = state.task_state.lock().await.clone();
    let engine = state.engine.lock().await;

    let history = match build_history(&*engine, &state.root) {
        Ok(h) => h,
        Err(err) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, err),
    };

    let active_tx = active_task
        .tx_id
        .as_deref()
        .and_then(|s| parse_tx_id(s).ok())
        .or_else(|| {
            engine.history().ok().and_then(|recs| {
                recs.into_iter()
                    .rev()
                    .find(|r| !r.state.is_terminal())
                    .map(|r| r.id)
            })
        });

    let transaction = match active_tx {
        Some(tx) => match engine.status(tx) {
            Ok(st) if !st.state.is_terminal() => {
                build_review_dto(&engine, &state.root, tx, &active_task.task).ok()
            }
            _ => None,
        },
        None => None,
    };

    Json(ApiStateResponse {
        workspace: state.root.display().to_string(),
        agent_enabled: cfg!(feature = "agent"),
        active_task,
        transaction,
        history,
    })
    .into_response()
}

/// `POST /api/task`
#[cfg(feature = "agent")]
pub async fn start_task(
    State(state): State<Arc<WebState>>,
    Json(req): Json<StartTaskRequest>,
) -> Response {
    let prompt = req.task.trim().to_owned();
    if prompt.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "Task description cannot be empty.");
    }

    {
        let task_guard = state.task_state.lock().await;
        if task_guard.status == "running" {
            return api_error(
                StatusCode::CONFLICT,
                "Another task is already running in this workspace.",
            );
        }
    }

    let (provider, agent_config) = match resolve_provider(&state, req.model.as_deref()) {
        Ok(pair) => pair,
        Err(msg) => return api_error(StatusCode::BAD_REQUEST, msg),
    };

    let cancel = CancelHandle::new();
    {
        let mut cancel_guard = state.cancel_handle.lock().await;
        *cancel_guard = Some(cancel.clone());
    }
    {
        let mut task_guard = state.task_state.lock().await;
        *task_guard = TaskProgressState {
            status: "running".to_owned(),
            tx_id: None,
            task: prompt.clone(),
            steps: vec![
                ProgressStepDto {
                    id: "begin".to_owned(),
                    label: "Open shadow transaction".to_owned(),
                    detail: "Isolating edits from the real workspace.".to_owned(),
                },
                ProgressStepDto {
                    id: "agent".to_owned(),
                    label: "Run workspace agent".to_owned(),
                    detail: "Inspecting files and staging changes in shadow copy.".to_owned(),
                },
                ProgressStepDto {
                    id: "preview".to_owned(),
                    label: "Build review card".to_owned(),
                    detail: "Computing diffs, cell changes, and risk flags.".to_owned(),
                },
            ],
            completed_steps: 1,
            error: None,
        };
    }

    let state_bg = state.clone();
    tokio::spawn(async move {
        let result = {
            let mut engine = state_bg.engine.lock().await;
            run_task_with_cancel(
                &mut engine,
                provider.as_ref(),
                &agent_config,
                &prompt,
                &cancel,
            )
            .await
        };

        let mut task_guard = state_bg.task_state.lock().await;
        match result {
            Ok(outcome) => {
                task_guard.status = "preview".to_owned();
                task_guard.tx_id = Some(outcome.tx.to_string());
                task_guard.completed_steps = 3;
                task_guard.error = None;
            }
            Err(AgentError::Cancelled { tx })
            | Err(AgentError::StepLimitExceeded { tx, .. })
            | Err(AgentError::TokenLimitExceeded { tx, .. }) => {
                task_guard.status = "preview".to_owned();
                task_guard.tx_id = Some(tx.to_string());
                task_guard.completed_steps = 3;
                task_guard.error = None;
            }
            Err(err) => {
                task_guard.status = "error".to_owned();
                task_guard.error = Some(err.to_string());
            }
        }
    });

    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "ok": true, "status": "running" })),
    )
        .into_response()
}

/// `POST /api/task/cancel`
#[cfg(feature = "agent")]
pub async fn cancel_task(State(state): State<Arc<WebState>>) -> Response {
    let cancel_guard = state.cancel_handle.lock().await;
    if let Some(handle) = &*cancel_guard {
        handle.cancel();
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// `GET /api/transactions/{id}/review`
pub async fn get_review(
    State(state): State<Arc<WebState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Ok(tx) = parse_tx_id(&id) else {
        return api_error(StatusCode::BAD_REQUEST, format!("Invalid tx ID '{id}'."));
    };
    let task = state.task_state.lock().await.task.clone();
    let engine = state.engine.lock().await;
    match build_review_dto(&engine, &state.root, tx, &task) {
        Ok(dto) => Json(dto).into_response(),
        Err(err) => api_error(StatusCode::NOT_FOUND, err),
    }
}

/// `POST /api/transactions/{id}/commit`
pub async fn commit_tx(
    State(state): State<Arc<WebState>>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CommitRequest>,
) -> Response {
    let Ok(tx) = parse_tx_id(&id) else {
        return api_error(StatusCode::BAD_REQUEST, format!("Invalid tx ID '{id}'."));
    };

    let selection = match req.selected_paths {
        Some(raw_paths) if !raw_paths.is_empty() => {
            let mut rels = Vec::with_capacity(raw_paths.len());
            for raw in raw_paths {
                match RelPath::new(&raw) {
                    Ok(r) => rels.push(r),
                    Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()),
                }
            }
            Selection::Paths(rels)
        }
        Some(_) => return api_error(StatusCode::BAD_REQUEST, "No files selected to commit."),
        None => Selection::All,
    };

    let mut engine = state.engine.lock().await;
    let report = match engine.commit(tx, &selection) {
        Ok(r) => r,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()),
    };

    if report.conflicts.is_empty() {
        let mut task_guard = state.task_state.lock().await;
        task_guard.status = "idle".to_owned();
        task_guard.tx_id = None;
    }

    let committed: Vec<String> = report
        .committed
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect();
    let skipped: Vec<String> = report
        .skipped
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect();
    let conflicts: Vec<String> = report
        .conflicts
        .iter()
        .map(|c| c.path.as_str().to_owned())
        .collect();

    Json(serde_json::json!({
        "ok": conflicts.is_empty(),
        "txId": tx.to_string(),
        "workspace": state.root.display().to_string(),
        "outcome": if conflicts.is_empty() { "committed" } else { "conflict" },
        "committed": committed,
        "skipped": skipped,
        "conflicts": conflicts,
    }))
    .into_response()
}

/// `POST /api/transactions/{id}/rollback`
pub async fn rollback_tx(
    State(state): State<Arc<WebState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Ok(tx) = parse_tx_id(&id) else {
        return api_error(StatusCode::BAD_REQUEST, format!("Invalid tx ID '{id}'."));
    };

    let mut engine = state.engine.lock().await;
    if let Err(e) = engine.rollback(tx) {
        return api_error(StatusCode::BAD_REQUEST, e.to_string());
    }

    let mut task_guard = state.task_state.lock().await;
    task_guard.status = "idle".to_owned();
    task_guard.tx_id = None;

    Json(serde_json::json!({
        "ok": true,
        "txId": tx.to_string(),
        "workspace": state.root.display().to_string(),
        "outcome": "rolled_back",
    }))
    .into_response()
}

/// `POST /api/transactions/{id}/undo`
pub async fn undo_tx(
    State(state): State<Arc<WebState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Ok(tx) = parse_tx_id(&id) else {
        return api_error(StatusCode::BAD_REQUEST, format!("Invalid tx ID '{id}'."));
    };

    let mut engine = state.engine.lock().await;
    let undo_id = match engine.undo(tx) {
        Ok(id) => id,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()),
    };
    if let Ok(st) = engine.status(undo_id)
        && st.state == TxState::Running
    {
        let _ = engine.store_mut().transition(undo_id, TxState::Preview);
    }
    let undo_state = engine
        .status(undo_id)
        .map(|s| s.state.to_string())
        .unwrap_or_else(|_| "PREVIEW".to_owned());

    let mut task_guard = state.task_state.lock().await;
    task_guard.status = "preview".to_owned();
    task_guard.tx_id = Some(undo_id.to_string());
    task_guard.task = format!("Undo {tx}");

    Json(serde_json::json!({
        "ok": true,
        "txId": undo_id.to_string(),
        "state": undo_state,
    }))
    .into_response()
}

#[cfg(feature = "agent")]
fn resolve_provider(
    state: &WebState,
    model_override: Option<&str>,
) -> Result<(Arc<dyn LlmProvider + Send + Sync>, AgentConfig), String> {
    let model = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| non_empty_env("DRYRUN_MODEL"))
        .or_else(|| non_empty_env("OPENAI_MODEL"))
        .unwrap_or_else(|| "gpt-4o-mini".to_owned());

    if let Some(custom) = &state.provider_override {
        return Ok((custom.clone(), AgentConfig::new(model)));
    }

    let base_url = non_empty_env("DRYRUN_BASE_URL").or_else(|| non_empty_env("OPENAI_BASE_URL"));
    let api_key_raw = non_empty_env("OPENAI_API_KEY");

    let cfg = match (api_key_raw, base_url) {
        (Some(key_str), maybe_url) => {
            let api_key = ApiKey::new(key_str).map_err(|e| format!("Invalid API key: {e}"))?;
            let mut c = OpenAiConfig::hosted(api_key);
            if let Some(url) = maybe_url {
                c = c.with_base_url(url);
            }
            c
        }
        (None, Some(url)) => OpenAiConfig::local(url),
        (None, None) => {
            return Err(
                "No LLM provider configured. Set OPENAI_API_KEY or DRYRUN_BASE_URL.".to_owned(),
            );
        }
    };

    let provider = OpenAiProvider::new(cfg).map_err(|e| format!("LLM config error: {e}"))?;
    Ok((Arc::new(provider), AgentConfig::new(model)))
}

#[cfg(feature = "agent")]
fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn parse_tx_id(raw: &str) -> Result<TxId, ()> {
    let digits = raw.strip_prefix("tx-").unwrap_or(raw);
    digits.parse::<u64>().map(TxId::new).map_err(|_| ())
}

fn build_history(engine: &dyn ShadowEngine, root: &Path) -> Result<Vec<HistoryRecordDto>, String> {
    let records = engine.history().map_err(|e| e.to_string())?;
    let ws = root.display().to_string();
    Ok(records
        .into_iter()
        .rev()
        .map(|rec| HistoryRecordDto {
            id: rec.id.to_string(),
            state: rec.state.to_string(),
            workspace: ws.clone(),
            summary: rec
                .summary
                .unwrap_or_else(|| format!("Transaction {}", rec.id)),
            timestamp: rec.state.to_string(),
            can_undo: rec.state == TxState::Committed,
        })
        .collect())
}

fn build_review_dto(
    engine: &WorkspaceEngine,
    root: &Path,
    tx: TxId,
    task: &str,
) -> Result<ReviewTransactionDto, String> {
    let status = engine.status(tx).map_err(|e| e.to_string())?;
    let changes = engine.changes(tx).map_err(|e| e.to_string())?;

    let mut old_blobs: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    let mut new_blobs: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    let mut extra_secret_flags = Vec::new();

    for change in &changes {
        match change {
            Change::Added { path } => {
                let bytes = engine
                    .read(tx, path, ReadView::Shadow)
                    .map_err(|e| e.to_string())?;
                let pb = PathBuf::from(path.as_str());
                extra_secret_flags.extend(detect_secrets_in_bytes(&pb, &bytes));
                new_blobs.insert(pb, bytes);
            }
            Change::Modified { path } => {
                let old_bytes = engine
                    .read(tx, path, ReadView::Original)
                    .map_err(|e| e.to_string())?;
                let new_bytes = engine
                    .read(tx, path, ReadView::Shadow)
                    .map_err(|e| e.to_string())?;
                let pb = PathBuf::from(path.as_str());
                old_blobs.insert(pb.clone(), old_bytes);
                new_blobs.insert(pb, new_bytes);
            }
            Change::Deleted { path } => {
                let old_bytes = engine
                    .read(tx, path, ReadView::Original)
                    .map_err(|e| e.to_string())?;
                old_blobs.insert(PathBuf::from(path.as_str()), old_bytes);
            }
            Change::Renamed { from, to } => {
                let old_bytes = engine
                    .read(tx, from, ReadView::Original)
                    .map_err(|e| e.to_string())?;
                let new_bytes = engine
                    .read(tx, to, ReadView::Shadow)
                    .map_err(|e| e.to_string())?;
                old_blobs.insert(PathBuf::from(from.as_str()), old_bytes);
                new_blobs.insert(PathBuf::from(to.as_str()), new_bytes);
            }
        }
    }

    let old_refs: BTreeMap<PathBuf, &[u8]> = old_blobs
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let new_refs: BTreeMap<PathBuf, &[u8]> = new_blobs
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();

    let tree_diff = diff_trees(&old_refs, &new_refs);
    let summary = summarize_tree_diff(&tree_diff);

    let mut risk_flags = summary.risk_flags.clone();
    risk_flags.extend(extra_secret_flags);

    let mut risk_dtos: Vec<RiskFlagDto> = risk_flags
        .into_iter()
        .map(|f| RiskFlagDto {
            kind: match f.kind {
                RiskKind::ManyDeletions => "many-deletions",
                RiskKind::FormulasReplacedByValues => "formulas-replaced",
                RiskKind::LargeRewrite => "large-rewrite",
                RiskKind::LikelySecret => "likely-secret",
            }
            .to_owned(),
            path: f.path.to_string_lossy().into_owned(),
            reason: f.reason,
        })
        .collect();
    risk_dtos.extend(collect_blocked_access_flags(engine, tx));

    let mut files = Vec::new();
    for (idx, change) in changes.iter().enumerate() {
        let (action, raw_path, display_path) = match change {
            Change::Added { path } => ("added", path.as_str().to_owned(), path.as_str().to_owned()),
            Change::Modified { path } => (
                "modified",
                path.as_str().to_owned(),
                path.as_str().to_owned(),
            ),
            Change::Deleted { path } => (
                "deleted",
                path.as_str().to_owned(),
                path.as_str().to_owned(),
            ),
            Change::Renamed { from, to } => {
                ("renamed", to.as_str().to_owned(), format!("{from} -> {to}"))
            }
        };

        let mut file_type = "text".to_owned();
        let mut side_by_side = None;
        let mut sheet_diffs = None;
        let mut delta = action.to_owned();

        if let Some(TreeChange::Modified { change: fc, .. }) = tree_diff.changes.iter().find(
            |c| matches!(c, TreeChange::Modified { path, .. } if path == Path::new(&raw_path)),
        ) {
            match fc {
                FileContentChange::Text(text) => {
                    let mut rows = Vec::new();
                    let mut added = 0usize;
                    let mut removed = 0usize;
                    for hunk in &text.hunks {
                        let mut old_n = hunk.old_start;
                        let mut new_n = hunk.new_start;
                        for line in &hunk.lines {
                            match line.kind {
                                LineChangeKind::Context => {
                                    rows.push(SideBySideRowDto {
                                        old_num: old_n.to_string(),
                                        old_text: line.content.clone(),
                                        new_num: new_n.to_string(),
                                        new_text: line.content.clone(),
                                        kind: "ctx".to_owned(),
                                    });
                                    old_n += 1;
                                    new_n += 1;
                                }
                                LineChangeKind::Removed => {
                                    removed += 1;
                                    rows.push(SideBySideRowDto {
                                        old_num: old_n.to_string(),
                                        old_text: line.content.clone(),
                                        new_num: String::new(),
                                        new_text: String::new(),
                                        kind: "del".to_owned(),
                                    });
                                    old_n += 1;
                                }
                                LineChangeKind::Added => {
                                    added += 1;
                                    let safe_text = if detect_secrets_in_bytes(
                                        Path::new("line"),
                                        line.content.as_bytes(),
                                    )
                                    .is_empty()
                                    {
                                        line.content.clone()
                                    } else {
                                        "[REDACTED: likely secret]".to_owned()
                                    };
                                    rows.push(SideBySideRowDto {
                                        old_num: String::new(),
                                        old_text: String::new(),
                                        new_num: new_n.to_string(),
                                        new_text: safe_text,
                                        kind: "add".to_owned(),
                                    });
                                    new_n += 1;
                                }
                            }
                        }
                    }
                    delta = format!("+{added}/-{removed}");
                    side_by_side = Some(SideBySideDto {
                        left_label: "Original".to_owned(),
                        right_label: format!("Shadow ({tx})"),
                        rows,
                    });
                }
                FileContentChange::Xlsx(xlsx) => {
                    file_type = "xlsx".to_owned();
                    let mut cells = Vec::new();
                    for sheet in &xlsx.sheets {
                        let status_str = match sheet.kind {
                            SheetChangeKind::Added => "Sheet added",
                            SheetChangeKind::Removed => "Sheet removed",
                            SheetChangeKind::Modified => "Value updated",
                        };
                        for cell in &sheet.cell_diffs {
                            cells.push(SheetCellDiffDto {
                                sheet: sheet.name.clone(),
                                cell: cell.address.clone(),
                                old_value: cell
                                    .old
                                    .as_ref()
                                    .map_or_else(String::new, format_cell_value),
                                old_formula: cell.old.as_ref().and_then(|c| c.formula.clone()),
                                new_value: cell
                                    .new
                                    .as_ref()
                                    .map_or_else(String::new, format_cell_value),
                                new_formula: cell.new.as_ref().and_then(|c| c.formula.clone()),
                                status: status_str.to_owned(),
                            });
                        }
                    }
                    delta = format!("{} cell(s)", cells.len());
                    sheet_diffs = Some(cells);
                }
                FileContentChange::Pdf(_) => {
                    file_type = "pdf".to_owned();
                    delta = "PDF".to_owned();
                }
                FileContentChange::Binary(bin) => {
                    file_type = "binary".to_owned();
                    delta = format!("{} B", bin.new.size);
                }
            }
        } else if action == "added"
            && let Some(bytes) = new_blobs.get(Path::new(&raw_path))
            && let Ok(text) = std::str::from_utf8(bytes)
        {
            let rows: Vec<SideBySideRowDto> = text
                .lines()
                .enumerate()
                .map(|(n, line)| {
                    let safe_text =
                        if detect_secrets_in_bytes(Path::new("line"), line.as_bytes()).is_empty() {
                            line.to_owned()
                        } else {
                            "[REDACTED: likely secret]".to_owned()
                        };
                    SideBySideRowDto {
                        old_num: String::new(),
                        old_text: String::new(),
                        new_num: (n + 1).to_string(),
                        new_text: safe_text,
                        kind: "add".to_owned(),
                    }
                })
                .collect();
            delta = format!("+{} lines", rows.len());
            side_by_side = Some(SideBySideDto {
                left_label: "Original (did not exist)".to_owned(),
                right_label: format!("Shadow ({tx})"),
                rows,
            });
        }

        files.push(ReviewFileDto {
            id: format!("f-{}", idx + 1),
            action: action.to_owned(),
            file_type,
            path: display_path,
            raw_path: raw_path.clone(),
            summary: format!("{action} {raw_path}"),
            delta,
            selected: true,
            conflict: false,
            side_by_side,
            sheet_diffs,
        });
    }

    Ok(ReviewTransactionDto {
        id: tx.to_string(),
        workspace: root.display().to_string(),
        task: task.to_owned(),
        state: status.state.to_string(),
        headline: summary.headline,
        risk_flags: risk_dtos,
        files,
    })
}

fn collect_blocked_access_flags(engine: &WorkspaceEngine, tx: TxId) -> Vec<RiskFlagDto> {
    let Ok(events) = engine.store().events(tx) else {
        return Vec::new();
    };

    let mut flags = Vec::new();
    for ev in events {
        if ev.kind != "agent_tool_call" {
            continue;
        }
        let Some(detail) = ev.detail.as_deref() else {
            continue;
        };
        let Some((before_out, output)) = detail.split_once(" output=") else {
            continue;
        };
        let Ok(out_val) = serde_json::from_str::<serde_json::Value>(output) else {
            continue;
        };
        let Some(err_msg) = out_val.get("error").and_then(|v| v.as_str()) else {
            continue;
        };
        let lower = err_msg.to_lowercase();
        if !(lower.contains("blocked")
            || lower.contains("traversal")
            || lower.contains("outside")
            || lower.contains("escapes")
            || lower.contains("absolute")
            || lower.contains("sensitive"))
        {
            continue;
        }

        let path = before_out
            .split_once(" args=")
            .and_then(|(_, args)| serde_json::from_str::<serde_json::Value>(args).ok())
            .and_then(|v| {
                v.get("path")
                    .or_else(|| v.get("from"))
                    .or_else(|| v.get("to"))
                    .and_then(|p| p.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "(blocked path)".to_owned());

        let reason = format!("Agent attempt to access this file was blocked: {err_msg}");
        if !flags
            .iter()
            .any(|f: &RiskFlagDto| f.path == path && f.reason == reason)
        {
            flags.push(RiskFlagDto {
                kind: "blocked_access".to_owned(),
                path,
                reason,
            });
        }
    }
    flags
}

fn format_cell_value(cell: &CellSnapshot) -> String {
    match &cell.value {
        CellValue::Empty => String::new(),
        CellValue::Int(v) => v.to_string(),
        CellValue::Float(v) => v.to_string(),
        CellValue::Text(s) | CellValue::DateTime(s) | CellValue::Error(s) => s.clone(),
        CellValue::Bool(b) => b.to_string(),
    }
}

fn api_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(serde_json::json!({ "ok": false, "error": message.into() })),
    )
        .into_response()
}

/// Helper to create an engine mutex for [`WebState`].
pub fn wrap_engine(engine: WorkspaceEngine) -> Arc<Mutex<WorkspaceEngine>> {
    Arc::new(Mutex::new(engine))
}
