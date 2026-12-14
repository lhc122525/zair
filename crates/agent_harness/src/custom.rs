//! Drives any OpenAI Chat Completions compatible endpoint over HTTP.
//!
//! Unlike the other harnesses there is no CLI: configuration lives in
//! `<data_dir>/custom-models.json` and the agent loop (tool calls, permissions,
//! streaming) runs inside Zair.

pub mod tools;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use futures::{StreamExt, stream::BoxStream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::{
    AgentEvent, DoneStatus, Harness, HarnessError, HarnessId, Model, ReasoningLevel, RunControls,
    RunRequest, SlashCommand, SteeringMode, ToolCall, TodoStatus, UserInputQuestion,
    claude::{PERMISSION_ALLOW, PERMISSION_DENY, PERMISSION_HEADER},
};

/// Upper bound on model rounds per run so a tool loop can't run forever.
const MAX_TOOL_ROUNDS: usize = 50;
const ATTACHMENT_MAX_BYTES: u64 = 5 * 1024 * 1024;
const CONFIG_FILE_NAME: &str = "custom-models.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomApiFormat {
    #[default]
    OpenAi,
}

impl CustomApiFormat {
    pub fn label(self) -> &'static str {
        match self {
            CustomApiFormat::OpenAi => "OpenAI Chat Completions",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomModelConfig {
    pub id: String,
    pub api_format: CustomApiFormat,
    pub base_url: String,
    pub model_id: String,
    pub display_name: String,
    pub api_key: String,
    pub context_window: Option<u64>,
    pub supports_images: bool,
}

impl Default for CustomModelConfig {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            api_format: CustomApiFormat::OpenAi,
            base_url: String::new(),
            model_id: String::new(),
            display_name: String::new(),
            api_key: String::new(),
            context_window: None,
            supports_images: false,
        }
    }
}

impl CustomModelConfig {
    pub fn label(&self) -> String {
        let display = self.display_name.trim();
        if display.is_empty() {
            self.model_id.trim().to_owned()
        } else {
            display.to_owned()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomModelsConfig {
    pub models: Vec<CustomModelConfig>,
}

pub fn config_path() -> std::path::PathBuf {
    paths::data_dir().join(CONFIG_FILE_NAME)
}

pub fn load_custom_models() -> CustomModelsConfig {
    match std::fs::read(config_path()) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            log::warn!("couldn't parse {}: {error}", config_path().display());
            CustomModelsConfig::default()
        }),
        Err(_) => CustomModelsConfig::default(),
    }
}

pub fn save_custom_models(config: &CustomModelsConfig) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(config)
        .map_err(|error| format!("Couldn't serialize custom models: {error}"))?;
    crate::accounts::write_file_atomic(&config_path(), &bytes, true)
}

/// Maps a wire tool call to the shared event protocol, so the existing UI
/// renders it like any other harness's tools.
pub(crate) fn map_tool_call(name: &str, arguments: &Value) -> ToolCall {
    let string = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    match name {
        "read_file" => ToolCall::ReadFile { path: string("path") },
        "write_file" => ToolCall::WriteFile {
            path: string("path"),
            content: Some(string("content")),
        },
        "edit_file" => ToolCall::EditFile {
            path: string("path"),
            old_string: Some(string("old_string")),
            new_string: Some(string("new_string")),
        },
        "glob" => ToolCall::Glob {
            pattern: string("pattern"),
        },
        "grep" => ToolCall::Search {
            pattern: string("pattern"),
            path: arguments
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        "run_command" => ToolCall::Exec {
            command: string("command"),
        },
        "todo_write" => ToolCall::Todo {
            items: arguments
                .get("items")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|item| {
                            let text = item
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            let status = item
                                .get("status")
                                .and_then(Value::as_str)
                                .map(TodoStatus::parse)
                                .unwrap_or_default();
                            crate::TodoItem::new(text, status)
                        })
                        .collect()
                })
                .unwrap_or_default(),
        },
        other => ToolCall::Unknown {
            name: other.to_owned(),
            input: Some(arguments.clone()),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum WireContent {
    Text(String),
    Parts(Vec<WirePart>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WirePart {
    Text {
        text: String,
    },
    ImageUrl {
        image_url: ImageUrl,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ImageUrl {
    url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct WireMessage {
    role: String,
    content: Option<WireContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<WireToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

impl WireMessage {
    fn system(text: String) -> Self {
        Self {
            role: "system".into(),
            content: Some(WireContent::Text(text)),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    fn user(content: WireContent) -> Self {
        Self {
            role: "user".into(),
            content: Some(content),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    fn assistant(content: Option<String>, tool_calls: Vec<WireToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            // Strict providers require `content` next to `tool_calls`.
            content: Some(WireContent::Text(content.unwrap_or_default())),
            tool_calls: (!tool_calls.is_empty()).then_some(tool_calls),
            tool_call_id: None,
        }
    }

    fn tool(tool_call_id: String, output: String) -> Self {
        Self {
            role: "tool".into(),
            content: Some(WireContent::Text(output)),
            tool_calls: None,
            tool_call_id: Some(tool_call_id),
        }
    }

    fn text_chars(&self) -> usize {
        match &self.content {
            Some(WireContent::Text(text)) => text.chars().count(),
            Some(WireContent::Parts(parts)) => parts
                .iter()
                .map(|part| match part {
                    WirePart::Text { text } => text.chars().count(),
                    WirePart::ImageUrl { .. } => 0,
                })
                .sum(),
            None => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct WireToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    function: WireFunction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct WireFunction {
    name: String,
    #[serde(default)]
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct ChatChunk {
    choices: Vec<ChatChunkChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChunkChoice {
    delta: Option<ChatDelta>,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChatDelta {
    content: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<Value>,
    tool_calls: Option<Vec<ChunkToolCall>>,
}

#[derive(Debug, Deserialize)]
struct ChunkToolCall {
    index: Option<usize>,
    id: Option<String>,
    function: Option<ChunkFunction>,
}

#[derive(Debug, Deserialize)]
struct ChunkFunction {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct AccumulatedToolCall {
    id: String,
    name: String,
    arguments: String,
}

pub struct CustomHarness {
    client: reqwest::Client,
    sessions: Arc<Mutex<HashMap<String, Vec<WireMessage>>>>,
    /// Resolved completions URL per configured base URL, so the endpoint
    /// probe (`/v1` or not) runs once per server instead of per request.
    endpoints: Arc<Mutex<HashMap<String, String>>>,
}

impl CustomHarness {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            client,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            endpoints: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn configured_model(&self, requested: Option<&str>) -> Result<CustomModelConfig, HarnessError> {
        let models = load_custom_models().models;
        if models.is_empty() {
            return Err(HarnessError::AgentMissing(HarnessId::Custom));
        }
        let requested = requested.filter(|model| !model.is_empty());
        models
            .into_iter()
            .find(|model| requested.is_none_or(|requested| model.id == requested))
            .ok_or_else(|| {
                HarnessError::Protocol(i18n::t!(
                    "the configured custom model was removed; pick another model"
                )
                .to_string())
            })
    }

    fn history(&self, session_id: &str, cwd: &str) -> Vec<WireMessage> {
        let mut sessions = self.sessions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions
            .entry(session_id.to_owned())
            .or_insert_with(|| vec![WireMessage::system(system_prompt(cwd))])
            .clone()
    }
}

impl Default for CustomHarness {
    fn default() -> Self {
        Self::new()
    }
}

fn system_prompt(cwd: &str) -> String {
    format!(
        "You are a software engineering agent working in the project at {cwd}.\n\
        Platform: {}. Today's date: {}.\n\
        Use the provided tools to read, search, create and edit files, and to run shell commands.\n\
        Paths in tool calls may be absolute or relative to the project directory.\n\
        Read a file before editing it, and keep edits minimal and focused on the request.\n\
        When the task is complete, reply with a concise summary of what you did.",
        std::env::consts::OS,
        chrono::Utc::now().format("%Y-%m-%d")
    )
}

/// Candidate completions endpoints for a user-entered address, most literal
/// first: servers disagree about the `/v1` prefix, so both shapes are tried
/// before giving up. A pasted full endpoint also gets probed with the
/// prefix inserted.
fn completions_url_candidates(base_url: &str) -> Vec<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let mut stem = trimmed
        .strip_suffix("/chat/completions")
        .unwrap_or(trimmed)
        .to_owned();
    while stem.ends_with('/') {
        stem.pop();
    }
    let mut candidates = vec![format!("{stem}/chat/completions")];
    if let Some(root) = stem.strip_suffix("/v1") {
        candidates.push(format!("{root}/chat/completions"));
    } else {
        candidates.push(format!("{stem}/v1/chat/completions"));
    }
    candidates
}

/// Completions paths that a server declares about itself in an OpenAPI
/// document, which FastAPI-like frameworks serve at `/openapi.json`.
fn chat_paths_from_openapi(document: &Value) -> Vec<String> {
    let Some(entries) = document.get("paths").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut paths: Vec<String> = entries
        .keys()
        .filter(|path| path.ends_with("chat/completions"))
        .map(|path| format!("/{}", path.trim_start_matches('/')))
        .collect();
    paths.sort_by_key(|path| path.len());
    paths
}

async fn send_event(
    event_tx: &mpsc::Sender<Result<AgentEvent, HarnessError>>,
    event: AgentEvent,
) -> bool {
    event_tx.send(Ok(event)).await.is_ok()
}

#[async_trait]
impl Harness for CustomHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Custom
    }

    fn display_name(&self) -> &str {
        "Custom Model"
    }

    fn supports_steering(&self) -> bool {
        false
    }

    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }

    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }

    fn installed(&self) -> bool {
        !load_custom_models().models.is_empty()
    }

    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(load_custom_models()
            .models
            .into_iter()
            .map(|entry| {
                let label = entry.label();
                let model_id = entry.model_id;
                Model {
                    id: entry.id,
                    label,
                    description: Some(model_id),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                }
            })
            .collect())
    }

    async fn commands(&self, _cwd: &std::path::Path) -> Result<Vec<SlashCommand>, HarnessError> {
        Ok(vec![SlashCommand {
            name: "compact".into(),
            description: i18n::t!("Compact this conversation's context").to_string(),
            input_hint: None,
            is_skill: false,
        }])
    }

    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let entry = self.configured_model(request.model.as_deref())?;
        let session_id = request
            .resume
            .clone()
            .filter(|session| !session.is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let history = self.history(&session_id, &request.cwd);

        let (event_tx, event_rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(256);
        let context = TurnContext {
            client: self.client.clone(),
            entry,
            request,
            controls,
            event_tx: event_tx.clone(),
            sessions: self.sessions.clone(),
            endpoints: self.endpoints.clone(),
            session_id,
            history,
        };
        drop(event_tx);
        tokio::spawn(run_turn(context));
        Ok(futures::stream::unfold(event_rx, |mut receiver| async move {
            receiver.recv().await.map(|event| (event, receiver))
        })
        .boxed())
    }
}

struct TurnContext {
    client: reqwest::Client,
    entry: CustomModelConfig,
    request: RunRequest,
    controls: RunControls,
    event_tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    sessions: Arc<Mutex<HashMap<String, Vec<WireMessage>>>>,
    endpoints: Arc<Mutex<HashMap<String, String>>>,
    session_id: String,
    history: Vec<WireMessage>,
}

impl TurnContext {
    fn store_history(&self) {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(self.session_id.clone(), self.history.clone());
    }

    /// Asks the server for its own OpenAPI description and returns the
    /// completions paths it declares, prefixed with the base URL.
    async fn discover_openapi_paths(&self, base: &str) -> Option<Vec<String>> {
        let mut request = self
            .client
            .get(format!("{base}/openapi.json"))
            .header(reqwest::header::ACCEPT, "application/json");
        let api_key = self.entry.api_key.trim();
        if !api_key.is_empty() {
            request = request.bearer_auth(api_key);
        }
        let body = request.send().await.ok()?.text().await.ok()?;
        let document: Value = serde_json::from_str(&body).ok()?;
        let paths = chat_paths_from_openapi(&document);
        (!paths.is_empty()).then(|| {
            paths
                .into_iter()
                .map(|path| format!("{base}{path}"))
                .collect()
        })
    }

    /// Posts a chat-completions payload. Paths the server declares itself are
    /// tried first, then the user-entered URL shape and common variants; a
    /// 404 (wrong path) moves to the next candidate while any other answer —
    /// including errors like 401 — proves the path right and is remembered
    /// for later requests.
    async fn post_completions(
        &self,
        payload: &[u8],
        accept_stream: bool,
    ) -> Result<reqwest::Response, String> {
        let cache_key = self.entry.base_url.trim().to_owned();
        let cached = self
            .endpoints
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&cache_key)
            .cloned();
        if let Some(url) = cached {
            return self.post_to(&url, payload, accept_stream).await;
        }
        let mut candidates = self
            .discover_openapi_paths(&cache_key)
            .await
            .unwrap_or_default();
        candidates.extend(completions_url_candidates(&cache_key));
        let mut known = std::collections::HashSet::new();
        candidates.retain(|candidate| known.insert(candidate.clone()));
        candidates.truncate(8);
        let mut first_not_found: Option<String> = None;
        for (index, url) in candidates.iter().enumerate() {
            match self.post_to(url, payload, accept_stream).await {
                Ok(response) if response.status() == reqwest::StatusCode::NOT_FOUND => {
                    if index == 0 {
                        let body = response.text().await.unwrap_or_default();
                        first_not_found =
                            Some(api_error_message(reqwest::StatusCode::NOT_FOUND, &body));
                    }
                }
                Ok(response) => {
                    self.endpoints
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(cache_key.clone(), url.clone());
                    return Ok(response);
                }
                Err(message) => return Err(message),
            }
        }
        Err(match first_not_found {
            Some(mut message) => {
                message.push(' ');
                message.push_str(&i18n::t!(
                    "Every attempted path returned 404: {urls}",
                    urls = candidates.join(", ")
                ));
                message
            }
            None => {
                i18n::t!("the server returned {status}", status = reqwest::StatusCode::NOT_FOUND)
                    .to_string()
            }
        })
    }

    async fn post_to(
        &self,
        url: &str,
        payload: &[u8],
        accept_stream: bool,
    ) -> Result<reqwest::Response, String> {
        let mut request = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        if accept_stream {
            request = request.header(reqwest::header::ACCEPT, "text/event-stream");
        }
        request = request.body(payload.to_vec());
        let api_key = self.entry.api_key.trim();
        if !api_key.is_empty() {
            request = request.bearer_auth(api_key);
        }
        request
            .send()
            .await
            .map_err(|error| i18n::t!("request failed: {error}", error = error).to_string())
    }
}

async fn run_turn(mut context: TurnContext) {
    let result = turn_loop(&mut context).await;
    let (status, error, result_text) = match result {
        TurnOutcome::Completed(text) => (DoneStatus::Completed, None, Some(text)),
        TurnOutcome::Interrupted => (DoneStatus::Interrupted, None, None),
        TurnOutcome::Errored(message) => (DoneStatus::Errored, Some(message), None),
    };
    if let Some(message) = error.clone()
        && !send_event(&context.event_tx, AgentEvent::Error { message }).await
    {
        return;
    }
    let _ = send_event(
        &context.event_tx,
        AgentEvent::Done {
            status,
            result: result_text,
            error,
            session_id: Some(context.session_id.clone()),
        },
    )
    .await;
    context
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(context.session_id.clone(), context.history);
}

enum TurnOutcome {
    Completed(String),
    Interrupted,
    Errored(String),
}

async fn turn_loop(context: &mut TurnContext) -> TurnOutcome {
    let interrupt = context.controls.interrupt.clone();
    // A leading slash command is a directive, not a prompt for the model.
    if let Some((command, args)) = crate::leading_command(&context.request.prompt) {
        return match command {
            "compact" if args.is_empty() => {
                if context.history.len() < 3 {
                    TurnOutcome::Errored(
                        i18n::t!("There isn't enough conversation to compact yet.").to_string(),
                    )
                } else {
                    match compact_history(context, &interrupt, true).await {
                        Ok(()) => TurnOutcome::Completed(String::new()),
                        Err(outcome) => outcome,
                    }
                }
            }
            "compact" => TurnOutcome::Errored(
                i18n::t!("/compact takes no arguments; send other text separately").to_string(),
            ),
            other => TurnOutcome::Errored(
                i18n::t!(
                    "/{name} is not available here. Available command: /compact.",
                    name = other
                )
                .to_string(),
            ),
        };
    }

    let user = user_message(&context.request, &context.entry);
    context.history.push(user);
    context.store_history();

    let mut assistant_message_id = uuid::Uuid::new_v4().to_string();
    if !send_event(
        &context.event_tx,
        AgentEvent::SessionStarted {
            harness: HarnessId::Custom,
            model: context.entry.model_id.clone(),
            tools: tools::tool_names(),
            cwd: context.request.cwd.clone(),
            session_id: context.session_id.clone(),
            assistant_message_id: assistant_message_id.clone(),
        },
    )
    .await
    {
        return TurnOutcome::Interrupted;
    }
    let auto_compact_at = auto_compact_threshold(context);

    for _round in 0..MAX_TOOL_ROUNDS {
        if interrupt.is_cancelled() {
            return TurnOutcome::Interrupted;
        }
        report_context_usage(context).await;
        if let Some(threshold) = auto_compact_at
            && context.history.len() > 2
            && estimate_tokens(&context.history) >= threshold
            && let Err(outcome) = compact_history(context, &interrupt, false).await
        {
            return outcome;
        }
        let outcome = match stream_round(context, &interrupt).await {
            Ok(outcome) => outcome,
            Err(message) => return TurnOutcome::Errored(message),
        };
        match outcome {
            RoundOutcome::Interrupted => return TurnOutcome::Interrupted,
            RoundOutcome::Message(text) => {
                context
                    .history
                    .push(WireMessage::assistant(Some(text.clone()), Vec::new()));
                context.store_history();
                let _ = send_event(
                    &context.event_tx,
                    AgentEvent::AssistantMessageCompleted {
                        assistant_message_id: assistant_message_id.clone(),
                    },
                )
                .await;
                return TurnOutcome::Completed(text);
            }
            RoundOutcome::ToolCalls(calls, text) => {
                if !text.is_empty() {
                    let _ = send_event(
                        &context.event_tx,
                        AgentEvent::AssistantMessageCompleted {
                            assistant_message_id: assistant_message_id.clone(),
                        },
                    )
                    .await;
                    assistant_message_id = uuid::Uuid::new_v4().to_string();
                }
                let wire_calls: Vec<WireToolCall> = calls
                    .iter()
                    .map(|call| WireToolCall {
                        id: call.id.clone(),
                        kind: "function".into(),
                        function: WireFunction {
                            name: call.name.clone(),
                            arguments: call.arguments.clone(),
                        },
                    })
                    .collect();
                context
                    .history
                    .push(WireMessage::assistant(
                        (!text.is_empty()).then_some(text),
                        wire_calls,
                    ));
                context.store_history();
                for call in calls {
                    let outcome = run_tool_call(context, call, &interrupt).await;
                    let Ok((call_id, output)) = outcome else {
                        return TurnOutcome::Interrupted;
                    };
                    context.history.push(WireMessage::tool(call_id, output));
                    context.store_history();
                }
            }
        }
    }
    TurnOutcome::Errored(i18n::t!(
        "stopped after {rounds} tool rounds; ask again to continue",
        rounds = MAX_TOOL_ROUNDS
    )
    .to_string())
}

enum RoundOutcome {
    Message(String),
    ToolCalls(Vec<AccumulatedToolCall>, String),
    Interrupted,
}

async fn stream_round(
    context: &mut TurnContext,
    interrupt: &crate::CancellationToken,
) -> Result<RoundOutcome, String> {
    let body = json!({
        "model": context.entry.model_id,
        "messages": context.history,
        "stream": true,
        "tools": tools::schemas(),
    });

    let payload = serde_json::to_vec(&body)
        .map_err(|error| format!("couldn't serialize the request: {error}"))?;
    let response = context.post_completions(&payload, true).await?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(api_error_message(status, &body));
    }

    let mut stream = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut text = String::new();
    let mut tool_calls: Vec<AccumulatedToolCall> = Vec::new();
    let mut finish_reason: Option<String> = None;

    loop {
        let chunk = tokio::select! {
            chunk = stream.next() => chunk,
            _ = interrupt.cancelled() => return Ok(RoundOutcome::Interrupted),
        };
        let Some(chunk) = chunk else {
            break;
        };
        let bytes = match chunk {
            Ok(bytes) => bytes,
            Err(error) => return Err(i18n::t!("stream failed: {error}", error = error).to_string()),
        };
        buffer.extend_from_slice(&bytes);
        while let Some(position) = buffer.windows(2).position(|window| window == b"\n\n") {
            let frame: Vec<u8> = buffer.drain(..position + 2).collect();
            let Ok(frame) = std::str::from_utf8(&frame) else {
                continue;
            };
            for line in frame.lines() {
                let Some(data) = line
                    .strip_prefix("data: ")
                    .or_else(|| line.strip_prefix("data:"))
                else {
                    continue;
                };
                let data = data.trim();
                if data == "[DONE]" {
                    continue;
                }
                let Ok(parsed) = serde_json::from_str::<ChatChunk>(data) else {
                    continue;
                };
                for choice in parsed.choices {
                    if let Some(reason) = choice.finish_reason {
                        finish_reason = Some(reason);
                    }
                    let Some(delta) = choice.delta else {
                        continue;
                    };
                    if let Some(reasoning) = delta
                        .reasoning_content
                        .as_deref()
                        .or_else(|| delta.reasoning.as_ref().and_then(Value::as_str))
                        && !reasoning.is_empty()
                    {
                        if !send_event(
                            &context.event_tx,
                            AgentEvent::ReasoningDelta {
                                text: reasoning.to_owned(),
                            },
                        )
                        .await
                        {
                            return Ok(RoundOutcome::Interrupted);
                        }
                    }
                    if let Some(content) = delta.content
                        && !content.is_empty()
                    {
                        text.push_str(&content);
                        if !send_event(
                            &context.event_tx,
                            AgentEvent::TextDelta {
                                text: content,
                            },
                        )
                        .await
                        {
                            return Ok(RoundOutcome::Interrupted);
                        }
                    }
                    for chunk_call in delta.tool_calls.unwrap_or_default() {
                        let index = chunk_call.index.unwrap_or(0);
                        if index >= tool_calls.len() {
                            tool_calls.resize_with(index + 1, AccumulatedToolCall::default);
                        }
                        let accumulated = &mut tool_calls[index];
                        if let Some(id) = chunk_call.id
                            && !id.is_empty()
                        {
                            accumulated.id = id;
                        }
                        if let Some(function) = chunk_call.function {
                            if let Some(name) = function.name
                                && !name.is_empty()
                            {
                                accumulated.name = name;
                            }
                            if let Some(arguments) = function.arguments {
                                accumulated.arguments.push_str(&arguments);
                            }
                        }
                    }
                }
            }
        }
    }

    if !tool_calls.is_empty() {
        for (index, call) in tool_calls.iter_mut().enumerate() {
            if call.id.is_empty() {
                call.id = format!("call_{index}");
            }
        }
        return Ok(RoundOutcome::ToolCalls(tool_calls, text));
    }
    if finish_reason.as_deref() == Some("length") {
        return Err(i18n::t!(
            "the response was cut off by the model's output limit"
        )
        .to_string());
    }
    Ok(RoundOutcome::Message(text))
}

/// Runs one call: maps it, reports it, asks for permission when needed, executes it.
/// `Err` means the consumer is gone or the run was interrupted.
async fn run_tool_call(
    context: &mut TurnContext,
    wire: AccumulatedToolCall,
    interrupt: &crate::CancellationToken,
) -> Result<(String, String), ()> {
    let arguments: Value = if wire.arguments.trim().is_empty() {
        Value::Object(Default::default())
    } else {
        serde_json::from_str(&wire.arguments).unwrap_or_else(|_| Value::Object(Default::default()))
    };
    let call = map_tool_call(&wire.name, &arguments);
    if !send_event(
        &context.event_tx,
        AgentEvent::ToolCall {
            id: wire.id.clone(),
            call: call.clone(),
        },
    )
    .await
    {
        return Err(());
    }

    let needed = tools::permission(&call);
    let mode = *context.controls.permission.borrow();
    let mut allowed = tools::auto_approves(mode, needed);
    if !allowed && !interrupt.is_cancelled() {
        allowed = ask_permission(context, &call, interrupt).await;
    }
    if interrupt.is_cancelled() && !allowed {
        return Err(());
    }

    let outcome = if allowed {
        tools::execute(&call, Path::new(&context.request.cwd)).await
    } else {
        Err(denied_message())
    };
    let (output, diff, is_error) = match outcome {
        Ok((output, diff)) => (output, diff, false),
        Err(error) => (error, None, true),
    };
    if !send_event(
        &context.event_tx,
        AgentEvent::ToolResult {
            id: wire.id.clone(),
            is_error,
            output: Some(output.clone()),
            diff,
        },
    )
    .await
    {
        return Err(());
    }
    Ok((wire.id.clone(), output))
}

fn denied_message() -> String {
    i18n::t!("the user denied permission for this action").to_string()
}

async fn ask_permission(
    context: &mut TurnContext,
    call: &ToolCall,
    interrupt: &crate::CancellationToken,
) -> bool {
    let question = permission_question(call);
    if !send_event(
        &context.event_tx,
        AgentEvent::InputRequested {
            request_id: question.id.clone(),
            questions: vec![question.clone()],
        },
    )
    .await
    {
        return false;
    }
    let answer = (context.controls.request_input)(vec![question.clone()]);
    let allowed = tokio::select! {
        answers = answer => answers
            .map(|answers| {
                answers.iter().any(|answer| {
                    answer.question_id == question.id
                        && answer
                            .labels
                            .iter()
                            .any(|label| label.eq_ignore_ascii_case(PERMISSION_ALLOW))
                })
            })
            .unwrap_or(false),
        _ = interrupt.cancelled() => false,
    };
    let _ = send_event(
        &context.event_tx,
        AgentEvent::InputResolved {
            request_id: question.id.clone(),
        },
    )
    .await;
    if !allowed {
        log::info!("custom model: permission denied for {call:?}");
    }
    allowed
}

fn permission_question(call: &ToolCall) -> UserInputQuestion {
    let question = match call {
        ToolCall::Exec { command } => {
            i18n::t!("Run `{command}`?", command = command).to_string()
        }
        ToolCall::WriteFile { path, .. } => i18n::t!("Write {path}?", path = path).to_string(),
        ToolCall::EditFile { path, .. } => i18n::t!("Edit {path}?", path = path).to_string(),
        other => {
            let (label, _) = crate::view::tool_chip_content(other);
            i18n::t!("Allow {tool}?", tool = label).to_string()
        }
    };
    UserInputQuestion {
        id: uuid::Uuid::new_v4().to_string(),
        header: PERMISSION_HEADER.into(),
        question,
        options: vec![PERMISSION_ALLOW.into(), PERMISSION_DENY.into()],
        multi_select: false,
        prefill: None,
        multiline: false,
        accepts_typed_answer: false,
    }
}

async fn report_context_usage(context: &TurnContext) {
    let _ = send_event(
        &context.event_tx,
        AgentEvent::ContextUsage {
            tokens: Some(estimate_tokens(&context.history)),
            window: context.entry.context_window,
        },
    )
    .await;
}

fn estimate_tokens(history: &[WireMessage]) -> u64 {
    let chars: usize = history.iter().map(WireMessage::text_chars).sum();
    (chars / 4).max(1) as u64
}

/// Never above 90% of the model's window: an estimate that crosses the real
/// limit must still leave room for the reply.
fn auto_compact_threshold(context: &TurnContext) -> Option<u64> {
    let limit = context.request.auto_compact_tokens?;
    Some(
        context
            .entry
            .context_window
            .filter(|window| *window > 0)
            .map_or(limit, |window| limit.min(window * 9 / 10)),
    )
}

const SUMMARIZE_INSTRUCTIONS: &str = "Summarize the conversation so far, replacing every earlier message. Keep everything needed to continue the work: the user's goals and explicit requirements; decisions made; every file read, created or edited (with paths) and what changed in it; important findings about the codebase; commands run and their outcomes; the current task state and exact next steps; any unanswered questions. Omit small talk and redundant detail. Write flowing prose with short bullet lists.";

/// Asks the model to summarize the conversation and replaces the history with
/// that summary. `Ok(())` means the run may continue with the new history.
async fn compact_history(
    context: &mut TurnContext,
    interrupt: &crate::CancellationToken,
    manual: bool,
) -> Result<(), TurnOutcome> {
    if !send_event(&context.event_tx, AgentEvent::Compacting { active: true }).await {
        return Err(TurnOutcome::Interrupted);
    }
    let mut messages = vec![WireMessage::system(
        "You compress coding-agent conversations into faithful summaries.".into(),
    )];
    messages.extend(context.history.iter().skip(1).cloned());
    messages.push(WireMessage::user(WireContent::Text(
        SUMMARIZE_INSTRUCTIONS.into(),
    )));
    let summary = tokio::select! {
        summary = complete(context, &messages) => summary,
        _ = interrupt.cancelled() => return Err(TurnOutcome::Interrupted),
    };
    let summary = match summary {
        Ok(summary) => summary,
        Err(message) => return Err(TurnOutcome::Errored(message)),
    };
    context.history = vec![
        WireMessage::system(system_prompt(&context.request.cwd)),
        WireMessage::user(WireContent::Text(format!(
            "This is a summary of the earlier conversation; the older messages were removed to free context. Continue the work from here.\n\n{summary}"
        ))),
    ];
    context.store_history();
    let _ = send_event(
        &context.event_tx,
        AgentEvent::Compacted {
            tokens: Some(estimate_tokens(&context.history)),
            manual,
        },
    )
    .await;
    Ok(())
}

/// One non-streaming completion without tools.
async fn complete(
    context: &TurnContext,
    messages: &[WireMessage],
) -> Result<String, String> {
    let body = json!({
        "model": context.entry.model_id,
        "messages": messages,
        "stream": false,
    });
    let payload = serde_json::to_vec(&body)
        .map_err(|error| format!("couldn't serialize the request: {error}"))?;
    let response = context.post_completions(&payload, false).await?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|error| i18n::t!("request failed: {error}", error = error).to_string())?;
    if !status.is_success() {
        return Err(api_error_message(status, &body));
    }
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|error| format!("the server response wasn't valid JSON: {error}"))?;
    parsed
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|summary| !summary.trim().is_empty())
        .ok_or_else(|| {
            i18n::t!("the model returned an empty summary").to_string()
        })
}

fn user_message(request: &RunRequest, entry: &CustomModelConfig) -> WireMessage {
    if request.attachments.is_empty() {
        return WireMessage::user(WireContent::Text(request.prompt.clone()));
    }
    let mut text = request.prompt.clone();
    let mut parts = vec![WirePart::Text {
        text: request.prompt.clone(),
    }];
    for path in &request.attachments {
        match read_image_part(Path::new(path), entry.supports_images) {
            Ok(part) => parts.push(part),
            Err(note) => text.push_str(&format!("\n[{note}]")),
        }
    }
    if parts.len() == 1 {
        WireMessage::user(WireContent::Text(text))
    } else {
        WireMessage::user(WireContent::Parts(parts))
    }
}

fn read_image_part(path: &Path, supported: bool) -> Result<WirePart, String> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    if !supported {
        return Err(format!("attachments aren't enabled for this model: {name}"));
    }
    let mime = match path.extension().and_then(|extension| extension.to_str())
    {
        Some(extension) => match extension.to_ascii_lowercase().as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => {
                return Err(format!("unsupported image type: {name}"));
            }
        },
        None => return Err(format!("unsupported image type: {name}")),
    };
    let bytes = std::fs::read(path).map_err(|error| format!("couldn't read {name}: {error}"))?;
    if bytes.len() as u64 > ATTACHMENT_MAX_BYTES {
        return Err(format!("image too large: {name}"));
    }
    Ok(WirePart::ImageUrl {
        image_url: ImageUrl {
            url: format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)),
        },
    })
}

fn api_error_message(status: reqwest::StatusCode, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|parsed| {
            parsed
                .pointer("/error/message")
                .or_else(|| parsed.pointer("/message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.chars().take(400).collect());
    if detail.is_empty() {
        i18n::t!("the server returned {status}", status = status).to_string()
    } else {
        format!("{status}: {detail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn completions_url_candidates_probe_both_v1_shapes() {
        let candidates = |url| completions_url_candidates(url);
        assert_eq!(
            candidates(" https://api.example.com/v1 "),
            vec![
                "https://api.example.com/v1/chat/completions".to_owned(),
                "https://api.example.com/chat/completions".to_owned(),
            ]
        );
        assert_eq!(
            candidates("https://api.example.com"),
            vec![
                "https://api.example.com/chat/completions".to_owned(),
                "https://api.example.com/v1/chat/completions".to_owned(),
            ]
        );
        assert_eq!(
            candidates("https://api.example.com/"),
            candidates("https://api.example.com")
        );
        assert_eq!(
            candidates("https://api.example.com/v1/chat/completions"),
            vec![
                "https://api.example.com/v1/chat/completions".to_owned(),
                "https://api.example.com/chat/completions".to_owned(),
            ]
        );
        assert_eq!(
            candidates("https://api.example.com/chat/completions"),
            vec![
                "https://api.example.com/chat/completions".to_owned(),
                "https://api.example.com/v1/chat/completions".to_owned(),
            ]
        );
    }

    #[test]
    fn openapi_paths_that_end_in_chat_completions_are_discovered() {
        let document = json!({
            "paths": {
                "/api/v1/chat/completions": { "post": {} },
                "/health": { "get": {} },
                "/v1/chat/completions": { "post": {} },
                "/v1/embeddings": { "post": {} },
            }
        });
        assert_eq!(
            chat_paths_from_openapi(&document),
            vec!["/v1/chat/completions", "/api/v1/chat/completions"]
        );
        assert!(chat_paths_from_openapi(&json!({ "paths": {} })).is_empty());
        assert!(chat_paths_from_openapi(&json!({})).is_empty());
    }

    #[test]
    fn error_messages_quote_the_server_detail_as_is() {
        let not_found = api_error_message(
            reqwest::StatusCode::NOT_FOUND,
            r#"{"error":{"message":"unknown path: POST /chat/completions"}}"#,
        );
        assert_eq!(
            not_found,
            "404 Not Found: unknown path: POST /chat/completions"
        );
        let other = api_error_message(
            reqwest::StatusCode::UNAUTHORIZED,
            r#"{"error":{"message":"invalid api key"}}"#,
        );
        assert_eq!(other, "401 Unauthorized: invalid api key");
    }

    #[test]
    fn map_tool_call_covers_every_advertised_tool() {
        let read = map_tool_call("read_file", &json!({ "path": "src/a.rs" }));
        assert_eq!(
            read,
            ToolCall::ReadFile {
                path: "src/a.rs".into()
            }
        );
        let grep = map_tool_call("grep", &json!({ "pattern": "todo", "path": "crates" }));
        assert_eq!(
            grep,
            ToolCall::Search {
                pattern: "todo".into(),
                path: Some("crates".into()),
            }
        );
        let todo = map_tool_call(
            "todo_write",
            &json!({ "items": [
                { "text": "a", "status": "completed" },
                { "text": "b", "status": "in_progress" },
            ]}),
        );
        let ToolCall::Todo { items } = todo else {
            panic!("expected a todo call");
        };
        assert_eq!(items[0].status(), TodoStatus::Completed);
        assert_eq!(items[1].status(), TodoStatus::InProgress);
        let unknown = map_tool_call("mystery", &json!({ "x": 1 }));
        assert_eq!(
            unknown,
            ToolCall::Unknown {
                name: "mystery".into(),
                input: Some(json!({ "x": 1 })),
            }
        );
    }

    #[test]
    fn chunk_tool_calls_accumulate_across_fragments() {
        let mut calls = vec![AccumulatedToolCall::default()];
        let apply = |calls: &mut Vec<AccumulatedToolCall>, chunk: ChunkToolCall| {
            let index = chunk.index.unwrap_or(0);
            if index >= calls.len() {
                calls.resize_with(index + 1, AccumulatedToolCall::default);
            }
            let accumulated = &mut calls[index];
            if let Some(id) = chunk.id {
                accumulated.id = id;
            }
            if let Some(function) = chunk.function {
                if let Some(name) = function.name {
                    accumulated.name = name;
                }
                if let Some(arguments) = function.arguments {
                    accumulated.arguments.push_str(&arguments);
                }
            }
        };
        apply(
            &mut calls,
            ChunkToolCall {
                index: Some(0),
                id: Some("call_1".into()),
                function: Some(ChunkFunction {
                    name: Some("edit_file".into()),
                    arguments: Some("{\"path\":\"a.rs\",".into()),
                }),
            },
        );
        apply(
            &mut calls,
            ChunkToolCall {
                index: Some(0),
                id: None,
                function: Some(ChunkFunction {
                    name: None,
                    arguments: Some("\"old\":\"x\"}".into()),
                }),
            },
        );
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].name, "edit_file");
        assert_eq!(calls[0].arguments, r#"{"path":"a.rs","old":"x"}"#);
    }

    #[test]
    fn config_round_trips_through_json() {
        let config = CustomModelsConfig {
            models: vec![CustomModelConfig {
                base_url: "https://api.example.com/v1".into(),
                model_id: "deepseek-chat".into(),
                display_name: "DeepSeek".into(),
                api_key: "sk-test".into(),
                context_window: Some(128_000),
                supports_images: true,
                ..Default::default()
            }],
        };
        let bytes = serde_json::to_vec_pretty(&config).unwrap();
        let parsed: CustomModelsConfig = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed, config);
    }

    #[test]
    fn label_falls_back_to_the_model_id() {
        let mut entry = CustomModelConfig {
            model_id: "deepseek-chat".into(),
            ..Default::default()
        };
        assert_eq!(entry.label(), "deepseek-chat");
        entry.display_name = "DeepSeek Chat".into();
        assert_eq!(entry.label(), "DeepSeek Chat");
    }

    #[test]
    fn empty_arguments_parse_as_an_empty_object() {
        let arguments: Value = if "".trim().is_empty() {
            Value::Object(Default::default())
        } else {
            serde_json::from_str("").unwrap_or_else(|_| Value::Object(Default::default()))
        };
        assert_eq!(arguments, json!({}));
    }

    #[test]
    fn auto_compact_threshold_is_capped_below_the_window() {
        let mut context = test_context(|entry| entry.context_window = Some(100_000));
        context.request.auto_compact_tokens = Some(200_000);
        assert_eq!(auto_compact_threshold(&context), Some(90_000));
        context.request.auto_compact_tokens = Some(50_000);
        assert_eq!(auto_compact_threshold(&context), Some(50_000));
        context.entry.context_window = None;
        assert_eq!(auto_compact_threshold(&context), Some(50_000));
        context.request.auto_compact_tokens = None;
        assert_eq!(auto_compact_threshold(&context), None);
    }

    #[test]
    fn estimate_tokens_counts_every_message() {
        let history = vec![
            WireMessage::system("abcd".into()),
            WireMessage::user(WireContent::Text("abcd".into())),
        ];
        assert_eq!(estimate_tokens(&history), 2);
        assert_eq!(estimate_tokens(&[]), 1);
    }

    fn test_context(entry: impl FnOnce(&mut CustomModelConfig)) -> TurnContext {
        let mut entry_config = CustomModelConfig {
            base_url: "https://api.example.com/v1".into(),
            model_id: "test-model".into(),
            ..Default::default()
        };
        entry(&mut entry_config);
        let (event_tx, _event_rx) = mpsc::channel(16);
        TurnContext {
            client: reqwest::Client::new(),
            entry: entry_config,
            request: RunRequest {
                prompt: "hi".into(),
                model: None,
                reasoning: None,
                model_options: Default::default(),
                cwd: "/tmp".into(),
                permission: crate::PermissionMode::Ask,
                resume: None,
                fork: None,
                attachments: Vec::new(),
                skills: Vec::new(),
                auto_compact_tokens: None,
                chrome: false,
                drop_prompt: None,
                ephemeral: false,
            },
            controls: RunControls {
                request_input: Box::new(|_| {
                    let (_tx, rx) = tokio::sync::oneshot::channel::<Vec<crate::UserInputAnswer>>();
                    rx
                }),
                steering: mpsc::channel(1).1,
                interrupt: crate::CancellationToken::new(),
                permission: tokio::sync::watch::channel(crate::PermissionMode::Ask).1,
            },
            event_tx,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            endpoints: Arc::new(Mutex::new(HashMap::new())),
            session_id: "test".into(),
            history: Vec::new(),
        }
    }
}
