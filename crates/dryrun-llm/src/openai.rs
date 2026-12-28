use std::collections::VecDeque;
use std::fmt;

use async_trait::async_trait;
use futures::{StreamExt, stream};
use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::provider::{
    BoxEventStream, CompletionRequest, LlmError, LlmProvider, Message, Role, StreamEvent,
    TokenUsage, ToolDefinition,
};

pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

/// In-memory API key wrapper that redacts its secret in `Debug` and `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(raw: impl Into<String>) -> Result<Self, LlmError> {
        let key = raw.into();
        if key.trim().is_empty() {
            return Err(LlmError::Config("API key cannot be empty".to_owned()));
        }
        Ok(Self(key))
    }

    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey([REDACTED])")
    }
}

impl fmt::Display for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Configuration for [`OpenAiProvider`] (hosted or local OpenAI-compatible servers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiConfig {
    pub base_url: String,
    pub api_key: Option<ApiKey>,
    pub provider_name: String,
}

impl OpenAiConfig {
    #[must_use]
    pub fn hosted(api_key: ApiKey) -> Self {
        Self {
            base_url: DEFAULT_OPENAI_BASE_URL.to_owned(),
            api_key: Some(api_key),
            provider_name: "openai".to_owned(),
        }
    }

    #[must_use]
    pub fn local(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            api_key: None,
            provider_name: "openai-local".to_owned(),
        }
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    #[must_use]
    pub fn with_api_key(mut self, api_key: ApiKey) -> Self {
        self.api_key = Some(api_key);
        self
    }
}

/// Streaming adapter for OpenAI-compatible `/chat/completions` endpoints.
#[derive(Debug, Clone)]
pub struct OpenAiProvider {
    client: Client,
    config: OpenAiConfig,
}

impl OpenAiProvider {
    pub fn new(config: OpenAiConfig) -> Result<Self, LlmError> {
        if config.base_url.trim().is_empty() {
            return Err(LlmError::Config("base_url cannot be empty".to_owned()));
        }
        let client = Client::builder()
            .build()
            .map_err(|e| LlmError::Transport(format!("failed to build HTTP client: {e}")))?;
        Ok(Self { client, config })
    }

    fn endpoint_url(&self) -> String {
        format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        )
    }
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
    fn name(&self) -> &str {
        &self.config.provider_name
    }

    async fn stream_completion(
        &self,
        request: CompletionRequest,
    ) -> Result<BoxEventStream<'_>, LlmError> {
        let payload = OpenAiChatRequest::from_request(&request);
        let mut req_builder = self.client.post(self.endpoint_url()).json(&payload);
        if let Some(key) = &self.config.api_key {
            req_builder = req_builder.bearer_auth(key.expose());
        }

        let response = req_builder
            .send()
            .await
            .map_err(|e| LlmError::Transport(redact_error(&e.to_string(), &self.config.api_key)))?;

        let status = response.status();
        if !status.is_success() {
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "<unreadable body>".to_owned());
            return Err(LlmError::Http {
                status: status.as_u16(),
                message: redact_error(&body, &self.config.api_key),
            });
        }

        let byte_stream = response.bytes_stream();
        let initial_state = SseParseState {
            bytes: Box::pin(byte_stream),
            buffer: String::new(),
            pending: VecDeque::new(),
            finished: false,
        };

        let event_stream = stream::unfold(initial_state, |mut state| async move {
            loop {
                if let Some(event) = state.pending.pop_front() {
                    return Some((event, state));
                }
                if state.finished {
                    return None;
                }

                match state.bytes.next().await {
                    Some(Ok(chunk)) => {
                        let text = String::from_utf8_lossy(&chunk);
                        state.buffer.push_str(&text);
                        drain_sse_lines(&mut state);
                    }
                    Some(Err(e)) => {
                        state.finished = true;
                        return Some((
                            Err(LlmError::Transport(format!("stream read failed: {e}"))),
                            state,
                        ));
                    }
                    None => {
                        state.finished = true;
                        if !state.buffer.trim().is_empty() {
                            let trailing = std::mem::take(&mut state.buffer);
                            process_sse_line(&trailing, &mut state.pending, &mut state.finished);
                            if let Some(event) = state.pending.pop_front() {
                                return Some((event, state));
                            }
                        }
                        return None;
                    }
                }
            }
        });

        Ok(Box::pin(event_stream))
    }
}

struct SseParseState<S> {
    bytes: S,
    buffer: String,
    pending: VecDeque<Result<StreamEvent, LlmError>>,
    finished: bool,
}

fn drain_sse_lines<S>(state: &mut SseParseState<S>) {
    while let Some(newline_idx) = state.buffer.find('\n') {
        let line = state.buffer[..newline_idx]
            .trim_end_matches('\r')
            .to_owned();
        state.buffer.drain(..=newline_idx);
        process_sse_line(&line, &mut state.pending, &mut state.finished);
    }
}

fn process_sse_line(
    line: &str,
    pending: &mut VecDeque<Result<StreamEvent, LlmError>>,
    finished: &mut bool,
) {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return;
    }
    let Some(data) = trimmed.strip_prefix("data:") else {
        return;
    };
    let payload = data.trim();
    if payload == "[DONE]" {
        *finished = true;
        return;
    }

    match serde_json::from_str::<SseChunk>(payload) {
        Ok(chunk) => {
            if let Some(usage) = chunk.usage {
                pending.push_back(Ok(StreamEvent::Usage(TokenUsage {
                    prompt_tokens: usage.prompt_tokens,
                    completion_tokens: usage.completion_tokens,
                    total_tokens: usage.total_tokens,
                })));
            }
            for choice in chunk.choices {
                if let Some(content) = choice.delta.content
                    && !content.is_empty()
                {
                    pending.push_back(Ok(StreamEvent::TextDelta(content)));
                }
                for tc in choice.delta.tool_calls {
                    pending.push_back(Ok(StreamEvent::ToolCallDelta {
                        index: tc.index,
                        id: tc.id,
                        name: tc.function.as_ref().and_then(|f| f.name.clone()),
                        arguments_delta: tc.function.and_then(|f| f.arguments).unwrap_or_default(),
                    }));
                }
                if let Some(reason) = choice.finish_reason {
                    pending.push_back(Ok(StreamEvent::Done {
                        finish_reason: Some(reason),
                    }));
                }
            }
        }
        Err(e) => {
            pending.push_back(Err(LlmError::Parse(format!("invalid SSE JSON chunk: {e}"))));
        }
    }
}

fn redact_error(message: &str, api_key: &Option<ApiKey>) -> String {
    match api_key {
        Some(key) => message.replace(key.expose(), "[REDACTED]"),
        None => message.to_owned(),
    }
}

#[derive(Serialize)]
struct OpenAiChatRequest<'a> {
    model: &'a str,
    messages: Vec<OpenAiMessage<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<OpenAiTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    stream: bool,
    stream_options: StreamOptions,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct OpenAiMessage<'a> {
    role: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<OpenAiRequestToolCall<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a str>,
}

#[derive(Serialize)]
struct OpenAiRequestToolCall<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    function: OpenAiRequestFunction<'a>,
}

#[derive(Serialize)]
struct OpenAiRequestFunction<'a> {
    name: &'a str,
    arguments: &'a str,
}

#[derive(Serialize)]
struct OpenAiTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: OpenAiFunctionDef<'a>,
}

#[derive(Serialize)]
struct OpenAiFunctionDef<'a> {
    name: &'a str,
    description: &'a str,
    parameters: &'a serde_json::Value,
}

impl<'a> OpenAiChatRequest<'a> {
    fn from_request(req: &'a CompletionRequest) -> Self {
        Self {
            model: &req.model,
            messages: req
                .messages
                .iter()
                .map(OpenAiMessage::from_message)
                .collect(),
            tools: req.tools.iter().map(OpenAiTool::from_def).collect(),
            temperature: req.temperature,
            max_tokens: req.max_tokens,
            stream: true,
            stream_options: StreamOptions {
                include_usage: true,
            },
        }
    }
}

impl<'a> OpenAiMessage<'a> {
    fn from_message(msg: &'a Message) -> Self {
        Self {
            role: msg.role,
            content: msg.content.as_deref(),
            tool_calls: msg
                .tool_calls
                .iter()
                .map(|tc| OpenAiRequestToolCall {
                    id: &tc.id,
                    kind: "function",
                    function: OpenAiRequestFunction {
                        name: &tc.name,
                        arguments: &tc.arguments_json,
                    },
                })
                .collect(),
            tool_call_id: msg.tool_call_id.as_deref(),
        }
    }
}

impl<'a> OpenAiTool<'a> {
    fn from_def(def: &'a ToolDefinition) -> Self {
        Self {
            kind: "function",
            function: OpenAiFunctionDef {
                name: &def.name,
                description: &def.description,
                parameters: &def.parameters_schema,
            },
        }
    }
}

#[derive(Deserialize)]
struct SseChunk {
    #[serde(default)]
    choices: Vec<SseChoice>,
    usage: Option<SseUsage>,
}

#[derive(Deserialize)]
struct SseChoice {
    delta: SseDelta,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct SseDelta {
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<SseToolCallDelta>,
}

#[derive(Deserialize)]
struct SseToolCallDelta {
    index: usize,
    id: Option<String>,
    function: Option<SseFunctionDelta>,
}

#[derive(Deserialize)]
struct SseFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct SseUsage {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, header_exists, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::{ApiKey, OpenAiConfig, OpenAiProvider};
    use crate::provider::{
        CompletionRequest, LlmError, LlmProvider, Message, TokenUsage, ToolCall, ToolDefinition,
        collect_completion,
    };

    #[tokio::test]
    async fn streams_text_tool_calls_and_usage_from_recorded_mock_server() {
        let server = MockServer::start().await;

        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Checking \"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"files.\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_42\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"src/lib.rs\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":21,\"completion_tokens\":13,\"total_tokens\":34}}\n\n",
            "data: [DONE]\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header("authorization", "Bearer sk-mock-secret-123"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .expect(1)
            .mount(&server)
            .await;

        let key = ApiKey::new("sk-mock-secret-123").unwrap_or_else(|e| panic!("key: {e}"));
        let config = OpenAiConfig::hosted(key).with_base_url(server.uri());
        assert!(!format!("{config:?}").contains("sk-mock-secret-123"));

        let provider = OpenAiProvider::new(config).unwrap_or_else(|e| panic!("provider: {e}"));
        let mut req = CompletionRequest::new("gpt-4o-mini", vec![Message::user("inspect")]);
        req.tools.push(ToolDefinition {
            name: "read_file".to_owned(),
            description: "Read a file".to_owned(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
        });

        let stream = provider
            .stream_completion(req)
            .await
            .unwrap_or_else(|e| panic!("stream: {e}"));
        let resp = collect_completion(stream)
            .await
            .unwrap_or_else(|e| panic!("collect: {e}"));

        assert_eq!(resp.text, "Checking files.");
        assert_eq!(
            resp.tool_calls,
            vec![ToolCall {
                id: "call_42".to_owned(),
                name: "read_file".to_owned(),
                arguments_json: "{\"path\":\"src/lib.rs\"}".to_owned(),
            }]
        );
        assert_eq!(
            resp.usage,
            Some(TokenUsage {
                prompt_tokens: 21,
                completion_tokens: 13,
                total_tokens: 34,
            })
        );
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
    }

    #[tokio::test]
    async fn local_server_works_without_api_key_and_redacts_errors() {
        let server = MockServer::start().await;

        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"local ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&server)
            .await;

        let local_provider =
            OpenAiProvider::new(OpenAiConfig::local(format!("{}/v1", server.uri())))
                .unwrap_or_else(|e| panic!("local provider: {e}"));
        let req = CompletionRequest::new("llama3", vec![Message::user("hello")]);
        let stream = local_provider
            .stream_completion(req)
            .await
            .unwrap_or_else(|e| panic!("local stream: {e}"));
        let resp = collect_completion(stream)
            .await
            .unwrap_or_else(|e| panic!("local collect: {e}"));
        assert_eq!(resp.text, "local ok");

        // Verify HTTP error redacts any accidental key echo.
        let err_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key: sk-never-leak"))
            .mount(&err_server)
            .await;

        let key = ApiKey::new("sk-never-leak").unwrap_or_else(|e| panic!("key: {e}"));
        let err_provider =
            OpenAiProvider::new(OpenAiConfig::hosted(key).with_base_url(err_server.uri()))
                .unwrap_or_else(|e| panic!("err provider: {e}"));
        let err = err_provider
            .stream_completion(CompletionRequest::new("gpt-4o", vec![Message::user("hi")]))
            .await
            .err()
            .unwrap_or_else(|| panic!("expected HTTP 401 error"));
        assert!(matches!(err, LlmError::Http { status: 401, .. }));
        assert!(!err.to_string().contains("sk-never-leak"));
    }
}
