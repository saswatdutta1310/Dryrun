use std::collections::BTreeMap;
use std::pin::Pin;

use async_trait::async_trait;
use futures::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Error returned by LLM provider operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum LlmError {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("provider returned HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("stream parse error: {0}")]
    Parse(String),
    #[error("keyring error: {0}")]
    Keyring(String),
}

/// Role of a message in a chat completion request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// Tool call requested by the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments_json: String,
}

/// JSON Schema definition of a tool exposed to the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters_schema: serde_json::Value,
}

/// Single message in a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
}

impl Message {
    #[must_use]
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: Some(content.into()),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    #[must_use]
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: Some(content.into()),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    #[must_use]
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: Some(content.into()),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    #[must_use]
    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: Role::Tool,
            content: Some(content.into()),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
        }
    }
}

/// Token accounting reported by a provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

/// Incremental event emitted by a streaming completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    TextDelta(String),
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    },
    Usage(TokenUsage),
    Done {
        finish_reason: Option<String>,
    },
}

/// Request sent to an [`LlmProvider`].
#[derive(Debug, Clone, PartialEq)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

impl CompletionRequest {
    #[must_use]
    pub fn new(model: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            model: model.into(),
            messages,
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
        }
    }
}

/// Aggregated response collected from a [`BoxEventStream`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompletionResponse {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Option<TokenUsage>,
    pub finish_reason: Option<String>,
}

pub type BoxEventStream<'a> =
    Pin<Box<dyn Stream<Item = Result<StreamEvent, LlmError>> + Send + 'a>>;

/// Streaming LLM provider interface.
#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn name(&self) -> &str;

    async fn stream_completion(
        &self,
        request: CompletionRequest,
    ) -> Result<BoxEventStream<'_>, LlmError>;
}

/// Collects a [`BoxEventStream`] into a single [`CompletionResponse`].
pub async fn collect_completion(
    mut stream: BoxEventStream<'_>,
) -> Result<CompletionResponse, LlmError> {
    let mut text = String::new();
    let mut partial_calls: BTreeMap<usize, ToolCall> = BTreeMap::new();
    let mut usage = None;
    let mut finish_reason = None;

    while let Some(item) = stream.next().await {
        match item? {
            StreamEvent::TextDelta(delta) => text.push_str(&delta),
            StreamEvent::ToolCallDelta {
                index,
                id,
                name,
                arguments_delta,
            } => {
                let entry = partial_calls.entry(index).or_insert_with(|| ToolCall {
                    id: String::new(),
                    name: String::new(),
                    arguments_json: String::new(),
                });
                if let Some(call_id) = id {
                    entry.id.push_str(&call_id);
                }
                if let Some(call_name) = name {
                    entry.name.push_str(&call_name);
                }
                entry.arguments_json.push_str(&arguments_delta);
            }
            StreamEvent::Usage(u) => usage = Some(u),
            StreamEvent::Done {
                finish_reason: reason,
            } => {
                if reason.is_some() {
                    finish_reason = reason;
                }
            }
        }
    }

    Ok(CompletionResponse {
        text,
        tool_calls: partial_calls.into_values().collect(),
        usage,
        finish_reason,
    })
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use futures::stream;

    use super::{
        BoxEventStream, CompletionRequest, LlmError, LlmProvider, Message, StreamEvent, TokenUsage,
        ToolCall, collect_completion,
    };

    struct FakeProvider;

    #[async_trait]
    impl LlmProvider for FakeProvider {
        fn name(&self) -> &str {
            "fake"
        }

        async fn stream_completion(
            &self,
            _request: CompletionRequest,
        ) -> Result<BoxEventStream<'_>, LlmError> {
            let events = vec![
                Ok(StreamEvent::TextDelta("Hello, ".to_owned())),
                Ok(StreamEvent::TextDelta("world!".to_owned())),
                Ok(StreamEvent::ToolCallDelta {
                    index: 0,
                    id: Some("call_1".to_owned()),
                    name: Some("read_file".to_owned()),
                    arguments_delta: "{\"path\":".to_owned(),
                }),
                Ok(StreamEvent::ToolCallDelta {
                    index: 0,
                    id: None,
                    name: None,
                    arguments_delta: "\"a.txt\"}".to_owned(),
                }),
                Ok(StreamEvent::Done {
                    finish_reason: Some("tool_calls".to_owned()),
                }),
                Ok(StreamEvent::Usage(TokenUsage {
                    prompt_tokens: 10,
                    completion_tokens: 7,
                    total_tokens: 17,
                })),
            ];
            Ok(Box::pin(stream::iter(events)))
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn collects_streaming_text_tool_calls_and_usage() {
        let provider = FakeProvider;
        let dyn_provider: &dyn LlmProvider = &provider;
        assert_eq!(dyn_provider.name(), "fake");

        let req = CompletionRequest::new("test-model", vec![Message::user("hi")]);
        let stream = dyn_provider
            .stream_completion(req)
            .await
            .unwrap_or_else(|e| panic!("stream_completion: {e}"));
        let resp = collect_completion(stream)
            .await
            .unwrap_or_else(|e| panic!("collect: {e}"));

        assert_eq!(resp.text, "Hello, world!");
        assert_eq!(
            resp.tool_calls,
            vec![ToolCall {
                id: "call_1".to_owned(),
                name: "read_file".to_owned(),
                arguments_json: "{\"path\":\"a.txt\"}".to_owned(),
            }]
        );
        assert_eq!(
            resp.usage,
            Some(TokenUsage {
                prompt_tokens: 10,
                completion_tokens: 7,
                total_tokens: 17,
            })
        );
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
    }
}
