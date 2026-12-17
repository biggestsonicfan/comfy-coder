//! The HTTP server the host calls, and the two pages a browser sees (pages.rs).
//! It does not run git, tmux, or a shell. Each step goes through the clock
//! (clock.rs): the time told before, the `now` tool answered, the ⏱ line after.

use std::net::SocketAddr;

use axum::Router;
use axum::extract::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use super::chat::{StepRequest, endpoint_or, out_of};
use super::{clock, library, pages};

#[derive(Deserialize)]
struct StepIn {
    endpoint: Option<String>,
    model: String,
    messages: Vec<Value>,
    #[serde(default)]
    tools: Vec<Value>,
    #[serde(default)]
    num_ctx: i64,
    #[serde(default)]
    think: bool,
    /// A system line the agent keeps last, after its own clock line: the
    /// talk page restates the ask there, which is what makes the
    /// smallest models answer it instead of greeting again.
    #[serde(default)]
    last: Option<String>,
}

fn listen_addr(given: &str) -> String {
    let given = given.trim();
    if given.is_empty() {
        "0.0.0.0:8091".into()
    } else {
        given.to_string()
    }
}

/// The endpoint every step uses when `CODER_ENDPOINT` is set: the machine's own
/// model server, whatever endpoint a step named. Empty: the caller's choice.
pub fn pinned(coder_endpoint: &str, given: Option<&str>, env_url: &str) -> String {
    let pin = coder_endpoint.trim().trim_end_matches('/');
    if pin.is_empty() {
        endpoint_or(given, env_url)
    } else {
        pin.to_string()
    }
}

fn request_of(body: StepIn) -> StepRequest {
    let env_url = std::env::var("OLLAMA_URL").unwrap_or_default();
    let pin = std::env::var("CODER_ENDPOINT").unwrap_or_default();
    StepRequest {
        endpoint: pinned(&pin, body.endpoint.as_deref(), &env_url),
        model: body.model,
        messages: body.messages,
        tools: body.tools,
        num_ctx: if body.num_ctx > 0 { body.num_ctx } else { 8192 },
        think: body.think,
    }
}

/// The module answer every comfy-bot module gives: up, which one, which version.
async fn health() -> Json<Value> {
    Json(json!({"ok": true, "module": "coder", "version": env!("CARGO_PKG_VERSION")}))
}

async fn step(headers: HeaderMap, Json(mut body): Json<StepIn>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if body.model.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "model is empty"})),
        ));
    }
    // this site's own page says so; anything else is a caller (comfy-bot)
    let from = match headers.get("x-coder-from").and_then(|v| v.to_str().ok()) {
        Some("page") => "page",
        _ => "api",
    };
    let ask = pages::ask_of(&body.messages);
    let last = body.last.take();
    let started = std::time::Instant::now();
    let mut req = request_of(body);
    if let Some(lib) = library::current() {
        library::add(lib, &mut req.messages);
    }
    let got = clock::answer(req, last.as_deref()).await;
    let ms = started.elapsed().as_millis();
    match got {
        Ok(done) => {
            pages::remember(from, ask, ms, Ok((&done.step.text, &done.step.calls)));
            Ok(Json(out_of(&done.step, &done.ran)))
        }
        Err(error) => {
            pages::remember(from, ask, ms, Err(&error));
            Err((StatusCode::BAD_GATEWAY, Json(json!({"error": error}))))
        }
    }
}

/// What the server answers (module.json lists the same, a test checks).
pub const ROUTES: &[&str] = &["GET /", "GET /status", "GET /api/status", "GET /health", "POST /v1/step"];

pub fn router() -> Router {
    Router::new()
        .route("/", get(pages::landing))
        .route("/status", get(pages::status_page))
        .route("/api/status", get(pages::status_json))
        .route("/health", get(health))
        .route("/v1/step", post(step))
}

/// Bind and serve. `addr` empty means `0.0.0.0:8091`.
pub async fn serve(addr: &str) -> Result<(), String> {
    let addr = listen_addr(addr);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|_| format!("could not listen on {addr}"))?;
    let bound: SocketAddr = listener
        .local_addr()
        .map_err(|_| "could not read the listen address".to_string())?;
    eprintln!("comfy-coder listening on {bound}");
    library::start();
    axum::serve(listener, router())
        .await
        .map_err(|_| "server stopped".to_string())
}
