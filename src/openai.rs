//! The OpenAI dialect, for a model server that is not Ollama: llama-server
//! speaks `/v1/chat/completions` and nothing of `/api/chat`. An
//! endpoint that ends in `/v1` is spoken to this way. The host's messages are
//! Ollama's shape (a call's arguments an object, a tool result without an
//! id); here they are made OpenAI's, which is what llama-server's chat
//! template wants.

use serde_json::{Value, json};

/// Whether this endpoint is an OpenAI-style server (it ends in `/v1`).
pub fn speaks(endpoint: &str) -> bool {
    endpoint.trim_end_matches('/').ends_with("/v1")
}

fn as_text(arguments: Option<&Value>) -> String {
    match arguments {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => "{}".into(),
    }
}

/// An assistant message's calls, each with an id and its arguments as text.
fn assistant_calls(rows: &[Value], next_id: &mut usize, pending: &mut Vec<String>) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let fun = row.get("function").unwrap_or(row);
            *next_id += 1;
            let id = format!("call_{next_id}");
            pending.push(id.clone());
            json!({"id": id, "type": "function", "function": {
                "name": fun.get("name").cloned().unwrap_or(json!("")),
                "arguments": as_text(fun.get("arguments")),
            }})
        })
        .collect()
}

/// The host's messages in OpenAI's shape: ids on the calls, and each tool
/// result given the id of the call it answers, in order.
pub fn messages(messages: &[Value]) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());
    let mut next_id = 0usize;
    let mut pending: Vec<String> = Vec::new();
    for message in messages {
        let mut message = message.clone();
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "assistant" {
            pending.clear();
            if let Some(rows) = message.get("tool_calls").and_then(Value::as_array).cloned() {
                message["tool_calls"] = Value::Array(assistant_calls(&rows, &mut next_id, &mut pending));
            }
        } else if role == "tool" && message.get("tool_call_id").is_none() && !pending.is_empty() {
            message["tool_call_id"] = json!(pending.remove(0));
        }
        out.push(message);
    }
    out
}

/// The request body. `max_tokens` is the answer's room; the model name is
/// whatever the host asked for (a one-model server answers as itself).
pub fn body(model: &str, messages: &[Value], tools: &[Value], max_tokens: i64) -> Value {
    let mut body = json!({
        "model": model,
        "messages": messages,
        "stream": false,
        "max_tokens": max_tokens,
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.to_vec());
    }
    body
}

/// The answer's message: `choices[0].message`.
pub fn message_of(data: &Value) -> Value {
    data.get("choices")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("message"))
        .cloned()
        .unwrap_or_else(|| json!({}))
}
