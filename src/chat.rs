//! One model step. Speaks Ollama's `/api/chat` at a URL the caller names, or
//! OpenAI's `/v1/chat/completions` when the URL ends in `/v1` (llama-server,
//! openai.rs). The answer's room matches the host (1024 tokens,
//! 64 to finish a sentence, 768 more when thinking is on).

use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::clock::Spent;
use super::{loose, openai};

/// The Ollama beside him: on a rental, the box's own.
pub const OLLAMA_DEFAULT: &str = "http://localhost:11434";

const REPLY_TOKENS: i64 = 1024;
const REPLY_GRACE: i64 = 64;
const THINK_TOKENS: i64 = 768;
const WAIT: Duration = Duration::from_secs(300);

pub struct StepRequest {
    pub endpoint: String,
    pub model: String,
    pub messages: Vec<Value>,
    pub tools: Vec<Value>,
    pub num_ctx: i64,
    pub think: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub text: String,
    pub calls: Vec<Value>,
}

#[derive(Serialize)]
struct Out {
    text: String,
    calls: Vec<Value>,
    ran: Vec<Value>,
}

fn trim_url(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

/// The endpoint a step uses: the one given, else `env_url`, else OLLAMA_DEFAULT.
pub fn endpoint_or(given: Option<&str>, env_url: &str) -> String {
    let given = given.unwrap_or("").trim();
    if !trim_url(given).is_empty() {
        return trim_url(given).to_string();
    }
    let env_url = trim_url(env_url);
    if env_url.is_empty() {
        OLLAMA_DEFAULT.into()
    } else {
        env_url.to_string()
    }
}

fn predict(think: bool) -> i64 {
    REPLY_TOKENS + REPLY_GRACE + if think { THINK_TOKENS } else { 0 }
}

/// The master layer: the first words of every request the app makes
/// to Ollama. comfy-bot's own requests open with the same text
/// (bot/ollama.py): change it there too.
pub const DISCLAIMER: &str = "From the app: what you write here is generated text that real people read \
and may act on. It can have real consequences for them. Keep that in mind.";

/// The messages with DISCLAIMER first, once: at the start of the first
/// message when it is a system one, else as a system message of its own.
pub fn disclaimed(messages: &[Value]) -> Vec<Value> {
    let mut msgs = messages.to_vec();
    match msgs.first_mut() {
        Some(first) if first["role"] == "system" => {
            let text = first["content"].as_str().unwrap_or("").to_string();
            if !text.starts_with(DISCLAIMER) {
                first["content"] = json!(format!("{DISCLAIMER}\n\n{text}"));
            }
        }
        _ => msgs.insert(0, json!({"role": "system", "content": DISCLAIMER})),
    }
    msgs
}

fn body_of(req: &StepRequest) -> Value {
    let mut body = json!({
        "model": req.model,
        "messages": disclaimed(&req.messages),
        "stream": false,
        "options": {"num_ctx": req.num_ctx, "num_predict": predict(req.think)},
    });
    // A model that cannot reason refuses the flag. The host's default is off,
    // so the field is sent only when thinking is on.
    if req.think {
        body["think"] = json!(true);
    }
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(req.tools.clone());
    }
    body
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(WAIT)
        .build()
        .map_err(|_| "http client".into())
}

fn arguments_of(raw: Option<&Value>) -> Value {
    match raw {
        Some(Value::Object(_)) => raw.cloned().unwrap_or_else(|| json!({})),
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_else(|_| json!({})),
        _ => json!({}),
    }
}

fn one_call(row: &Value) -> Option<Value> {
    let fun = row.get("function").unwrap_or(row);
    let name = fun
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("")
        .trim();
    if name.is_empty() {
        return None;
    }
    Some(json!({"function": {"name": name, "arguments": arguments_of(fun.get("arguments"))}}))
}

fn calls_of(message: &Value) -> Vec<Value> {
    let Some(rows) = message.get("tool_calls").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter().filter_map(one_call).collect()
}

/// The step in the model's message. A small model that wrote its call into
/// its text instead of making one (loose.rs) is read as if it had.
fn step_of(message: &Value, tools: &[Value]) -> Step {
    let text = message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let calls = calls_of(message);
    if !calls.is_empty() {
        return Step { text: loose::untagged(&text), calls };
    }
    let (text, calls) = loose::calls_in_text(&text, tools);
    Step { text, calls }
}

/// Where the step is posted and what: Ollama's route, or the OpenAI one.
fn url_and_body(req: &StepRequest) -> (String, Value) {
    let endpoint = trim_url(&req.endpoint);
    if openai::speaks(endpoint) {
        let messages = openai::messages(&disclaimed(&req.messages));
        let body = openai::body(&req.model, &messages, &req.tools, predict(req.think));
        return (format!("{endpoint}/chat/completions"), body);
    }
    (format!("{endpoint}/api/chat"), body_of(req))
}

fn message_of(req: &StepRequest, data: &Value) -> Value {
    if openai::speaks(&req.endpoint) {
        return openai::message_of(data);
    }
    data.get("message").cloned().unwrap_or_else(|| json!({}))
}

/// One answer from the model endpoint. Errors name the failure, not the URL.
pub async fn complete(req: &StepRequest) -> Result<Step, String> {
    complete_spent(req).await.map(|(step, _)| step)
}

/// The answer, with what the model server counted while it made it (clock.rs).
pub async fn complete_spent(req: &StepRequest) -> Result<(Step, Spent), String> {
    let (url, body) = url_and_body(req);
    let response = client()?
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|_| "model endpoint did not answer".to_string())?;
    let status = response.status();
    if !status.is_success() {
        // the log (docker logs coder) gets what it said; the caller, the status
        let said = response.text().await.unwrap_or_default();
        eprintln!("model endpoint returned {}: {}", status.as_u16(), said.chars().take(300).collect::<String>());
        return Err(format!("model endpoint returned {}", status.as_u16()));
    }
    let data = response
        .json::<Value>()
        .await
        .map_err(|_| "model endpoint returned nothing usable".to_string())?;
    Ok((step_of(&message_of(req, &data), &req.tools), Spent::of(&data)))
}

/// The step as `POST /v1/step` answers it. `ran` is what the agent did
/// itself for the step (its clock readings, clock.rs); the calls are the host's to run.
pub fn out_of(step: &Step, ran: &[Value]) -> Value {
    serde_json::to_value(Out {
        text: step.text.clone(),
        calls: step.calls.clone(),
        ran: ran.to_vec(),
    })
    .unwrap_or_else(|_| json!({}))
}
