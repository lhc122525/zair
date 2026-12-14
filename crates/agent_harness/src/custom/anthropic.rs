//! Anthropic Messages protocol for the custom harness: request building,
//! SSE event accumulation and the wire-history conversion.

use serde_json::{Value, json};

use super::{AccumulatedToolCall, WireContent, WireMessage, WirePart};

/// Required by the Messages API; generous enough for agent replies.
pub(crate) const MAX_TOKENS: u64 = 16384;
/// Header value gateways expect next to `anthropic-version`.
pub(crate) const VERSION_HEADER: &str = "2023-06-01";

/// Builds the Messages API request body from the shared wire history.
pub(crate) fn request_body(
    model: &str,
    history: &[WireMessage],
    tool_schemas: &[Value],
    stream: bool,
    max_tokens: Option<u64>,
    temperature: Option<f64>,
) -> Value {
    let mut system = String::new();
    let mut messages: Vec<Value> = Vec::new();
    for message in history {
        match message.role.as_str() {
            "system" => push_system(&mut system, message),
            "user" => push_blocks(&mut messages, "user", user_blocks(message)),
            "assistant" => push_blocks(&mut messages, "assistant", assistant_blocks(message)),
            "tool" => push_tool_result(&mut messages, message),
            _ => {}
        }
    }
    let mut body = json!({
        "model": model,
        "messages": messages,
        "max_tokens": max_tokens.unwrap_or(MAX_TOKENS),
        "stream": stream,
        "tools": tools_body(tool_schemas),
    });
    if !system.is_empty() {
        body["system"] = json!(system);
    }
    if let Some(temperature) = temperature {
        body["temperature"] = json!(temperature);
    }
    body
}

/// The Messages API needs `{name, description, input_schema}`, while the
/// stored schemas are OpenAI `{type: function, function: {...}}` objects.
fn tools_body(tool_schemas: &[Value]) -> Vec<Value> {
    tool_schemas
        .iter()
        .filter_map(|schema| {
            let function = schema.get("function")?;
            Some(json!({
                "name": function.get("name")?,
                "description": function.get("description")?,
                "input_schema": function.get("parameters")?,
            }))
        })
        .collect()
}

fn push_system(system: &mut String, message: &WireMessage) {
    if let Some(text) = wire_text(message)
        && !text.is_empty()
    {
        if !system.is_empty() {
            system.push_str("\n\n");
        }
        system.push_str(&text);
    }
}

/// The Messages API requires strict user/assistant alternation, so
/// consecutive same-role messages (tool results, new prompts) are merged
/// into one message with several content blocks.
fn push_blocks(messages: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    match messages.last_mut() {
        Some(last) if last.get("role").and_then(Value::as_str) == Some(role) => {
            if let Some(content) = last.get_mut("content").and_then(Value::as_array_mut) {
                content.extend(blocks);
            }
        }
        _ => messages.push(json!({ "role": role, "content": blocks })),
    }
}

fn user_blocks(message: &WireMessage) -> Vec<Value> {
    match &message.content {
        Some(WireContent::Text(text)) if !text.is_empty() => {
            vec![json!({ "type": "text", "text": text })]
        }
        Some(WireContent::Parts(parts)) => parts.iter().map(part_block).collect(),
        _ => Vec::new(),
    }
}

fn part_block(part: &WirePart) -> Value {
    match part {
        WirePart::Text { text } => json!({ "type": "text", "text": text }),
        WirePart::ImageUrl { image_url } => image_block(&image_url.url),
    }
}

/// Converts a `data:` URL into an Anthropic base64 image block.
fn image_block(url: &str) -> Value {
    let parsed = url.strip_prefix("data:").and_then(|rest| {
        let (head, data) = rest.split_once(',')?;
        let mime = head.strip_suffix(";base64")?;
        Some((mime, data))
    });
    match parsed {
        Some((mime, data)) => json!({
            "type": "image",
            "source": { "type": "base64", "media_type": mime, "data": data },
        }),
        None => json!({ "type": "text", "text": "[unsupported image attachment]" }),
    }
}

fn assistant_blocks(message: &WireMessage) -> Vec<Value> {
    let mut blocks = Vec::new();
    if let Some(text) = wire_text(message)
        && !text.is_empty()
    {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    for call in message.tool_calls.iter().flatten() {
        let input: Value = serde_json::from_str(&call.function.arguments)
            .unwrap_or(Value::Object(Default::default()));
        blocks.push(json!({
            "type": "tool_use",
            "id": call.id,
            "name": call.function.name,
            "input": input,
        }));
    }
    blocks
}

fn push_tool_result(messages: &mut Vec<Value>, message: &WireMessage) {
    let Some(id) = message.tool_call_id.clone() else {
        return;
    };
    let text = wire_text(message).unwrap_or_default();
    push_blocks(
        messages,
        "user",
        vec![json!({
            "type": "tool_result",
            "tool_use_id": id,
            "content": text,
        })],
    );
}

fn wire_text(message: &WireMessage) -> Option<String> {
    match &message.content {
        Some(WireContent::Text(text)) => Some(text.clone()),
        Some(WireContent::Parts(parts)) => Some(
            parts
                .iter()
                .filter_map(|part| match part {
                    WirePart::Text { text } => Some(text.as_str()),
                    WirePart::ImageUrl { .. } => None,
                })
                .collect::<Vec<_>>()
                .join(""),
        ),
        None => None,
    }
}

/// What the UI should render after applying one SSE data payload.
pub(crate) enum Delta {
    None,
    Text(String),
    Reasoning(String),
}

/// Accumulates text, reasoning and tool calls from Messages SSE events.
#[derive(Default)]
pub(crate) struct StreamState {
    pub(crate) text: String,
    pub(crate) tool_calls: Vec<AccumulatedToolCall>,
    pub(crate) stop_reason: Option<String>,
    pub(crate) error: Option<String>,
}

impl StreamState {
    pub(crate) fn apply(&mut self, event: &Value) -> Delta {
        match event.get("type").and_then(Value::as_str) {
            Some("content_block_start") => self.apply_block_start(event),
            Some("content_block_delta") => self.apply_block_delta(event),
            Some("message_delta") => {
                if let Some(reason) =
                    event.pointer("/delta/stop_reason").and_then(Value::as_str)
                {
                    self.stop_reason = Some(reason.to_owned());
                }
                Delta::None
            }
            Some("error") => {
                self.error = Some(
                    event
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                        .to_owned(),
                );
                Delta::None
            }
            _ => Delta::None,
        }
    }

    /// The tool calls to send back: block indexes are sparse, so unnamed
    /// calls (never started by the server) are dropped.
    pub(crate) fn completed_tool_calls(&self) -> Vec<AccumulatedToolCall> {
        self.tool_calls
            .iter()
            .filter(|call| !call.name.is_empty())
            .cloned()
            .collect()
    }

    fn apply_block_start(&mut self, event: &Value) -> Delta {
        let block = event.get("content_block");
        if block.and_then(|block| block.get("type")).and_then(Value::as_str) != Some("tool_use") {
            return Delta::None;
        }
        let index = event.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        if index >= self.tool_calls.len() {
            self.tool_calls.resize_with(index + 1, AccumulatedToolCall::default);
        }
        let call = &mut self.tool_calls[index];
        call.id = block
            .and_then(|block| block.get("id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        call.name = block
            .and_then(|block| block.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Delta::None
    }

    fn apply_block_delta(&mut self, event: &Value) -> Delta {
        let delta = event.get("delta");
        match delta
            .and_then(|delta| delta.get("type"))
            .and_then(Value::as_str)
        {
            Some("text_delta") => {
                let text = delta
                    .and_then(|delta| delta.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if text.is_empty() {
                    return Delta::None;
                }
                self.text.push_str(&text);
                Delta::Text(text)
            }
            Some("thinking_delta") => {
                let text = delta
                    .and_then(|delta| delta.get("thinking"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if text.is_empty() {
                    Delta::None
                } else {
                    Delta::Reasoning(text)
                }
            }
            Some("input_json_delta") => {
                let fragment = delta
                    .and_then(|delta| delta.get("partial_json"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let index = event.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if index >= self.tool_calls.len() {
                    self.tool_calls.resize_with(index + 1, AccumulatedToolCall::default);
                }
                self.tool_calls[index].arguments.push_str(fragment);
                Delta::None
            }
            _ => Delta::None,
        }
    }
}

/// Extracts the summary text from a non-streaming Messages response.
pub(crate) fn summary_from_response(body: &str) -> Result<String, String> {
    let parsed: Value = serde_json::from_str(body)
        .map_err(|error| format!("the server response wasn't valid JSON: {error}"))?;
    let text: String = parsed
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    if text.trim().is_empty() {
        return Err(i18n::t!("the model returned an empty summary").to_string());
    }
    Ok(text)
}
