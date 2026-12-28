use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dryrun_api::{Change, Error as ApiError, ShadowEngine, TxId, TxState};
use dryrun_core::WorkspaceEngine;
use dryrun_llm::{
    CompletionRequest, LlmError, LlmProvider, Message, Role, TokenUsage, collect_completion,
};
use thiserror::Error;

use crate::security::redact_secrets;
use crate::tools::{execute_shadow_tool, shadow_tool_definitions};

const DEFAULT_SYSTEM_PROMPT: &str = "\
You are a dryrun workspace assistant operating strictly inside a shadow filesystem. \
You may only inspect and edit files using the provided shadow_* tools. \
You have no shell, network, or commit tools. \
When your edits are ready for user review, respond with a concise summary.";

/// Error returned by the shadow agent runner.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("engine error: {0}")]
    Engine(#[from] ApiError),
    #[error("llm error: {0}")]
    Llm(#[from] LlmError),
    #[error("task {tx} was cancelled")]
    Cancelled { tx: TxId },
    #[error("task {tx} exceeded step limit ({max_steps})")]
    StepLimitExceeded { tx: TxId, max_steps: usize },
    #[error("task {tx} exceeded token limit ({used} > {max_tokens})")]
    TokenLimitExceeded {
        tx: TxId,
        used: u64,
        max_tokens: u64,
    },
}

/// Cooperative cancellation handle for an in-flight agent run.
#[derive(Debug, Clone, Default)]
pub struct CancelHandle {
    cancelled: Arc<AtomicBool>,
}

impl CancelHandle {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Configuration for running an agent task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfig {
    pub model: String,
    pub max_steps: usize,
    pub max_tokens: u64,
    pub system_prompt: Option<String>,
}

impl AgentConfig {
    #[must_use]
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            max_steps: 16,
            max_tokens: 100_000,
            system_prompt: None,
        }
    }
}

/// Result of a completed shadow agent run, always ending in `PREVIEW`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentOutcome {
    pub tx: TxId,
    pub final_state: TxState,
    pub steps_taken: usize,
    pub total_tokens: TokenUsage,
    pub assistant_message: String,
    pub changes: Vec<Change>,
}

/// Runs `task_prompt` against `engine` using only shadow file tools and ends in `PREVIEW`.
pub async fn run_task(
    engine: &mut WorkspaceEngine,
    provider: &dyn LlmProvider,
    config: &AgentConfig,
    task_prompt: &str,
) -> Result<AgentOutcome, AgentError> {
    run_task_with_cancel(engine, provider, config, task_prompt, &CancelHandle::new()).await
}

/// Runs `task_prompt` with cooperative cancellation, step/token caps, and ends in `PREVIEW`.
pub async fn run_task_with_cancel(
    engine: &mut WorkspaceEngine,
    provider: &dyn LlmProvider,
    config: &AgentConfig,
    task_prompt: &str,
    cancel: &CancelHandle,
) -> Result<AgentOutcome, AgentError> {
    let tx = engine.begin()?;
    let system = config
        .system_prompt
        .as_deref()
        .unwrap_or(DEFAULT_SYSTEM_PROMPT);

    let mut messages = vec![Message::system(system), Message::user(task_prompt)];
    let tools = shadow_tool_definitions();
    let mut total_tokens = TokenUsage::default();
    let mut steps_taken = 0usize;
    let final_text;

    loop {
        if cancel.is_cancelled() {
            engine.store_mut().transition(tx, TxState::Preview)?;
            return Err(AgentError::Cancelled { tx });
        }
        if steps_taken >= config.max_steps {
            engine.store_mut().transition(tx, TxState::Preview)?;
            return Err(AgentError::StepLimitExceeded {
                tx,
                max_steps: config.max_steps,
            });
        }

        steps_taken += 1;

        let mut req = CompletionRequest::new(config.model.clone(), messages.clone());
        req.tools = tools.clone();

        let stream = provider.stream_completion(req).await?;
        let resp = collect_completion(stream).await?;

        if let Some(usage) = resp.usage {
            total_tokens.prompt_tokens += usage.prompt_tokens;
            total_tokens.completion_tokens += usage.completion_tokens;
            total_tokens.total_tokens += usage.total_tokens;
        }

        if cancel.is_cancelled() {
            engine.store_mut().transition(tx, TxState::Preview)?;
            return Err(AgentError::Cancelled { tx });
        }

        if total_tokens.total_tokens > config.max_tokens {
            engine.store_mut().transition(tx, TxState::Preview)?;
            return Err(AgentError::TokenLimitExceeded {
                tx,
                used: total_tokens.total_tokens,
                max_tokens: config.max_tokens,
            });
        }

        if resp.tool_calls.is_empty() {
            final_text = resp.text;
            let detail = redact_secrets(&final_text);
            engine
                .store_mut()
                .record_event(tx, "agent_response", Some(&detail))?;
            break;
        }

        messages.push(Message {
            role: Role::Assistant,
            content: (!resp.text.is_empty()).then_some(resp.text),
            tool_calls: resp.tool_calls.clone(),
            tool_call_id: None,
        });

        for call in &resp.tool_calls {
            let output = execute_shadow_tool(engine, tx, call);
            let detail = redact_secrets(&format!(
                "tool={} args={} output={}",
                call.name, call.arguments_json, output
            ));
            engine
                .store_mut()
                .record_event(tx, "agent_tool_call", Some(&detail))?;
            messages.push(Message::tool_result(call.id.clone(), output));
        }

        if steps_taken >= config.max_steps {
            engine.store_mut().transition(tx, TxState::Preview)?;
            return Err(AgentError::StepLimitExceeded {
                tx,
                max_steps: config.max_steps,
            });
        }
    }

    engine.store_mut().transition(tx, TxState::Preview)?;
    let changes = engine.changes(tx)?;
    let final_state = engine.status(tx)?.state;

    Ok(AgentOutcome {
        tx,
        final_state,
        steps_taken,
        total_tokens,
        assistant_message: final_text,
        changes,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use dryrun_api::{Change, ReadView, RelPath, ShadowEngine, TxState};
    use dryrun_core::{StoreConfig, WorkspaceEngine};
    use dryrun_llm::{
        BoxEventStream, CompletionRequest, LlmError, LlmProvider, StreamEvent, TokenUsage,
    };
    use futures::stream;
    use tempfile::TempDir;

    use super::{AgentConfig, AgentError, CancelHandle, run_task, run_task_with_cancel};

    struct ScriptedProvider {
        turns: Mutex<VecDeque<Vec<StreamEvent>>>,
    }

    impl ScriptedProvider {
        fn new(turns: Vec<Vec<StreamEvent>>) -> Self {
            Self {
                turns: Mutex::new(VecDeque::from(turns)),
            }
        }
    }

    #[async_trait]
    impl LlmProvider for ScriptedProvider {
        fn name(&self) -> &str {
            "scripted"
        }

        async fn stream_completion(
            &self,
            _request: CompletionRequest,
        ) -> Result<BoxEventStream<'_>, LlmError> {
            let events = {
                let mut guard = self
                    .turns
                    .lock()
                    .map_err(|_| LlmError::Transport("scripted lock poisoned".to_owned()))?;
                guard.pop_front().unwrap_or_default()
            };
            let results: Vec<Result<StreamEvent, LlmError>> = events.into_iter().map(Ok).collect();
            Ok(Box::pin(stream::iter(results)))
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn runs_task_against_shadow_fs_and_ends_in_preview() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("hello.txt"), b"before")
            .unwrap_or_else(|e| panic!("write: {e}"));

        let mut engine = WorkspaceEngine::open(StoreConfig::new(data_dir.path()), workspace.path())
            .unwrap_or_else(|e| panic!("open engine: {e}"));

        let provider = ScriptedProvider::new(vec![
            vec![
                StreamEvent::ToolCallDelta {
                    index: 0,
                    id: Some("call_1".to_owned()),
                    name: Some("shadow_write".to_owned()),
                    arguments_delta: r#"{"path":"hello.txt","contents":"after"}"#.to_owned(),
                },
                StreamEvent::ToolCallDelta {
                    index: 1,
                    id: Some("call_2".to_owned()),
                    name: Some("shell".to_owned()),
                    arguments_delta: r#"{"cmd":"rm -rf /"}"#.to_owned(),
                },
                StreamEvent::Usage(TokenUsage {
                    prompt_tokens: 10,
                    completion_tokens: 5,
                    total_tokens: 15,
                }),
                StreamEvent::Done {
                    finish_reason: Some("tool_calls".to_owned()),
                },
            ],
            vec![
                StreamEvent::TextDelta("Updated hello.txt in shadow.".to_owned()),
                StreamEvent::Usage(TokenUsage {
                    prompt_tokens: 20,
                    completion_tokens: 8,
                    total_tokens: 28,
                }),
                StreamEvent::Done {
                    finish_reason: Some("stop".to_owned()),
                },
            ],
        ]);

        let outcome = run_task(
            &mut engine,
            &provider,
            &AgentConfig::new("test-model"),
            "Update hello.txt",
        )
        .await
        .unwrap_or_else(|e| panic!("run_task: {e}"));

        assert_eq!(outcome.final_state, TxState::Preview);
        assert_eq!(outcome.steps_taken, 2);
        assert_eq!(outcome.total_tokens.total_tokens, 43);
        assert_eq!(outcome.assistant_message, "Updated hello.txt in shadow.");

        let hello = RelPath::new("hello.txt").unwrap_or_else(|e| panic!("rel: {e}"));
        assert_eq!(
            outcome.changes,
            vec![Change::Modified {
                path: hello.clone()
            }]
        );
        assert_eq!(
            engine.read(outcome.tx, &hello, ReadView::Shadow),
            Ok(b"after".to_vec())
        );
        // Real folder must remain untouched.
        assert_eq!(
            std::fs::read(workspace.path().join("hello.txt"))
                .unwrap_or_else(|e| panic!("read real: {e}")),
            b"before"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn redacts_secrets_before_storing_agent_events() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(
            workspace.path().join("cfg.txt"),
            b"API_KEY=sk-secretvalue123456",
        )
        .unwrap_or_else(|e| panic!("write cfg: {e}"));

        let mut engine = WorkspaceEngine::open(StoreConfig::new(data_dir.path()), workspace.path())
            .unwrap_or_else(|e| panic!("open: {e}"));

        let provider = ScriptedProvider::new(vec![
            vec![StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("c1".to_owned()),
                name: Some("shadow_read".to_owned()),
                arguments_delta: r#"{"path":"cfg.txt"}"#.to_owned(),
            }],
            vec![StreamEvent::TextDelta(
                "Found token sk-secretvalue123456 in cfg.txt".to_owned(),
            )],
        ]);

        let outcome = run_task(
            &mut engine,
            &provider,
            &AgentConfig::new("m"),
            "inspect cfg.txt",
        )
        .await
        .unwrap_or_else(|e| panic!("run_task: {e}"));

        let events = engine
            .store()
            .events(outcome.tx)
            .unwrap_or_else(|e| panic!("events: {e}"));
        for ev in &events {
            if let Some(detail) = &ev.detail {
                assert!(
                    !detail.contains("sk-secretvalue123456"),
                    "event detail leaked secret: {detail}"
                );
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn enforces_step_limit_token_limit_and_cancellation() {
        // Step limit
        {
            let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
            let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
            let mut engine =
                WorkspaceEngine::open(StoreConfig::new(data_dir.path()), workspace.path())
                    .unwrap_or_else(|e| panic!("open: {e}"));

            let provider = ScriptedProvider::new(vec![vec![StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("c1".to_owned()),
                name: Some("shadow_list".to_owned()),
                arguments_delta: "{}".to_owned(),
            }]]);

            let mut cfg = AgentConfig::new("m");
            cfg.max_steps = 1;
            let err = run_task(&mut engine, &provider, &cfg, "loop")
                .await
                .err()
                .unwrap_or_else(|| panic!("expected step limit error"));
            assert!(
                matches!(err, AgentError::StepLimitExceeded { tx, max_steps: 1 } if {
                    engine.status(tx).map(|s| s.state) == Ok(TxState::Preview)
                })
            );
        }

        // Token limit
        {
            let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
            let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
            let mut engine =
                WorkspaceEngine::open(StoreConfig::new(data_dir.path()), workspace.path())
                    .unwrap_or_else(|e| panic!("open: {e}"));

            let provider = ScriptedProvider::new(vec![vec![
                StreamEvent::TextDelta("done".to_owned()),
                StreamEvent::Usage(TokenUsage {
                    prompt_tokens: 15,
                    completion_tokens: 15,
                    total_tokens: 30,
                }),
            ]]);

            let mut cfg = AgentConfig::new("m");
            cfg.max_tokens = 20;
            let err = run_task(&mut engine, &provider, &cfg, "tokens")
                .await
                .err()
                .unwrap_or_else(|| panic!("expected token limit error"));
            assert!(matches!(
                err,
                AgentError::TokenLimitExceeded {
                    used: 30,
                    max_tokens: 20,
                    ..
                }
            ));
        }

        // Cancellation
        {
            let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
            let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
            let mut engine =
                WorkspaceEngine::open(StoreConfig::new(data_dir.path()), workspace.path())
                    .unwrap_or_else(|e| panic!("open: {e}"));

            let provider =
                ScriptedProvider::new(vec![vec![StreamEvent::TextDelta("hi".to_owned())]]);
            let cancel = CancelHandle::new();
            cancel.cancel();

            let err = run_task_with_cancel(
                &mut engine,
                &provider,
                &AgentConfig::new("m"),
                "cancelled",
                &cancel,
            )
            .await
            .err()
            .unwrap_or_else(|| panic!("expected cancelled error"));
            assert!(matches!(err, AgentError::Cancelled { .. }));
        }
    }
}
