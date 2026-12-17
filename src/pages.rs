//! What a browser sees: `/`, a small page to talk to the agent, and
//! `/status`, the agent's card (the shape of comfy-bot's /coder page),
//! read from `GET /api/status`. Both are plain HTML in the binary. The agent
//! keeps the last few steps in memory for "what he did lately"; nothing goes
//! on disk, and a restart starts the list again. The pages' links are
//! relative (`status`, `api/status`, `v1/step`), so they work under another
//! host's prefix too: comfy-bot serves them at `/api/coder/site/`.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::http::HeaderMap;
use axum::response::Html;
use serde_json::{Value, json};

const KEPT: usize = 20;
const ASK_CHARS: usize = 300;
const REPLY_CHARS: usize = 1500;

pub const LANDING: &str = include_str!("../pages/landing.html");
pub const STATUS: &str = include_str!("../pages/status.html");

struct Record {
    started: Instant,
    steps: u64,
    failed: u64,
    recent: VecDeque<Value>,
}

fn record() -> &'static Mutex<Record> {
    static RECORD: OnceLock<Mutex<Record>> = OnceLock::new();
    RECORD.get_or_init(|| {
        Mutex::new(Record {
            started: Instant::now(),
            steps: 0,
            failed: 0,
            recent: VecDeque::new(),
        })
    })
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn clip(text: &str, n: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= n {
        return flat;
    }
    let mut out: String = flat.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The newest user message of a step: what was asked.
pub fn ask_of(messages: &[Value]) -> String {
    messages
        .iter()
        .rev()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .map(|s| clip(s, ASK_CHARS))
        .unwrap_or_default()
}

/// One step, done or failed, onto the record. `from` is who sent it: "page"
/// for this site's own page, else "api" (comfy-bot's host, step.sh...).
pub fn remember(from: &str, ask: String, ms: u128, got: Result<(&str, &[Value]), &str>) {
    let mut entry = json!({"time": now_secs(), "from": from, "ask": ask, "ms": ms as u64});
    match got {
        Ok((text, calls)) => {
            entry["reply"] = json!(clip(text, REPLY_CHARS));
            entry["calls"] = json!(calls);
        }
        Err(error) => entry["error"] = json!(clip(error, 300)),
    }
    let Ok(mut r) = record().lock() else { return };
    r.steps += 1;
    if entry.get("error").is_some() {
        r.failed += 1;
    }
    r.recent.push_back(entry);
    while r.recent.len() > KEPT {
        r.recent.pop_front();
    }
}

/// Where his state is read (url to ask, endpoint shown): the pinned model
/// server (`CODER_ENDPOINT`), else the Ollama a step defaults to
/// (`OLLAMA_URL`), whose model each step names.
pub fn probe_of(pinned: &str, ollama_url: &str) -> (String, String) {
    let pinned = pinned.trim().trim_end_matches('/');
    if !pinned.is_empty() {
        return (format!("{pinned}/models"), pinned.to_string());
    }
    let base = super::chat::endpoint_or(None, ollama_url);
    (format!("{base}/api/tags"), base)
}

/// The model server the steps go to, asked for its models:
/// (ok, health, model, ms, error). Unpinned, no model is named: each step
/// names its own.
async fn model_server(url: &str, pinned: bool) -> (bool, String, String, u64, String) {
    let started = Instant::now();
    let client = match reqwest::Client::builder().timeout(Duration::from_secs(3)).build() {
        Ok(c) => c,
        Err(_) => return (false, "no client".into(), String::new(), 0, String::new()),
    };
    let got = client.get(url).send().await;
    let ms = started.elapsed().as_millis() as u64;
    let response = match got {
        Ok(r) => r,
        Err(_) => return (false, "no answer".into(), String::new(), ms, "the model server did not answer".into()),
    };
    if !response.status().is_success() {
        let code = response.status().as_u16();
        // llama-server says 503 while it loads the model
        let why = if code == 503 { "loading the model" } else { "" };
        return (false, format!("HTTP {code}"), String::new(), ms, why.into());
    }
    if !pinned {
        return (true, "ok".into(), String::new(), ms, String::new());
    }
    let body: Value = response.json().await.unwrap_or(Value::Null);
    let model = body["data"][0]["id"]
        .as_str()
        .or_else(|| body["models"][0]["name"].as_str())
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string();
    (true, "ok".into(), model, ms, String::new())
}

/// The Ollama his state is read from when no model server is pinned: the one
/// the host says it sends his steps to (`X-Coder-Endpoint`, comfy-bot's
/// host), else his own `OLLAMA_URL`.
pub fn ollama_of(asked: &str, own: &str) -> String {
    let asked = asked.trim();
    if asked.is_empty() { own.to_string() } else { asked.to_string() }
}

pub async fn status_json(headers: HeaderMap) -> Json<Value> {
    let pin = std::env::var("CODER_ENDPOINT").unwrap_or_default();
    let asked = headers.get("x-coder-endpoint").and_then(|v| v.to_str().ok()).unwrap_or("");
    let own = std::env::var("OLLAMA_URL").unwrap_or_default();
    let (url, endpoint) = probe_of(&pin, &ollama_of(asked, &own));
    let (ok, health, model, ms, error) = model_server(&url, !pin.trim().is_empty()).await;
    let (uptime, steps, failed, recent) = match record().lock() {
        Ok(r) => (
            r.started.elapsed().as_secs(),
            r.steps,
            r.failed,
            r.recent.iter().cloned().collect::<Vec<_>>(),
        ),
        Err(_) => (0, 0, 0, Vec::new()),
    };
    let phase = if ok { "running" } else if health == "HTTP 503" { "loading" } else { "down" };
    Json(json!({
        "name": "coder",
        "version": env!("CARGO_PKG_VERSION"),
        "ok": ok,
        "phase": phase,
        "health": health,
        "ms": ms,
        "error": error,
        "endpoint": endpoint,
        "model": model,
        "uptime": uptime,
        "steps": steps,
        "failed": failed,
        "recent": recent,
        "library": super::library::status(),
        "time": now_secs(),
    }))
}

/// The talk page, with Coder's card in it (persona.rs).
pub async fn landing() -> Html<&'static str> {
    Html(super::persona::landing_page())
}

pub async fn status_page() -> Html<&'static str> {
    Html(STATUS)
}
