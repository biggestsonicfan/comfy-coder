use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::{OLLAMA_DEFAULT, calls_in_text, endpoint_or, pinned};

const SMALL: &str = "qwen2.5-coder:3b";
const SEVEN: &str = "qwen2.5-coder:7b";

/// Tools like the host's: each with the fields it needs, all strings.
fn tools() -> Vec<serde_json::Value> {
    let hands: [(&str, &[&str]); 6] =
        [("run", &["command"]), ("git", &["arguments"]), ("patch", &["path", "change"]), ("sudo", &["command"]), ("claude", &["ask"]), ("grok", &["ask"])];
    hands
        .iter()
        .map(|(name, fields)| {
            let props: serde_json::Map<String, serde_json::Value> =
                fields.iter().map(|f| (f.to_string(), json!({"type": "string", "description": f}))).collect();
            json!({"type": "function", "function": {"name": name, "description": name,
                "parameters": {"type": "object", "required": fields, "properties": props}}})
        })
        .collect()
}

#[test]
fn a_step_goes_to_the_endpoint_named_or_the_ollama_beside_him() {
    assert_eq!(endpoint_or(None, ""), OLLAMA_DEFAULT);
    assert_eq!(endpoint_or(Some(""), ""), OLLAMA_DEFAULT);
    assert_eq!(endpoint_or(Some("http://models:11434/"), ""), "http://models:11434");
    assert_eq!(endpoint_or(None, "http://box:11434/"), "http://box:11434");
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|mark| mark == b"\r\n\r\n")
        .map(|at| at + 4)
}

fn body_ready(buf: &[u8]) -> bool {
    let Some(at) = header_end(buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..at]).to_ascii_lowercase();
    let length = head
        .split("content-length:")
        .nth(1)
        .and_then(|rest| rest.trim().split(|c: char| !c.is_ascii_digit()).next());
    let need = length.and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
    buf.len() >= at + need
}

fn read_request(sock: &mut std::net::TcpStream) -> String {
    sock.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    while buf.len() < 65536 && !body_ready(&buf) {
        match sock.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn reply_json(sock: &mut std::net::TcpStream, body: &str) {
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    sock.write_all(head.as_bytes()).unwrap();
    sock.write_all(body.as_bytes()).unwrap();
}

/// One request per answer, in turn. The captured requests are what the client sent.
fn several(answers: Vec<String>, got: Arc<Mutex<Vec<String>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for answer in answers {
            let (mut sock, _) = listener.accept().unwrap();
            got.lock().unwrap().push(read_request(&mut sock));
            reply_json(&mut sock, &answer);
        }
    });
    url
}

/// One request, then the answer. The captured request is what the client sent.
fn once(answer: String, got: Arc<Mutex<String>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        *got.lock().unwrap() = read_request(&mut sock);
        reply_json(&mut sock, &answer);
    });
    url
}

#[tokio::test]
async fn a_step_returns_the_tool_call_and_runs_nothing() {
    let got = Arc::new(Mutex::new(String::new()));
    let answer = r#"{"message":{"role":"assistant","content":"Looking.","tool_calls":[{"function":{"name":"git","arguments":{"arguments":"status"}}}]}}"#;
    let endpoint = once(answer.into(), got.clone());
    let req = super::StepRequest {
        endpoint: endpoint.clone(),
        model: SMALL.into(),
        messages: vec![json!({"role": "user", "content": "status"})],
        tools: tools(),
        num_ctx: 8192,
        think: false,
    };
    let step = super::chat::complete(&req).await.unwrap();
    assert_eq!(step.text, "Looking.");
    assert_eq!(step.calls[0]["function"]["name"], "git");
    let sent = got.lock().unwrap().clone();
    assert!(sent.starts_with("POST /api/chat "));
    assert!(sent.contains(SMALL));
    assert_eq!(step.calls.len(), 1);
}

#[tokio::test]
async fn the_server_steps_at_the_endpoint_a_caller_names() {
    let got = Arc::new(Mutex::new(String::new()));
    let answer = r#"{"message":{"role":"assistant","content":"Done.","tool_calls":[]}}"#;
    let endpoint = once(answer.into(), got.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let image = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, super::http::router()).await.unwrap() });
    let client = reqwest::Client::new();
    for _ in 0..50 {
        if client
            .get(format!("{image}/health"))
            .send()
            .await
            .ok()
            .is_some_and(|r| r.status().is_success())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let health: serde_json::Value = client.get(format!("{image}/health")).send().await.unwrap().json().await.unwrap();
    assert_eq!(health, json!({"ok": true, "module": "coder", "version": env!("CARGO_PKG_VERSION")}));
    let step: serde_json::Value = client
        .post(format!("{image}/v1/step"))
        .json(&json!({
            "endpoint": endpoint,
            "model": SEVEN,
            "messages": [{"role": "user", "content": "@coder status"}],
            "tools": tools(),
            "num_ctx": 4096,
            "think": false,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let text = step["text"].as_str().unwrap();
    assert!(text.starts_with("Done.\n\n⏱ Asked "), "{text}");
    assert_eq!(step["calls"], json!([]));
    assert_eq!(step["ran"], json!([]));
    let sent = got.lock().unwrap().clone();
    assert!(sent.contains("POST /api/chat"));
    assert!(sent.contains(SEVEN));
}

#[tokio::test]
async fn a_v1_endpoint_is_spoken_to_as_openai() {
    let got = Arc::new(Mutex::new(String::new()));
    let answer = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"","tool_calls":[{"id":"call_1","type":"function","function":{"name":"run","arguments":"{\"command\":\"ls\"}"}}]}}]}"#;
    let endpoint = format!("{}/v1", once(answer.into(), got.clone()));
    let req = super::StepRequest {
        endpoint,
        model: SMALL.into(),
        messages: vec![
            json!({"role": "user", "content": "list it"}),
            json!({"role": "assistant", "content": "", "tool_calls": [{"function": {"name": "run", "arguments": {"command": "pwd"}}}]}),
            json!({"role": "tool", "content": "/home/elf"}),
            json!({"role": "user", "content": "and the files"}),
        ],
        tools: tools(),
        num_ctx: 4096,
        think: false,
    };
    let step = super::chat::complete(&req).await.unwrap();
    assert_eq!(step.calls.len(), 1);
    assert_eq!(step.calls[0]["function"]["name"], "run");
    assert_eq!(step.calls[0]["function"]["arguments"]["command"], "ls");
    let sent = got.lock().unwrap().clone();
    assert!(sent.starts_with("POST /v1/chat/completions "), "{sent}");
    assert!(sent.contains("\"max_tokens\":1088"));
    assert!(!sent.contains("num_ctx"));
    assert!(sent.contains(r#""arguments":"{\"command\":\"pwd\"}""#), "{sent}");
    assert!(sent.contains(r#""tool_call_id":"call_1""#), "{sent}");
}

#[test]
fn the_endpoint_can_be_pinned() {
    assert_eq!(pinned("", Some("http://host:11434"), ""), "http://host:11434");
    assert_eq!(pinned("", None, ""), OLLAMA_DEFAULT);
    assert_eq!(
        pinned("http://127.0.0.1:8092/v1/", Some("http://host:11434"), "http://x:1"),
        "http://127.0.0.1:8092/v1"
    );
}

#[test]
fn a_call_written_into_the_text_is_read_back() {
    let text = "Looking.\n```json\n{\n  \"name\": \"run\",\n  \"arguments\": {\n    \"command\": \"ls\"\n  }\n}\n```\nThat lists it.";
    let (kept, calls) = calls_in_text(text, &tools());
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["function"]["name"], "run");
    assert_eq!(calls[0]["function"]["arguments"]["command"], "ls");
    assert_eq!(kept, "Looking.\nThat lists it.");
    // a name that is not a tool, with the fields of exactly one
    let (kept, calls) =
        calls_in_text(r#"{"name": "edit", "arguments": {"path": "a.py", "change": "x"}}"#, &tools());
    assert_eq!(calls[0]["function"]["name"], "patch");
    assert_eq!(calls[0]["function"]["arguments"]["path"], "a.py");
    assert_eq!(kept, "");
    // `command` is run's field and sudo's, `ask` several tools': not guessed
    for block in [
        r#"{"name": "ls", "arguments": {"command": "ls -la"}}"#,
        r#"{"name": "helper", "arguments": {"ask": "x"}}"#,
    ] {
        let (kept, calls) = calls_in_text(block, &tools());
        assert!(calls.is_empty(), "{block}");
        assert_eq!(kept, block);
    }
    // the braces doubled: one pair comes off, and the call is read
    let doubled = "Reading.\n{{\"name\": \"now\", \"arguments\": {}}}\n{{\"name\": \"now\", \"arguments\": {}}}";
    let (kept, calls) = calls_in_text(doubled, &[super::now_tool()]);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls.iter().all(|c| c["function"]["name"] == "now"));
    assert_eq!(kept, "Reading.");
    // prose with braces that is no call stays as it is
    let prose = "A set {a, b} and an object {\"k\": 1} are not calls.";
    let (kept, calls) = calls_in_text(prose, &tools());
    assert!(calls.is_empty());
    assert_eq!(kept, prose);
    let (kept, calls) = calls_in_text("plain words", &[]);
    assert!(calls.is_empty());
    assert_eq!(kept, "plain words");
}

#[test]
fn the_ask_is_the_last_user_message_clipped() {
    use super::pages::{ask_of, clip};
    assert_eq!(clip("a  b\n c", 10), "a b c");
    assert_eq!(clip("abcdef", 4), "abc…");
    let talk = [
        json!({"role": "system", "content": "who"}),
        json!({"role": "user", "content": "first"}),
        json!({"role": "assistant", "content": "ok"}),
        json!({"role": "user", "content": "second\nask"}),
    ];
    assert_eq!(ask_of(&talk), "second ask");
    assert_eq!(ask_of(&[]), "");
}

#[tokio::test]
async fn the_pages_are_served_and_a_page_step_is_kept() {
    let got = Arc::new(Mutex::new(String::new()));
    let answer = r#"{"message":{"role":"assistant","content":"Kept.","tool_calls":[]}}"#;
    let endpoint = once(answer.into(), got.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, super::http::router()).await.unwrap() });
    let client = reqwest::Client::new();
    for _ in 0..50 {
        if client.get(format!("{site}/health")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for (path, mark) in [("/", "glitter antlers"), ("/status", "What he did lately")] {
        let r = client.get(format!("{site}{path}")).send().await.unwrap();
        assert!(r.status().is_success(), "{path}");
        assert!(r.headers()["content-type"].to_str().unwrap().starts_with("text/html"));
        let page = r.text().await.unwrap();
        assert!(page.contains(mark), "{path}");
        assert!(!page.contains("null/*PERSONA*/"), "{path}: the card went in");
    }
    let step = client
        .post(format!("{site}/v1/step"))
        .header("X-Coder-From", "page")
        .json(&json!({"endpoint": endpoint, "model": SEVEN, "num_ctx": 4096, "think": false,
            "messages": [{"role": "user", "content": "page ask, kept"}], "tools": [],
            "last": "The visitor's last message: \"page ask, kept\". Answer it now."}))
        .send()
        .await
        .unwrap();
    assert!(step.status().is_success());
    // the page's last line is read last of all, after the clock's
    let sent = got.lock().unwrap().clone();
    let sent: serde_json::Value = serde_json::from_str(&sent[sent.find("\r\n\r\n").unwrap() + 4..]).unwrap();
    let messages = sent["messages"].as_array().unwrap();
    let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
    // the disclaimer first, then the page's talk
    assert_eq!(roles, ["system", "user", "system", "system"]);
    assert_eq!(messages[0]["content"], super::chat::DISCLAIMER);
    assert!(messages[2]["content"].as_str().unwrap().contains(" UTC (unix "), "the clock line, then");
    assert_eq!(messages[3]["content"], "The visitor's last message: \"page ask, kept\". Answer it now.");
    let s: serde_json::Value = client.get(format!("{site}/api/status")).send().await.unwrap().json().await.unwrap();
    assert_eq!(s["name"], "coder");
    assert!(s["steps"].as_u64().unwrap() >= 1);
    let kept = s["recent"].as_array().unwrap().iter().find(|r| r["ask"] == "page ask, kept").cloned().unwrap();
    assert_eq!(kept["from"], "page");
    assert!(kept["reply"].as_str().unwrap().starts_with("Kept. ⏱ Asked "), "{}", kept["reply"]);
}

#[test]
fn the_card_is_his_prompt_greetings_and_lore() {
    use super::persona::{CARD, landing, of};
    let me = of(CARD);
    assert_eq!(me["name"], "Coder");
    let system = me["system"].as_str().unwrap();
    assert!(system.starts_with("You are Coder"));
    assert!(system.contains("Scenario: Santa's Workshop"));
    assert!(system.contains("concretely"), "he still answers the ask");
    assert!(!system.contains("{{"), "no {{char}} or {{user}} left");
    assert_eq!(me["greetings"].as_array().unwrap().len(), 3);
    assert!(!me["after"].as_str().unwrap().is_empty());
    let lore = me["lore"].as_array().unwrap();
    assert_eq!(lore.len(), 3);
    assert!(lore.iter().all(|e| !e["keys"].as_array().unwrap().is_empty()));

    let odd_card = r#"{"data":{"name":"X","first_mes":"hi {{user}}","system_prompt":"be </script> {{char}}",
        "character_book":{"entries":[{"keys":["Tag"],"content":"c","enabled":false},{"keys":[],"content":"k","constant":true}]}}}"#;
    let odd = of(odd_card);
    assert_eq!(odd["greetings"], json!(["hi the visitor"]));
    assert_eq!(odd["lore"], json!([{"keys": [], "always": true, "content": "k"}]));
    assert_eq!(of("not json")["name"], "Coder");
    let page = landing("<script>const P = null/*PERSONA*/;</script>", odd_card);
    assert!(!page.contains("</script> X") && page.contains("<\\/script> X"));
}

#[test]
fn his_page_says_he_can_be_wrong() {
    // under the talk, always in view; the same words as the host's /coder page (Coder.jsx VERIFY)
    let page = super::pages::LANDING;
    let note = r#"<p class="verify" id="verify" role="note">Coder can make mistakes. Check what he tells you before you rely on it.</p>"#;
    assert!(page.contains(note));
    assert!(page.find(r#"id="log""#).unwrap() < page.find(note).unwrap());
    assert!(page.find(note).unwrap() < page.find(r#"<form id="ask">"#).unwrap());
}

#[test]
fn the_clock_reads_as_utc_and_the_footer_says_how_long() {
    use super::clock::{Spent, civil, footer, reading, told};
    assert_eq!(civil(0), "1970-01-01 00:00:00 UTC");
    assert_eq!(civil(951_782_400), "2000-02-29 00:00:00 UTC");
    assert_eq!(civil(1_796_416_819), "2026-12-04 20:40:19 UTC"); // what `date` said
    assert_eq!(reading(1_796_416_819_042), "unix 1796416819.042 (2026-12-04 20:40:19 UTC)");

    let llama = json!({"timings": {"prompt_n": 1150, "prompt_ms": 31200.5, "predicted_n": 48, "predicted_ms": 10500.0}});
    let spent = Spent::of(&llama);
    assert_eq!(spent.prompt_n, 1150);
    assert_eq!(spent.predicted_ms, 10500.0);
    let ollama = json!({"prompt_eval_count": 20, "prompt_eval_duration": 2_000_000_000u64, "eval_count": 5, "eval_duration": 500_000_000u64});
    assert_eq!(Spent::of(&ollama), Spent { prompt_n: 20, prompt_ms: 2000.0, predicted_n: 5, predicted_ms: 500.0 });
    assert_eq!(Spent::of(&json!({})), Spent::default());

    let reads = [reading(1_796_416_830_100), reading(1_796_416_841_200)];
    let line = footer(1_796_416_819, 1_796_416_861, &spent, &reads);
    assert_eq!(
        line,
        "⏱ Asked 2026-12-04 20:40:19 UTC (unix 1796416819), answered 20:41:01 (unix 1796416861): 42 s passed. \
The model itself counted 31.2 s reading 1150 tokens and 10.5 s writing 48. The clock was read 2 times: \
unix 1796416830.100 (2026-12-04 20:40:30 UTC), unix 1796416841.200 (2026-12-04 20:40:41 UTC)."
    );
    assert_eq!(
        super::clock::numbered(&reads),
        "reading 1: unix 1796416830.100 (2026-12-04 20:40:30 UTC); \
reading 2: unix 1796416841.200 (2026-12-04 20:40:41 UTC), 11.100 s after reading 1"
    );
    let bare = footer(1_796_428_799, 1_796_428_801, &Spent::default(), &[]);
    assert_eq!(bare, "⏱ Asked 2026-12-04 23:59:59 UTC (unix 1796428799), answered 2026-12-05 00:00:01 (unix 1796428801): 2 s passed.");

    let plain = told(1_796_416_819, false);
    assert_eq!(plain["role"], "system");
    let text = plain["content"].as_str().unwrap();
    assert!(text.contains("It was 2026-12-04 20:40:19 UTC (unix 1796416819) when this was sent"));
    assert!(!text.contains("`now`"));
    assert!(told(1, true)["content"].as_str().unwrap().contains("the tool `now` reads the clock"));
}

#[tokio::test]
async fn he_reads_the_clock_himself_and_is_asked_again_with_it() {
    let got = Arc::new(Mutex::new(Vec::new()));
    let first = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"Let me look.","tool_calls":[
        {"id":"call_1","type":"function","function":{"name":"now","arguments":"{}"}},
        {"id":"call_2","type":"function","function":{"name":"now","arguments":"{}"}}]}}],
        "timings":{"prompt_n":100,"prompt_ms":1000.0,"predicted_n":10,"predicted_ms":500.0}}"#;
    let second = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"Two readings, and they differ.","tool_calls":[
        {"id":"call_3","type":"function","function":{"name":"run","arguments":"{\"command\":\"date +%s\"}"}}]}}],
        "timings":{"prompt_n":200,"prompt_ms":2000.0,"predicted_n":20,"predicted_ms":1500.0}}"#;
    let endpoint = format!("{}/v1", several(vec![first.into(), second.into()], got.clone()));
    let req = super::StepRequest {
        endpoint,
        model: "coder".into(),
        messages: vec![
            json!({"role": "system", "content": "You are Coder."}),
            json!({"role": "user", "content": "the unix time, twice"}),
        ],
        tools: vec![super::now_tool(), tools()[0].clone()],
        num_ctx: 4096,
        think: false,
    };
    let done = super::clock::answer(req, None).await.unwrap();
    assert!(done.step.text.starts_with("Two readings, and they differ.\n\n⏱ Asked "), "{}", done.step.text);
    assert!(done.step.text.contains("The model itself counted 3.0 s reading 300 tokens and 2.0 s writing 30. The clock was read 2 times: unix "), "{}", done.step.text);
    assert_eq!(done.step.calls.len(), 1, "the run call is the host's; the now calls were his");
    assert_eq!(done.step.calls[0]["function"]["name"], "run");
    assert_eq!(done.ran.len(), 2);
    assert_eq!(done.ran[0]["name"], "now");
    assert!(done.ran[0]["result"].as_str().unwrap().starts_with("unix "), "{}", done.ran[0]);

    let sent = got.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert!(sent[0].contains(" UTC (unix "), "the time is told before the prompt");
    assert!(sent[0].contains("the tool `now` reads the clock"));
    let again: serde_json::Value = serde_json::from_str(&sent[1][sent[1].find("\r\n\r\n").unwrap() + 4..]).unwrap();
    let messages = again["messages"].as_array().unwrap();
    let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "system", "assistant", "tool", "tool"]);
    assert_eq!(messages[3]["content"], "Let me look.");
    assert_eq!(messages[3]["tool_calls"][1]["id"], "call_2");
    assert_eq!(messages[5]["tool_call_id"], "call_2");
    assert!(messages[4]["content"].as_str().unwrap().contains(" UTC)"));
    let out = super::chat::out_of(&done.step, &done.ran);
    assert_eq!(out["ran"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn after_two_clock_rounds_the_tool_is_put_away_and_he_answers() {
    let got = Arc::new(Mutex::new(Vec::new()));
    let call = r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"now","arguments":{}}}]}}"#;
    let words = r#"{"message":{"role":"assistant","content":"Two readings, the second later.","tool_calls":[]}}"#;
    let endpoint = several(vec![call.into(), call.into(), words.into()], got.clone());
    let req = super::StepRequest {
        endpoint,
        model: "coder".into(),
        messages: vec![json!({"role": "user", "content": "the time, again and again"})],
        tools: vec![super::now_tool()],
        num_ctx: 4096,
        think: false,
    };
    let done = super::clock::answer(req, None).await.unwrap();
    assert!(done.step.text.starts_with("Two readings, the second later.\n\n⏱ "), "{}", done.step.text);
    assert!(done.step.text.contains("The clock was read 2 times: unix "), "{}", done.step.text);
    assert_eq!(done.ran.len(), 2);
    let sent = got.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    let last: serde_json::Value = serde_json::from_str(&sent[2][sent[2].find("\r\n\r\n").unwrap() + 4..]).unwrap();
    assert!(last.get("tools").is_none(), "the tool is put away: {last}");
    let told = last["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(told["role"], "system");
    assert!(told["content"].as_str().unwrap().starts_with("You read the clock 2 times, each at a different moment: reading 1: unix "), "{told}");
    assert!(told["content"].as_str().unwrap().contains(" s after reading 1. Now answer"), "{told}");
    assert!(told["content"].as_str().unwrap().contains("say how many seconds passed between them"), "{told}");
    assert!(sent[1].contains("\"tools\""), "the clock rounds still offer it");
}

#[tokio::test]
async fn a_reply_with_no_words_is_asked_for_again() {
    // "Hello?" got a `now` call, then a lone `}` as the answer.
    let got = Arc::new(Mutex::new(Vec::new()));
    let call = r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"now","arguments":{}}}]}}"#;
    let brace = r#"{"message":{"role":"assistant","content":"}","tool_calls":[]}}"#;
    let words = r#"{"message":{"role":"assistant","content":"Hello! What shall we code?","tool_calls":[]}}"#;
    let endpoint = several(vec![call.into(), brace.into(), words.into()], got.clone());
    let req = super::StepRequest {
        endpoint,
        model: "coder".into(),
        messages: vec![json!({"role": "user", "content": "Hello?"})],
        tools: vec![super::now_tool()],
        num_ctx: 4096,
        think: false,
    };
    let done = super::clock::answer(req, Some("The visitor's last message: \"Hello?\".")).await.unwrap();
    assert!(done.step.text.starts_with("Hello! What shall we code?\n\n⏱ "), "{}", done.step.text);
    assert_eq!(done.ran.len(), 1);
    let sent = got.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    let again: serde_json::Value = serde_json::from_str(&sent[2][sent[2].find("\r\n\r\n").unwrap() + 4..]).unwrap();
    assert!(again.get("tools").is_none(), "the tool is put away: {again}");
    let messages = again["messages"].as_array().unwrap();
    assert_eq!(messages.last().unwrap()["content"], "The visitor's last message: \"Hello?\".", "the ask is read last again");
    assert!(messages[messages.len() - 2]["content"].as_str().unwrap().contains("no words"));
    assert!(!sent[2].contains("\"content\":\"}\""), "the brace is not sent back");
}

#[tokio::test]
async fn a_reply_that_stays_wordless_is_only_the_clock_line() {
    let got = Arc::new(Mutex::new(Vec::new()));
    let brace = r#"{"message":{"role":"assistant","content":"}","tool_calls":[]}}"#;
    let endpoint = several(vec![brace.into(), brace.into()], got.clone());
    let req = super::StepRequest {
        endpoint,
        model: "coder".into(),
        messages: vec![json!({"role": "user", "content": "Hello?"})],
        tools: vec![super::now_tool()],
        num_ctx: 4096,
        think: false,
    };
    let done = super::clock::answer(req, None).await.unwrap();
    assert!(done.step.text.starts_with("⏱ Asked "), "{}", done.step.text);
    assert_eq!(got.lock().unwrap().len(), 2, "asked again once, no more");
}

#[test]
fn template_tags_are_taken_out_of_his_text() {
    let echoed = "**Hello?**\n<tool_response>\nunix 1796442019.432 (2026-12-05 03:22:57 UTC)\n</tool_response>";
    let (kept, calls) = calls_in_text(echoed, &[super::now_tool()]);
    assert_eq!(kept, "**Hello?**");
    assert!(calls.is_empty());
    let (kept, calls) = calls_in_text("<tool_call>\n{\"name\": \"now\", \"arguments\": {}}\n</tool_call>", &[super::now_tool()]);
    assert_eq!(kept, "");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls_in_text("plain words", &[]).0, "plain words");
}

#[test]
fn the_disclaimer_joins_a_system_message_once() {
    // the master layer comes first
    let msgs = vec![json!({"role": "system", "content": "You are Coder."}), json!({"role": "user", "content": "hi"})];
    let once = super::chat::disclaimed(&msgs);
    assert_eq!(once[0]["content"], format!("{}\n\nYou are Coder.", super::chat::DISCLAIMER));
    assert_eq!(once.len(), 2);
    assert_eq!(super::chat::disclaimed(&once), once);
    let bare = super::chat::disclaimed(&[json!({"role": "user", "content": "hi"})]);
    assert_eq!(bare[0], json!({"role": "system", "content": super::chat::DISCLAIMER}));
}

#[test]
fn his_state_is_read_from_the_pinned_server_or_else_ollama() {
    // a llama-server is pinned; unpinned, his Ollama is read
    let (url, shown) = super::pages::probe_of(" http://coder-llm:8080/v1/ ", "http://server:11434");
    assert_eq!((url.as_str(), shown.as_str()), ("http://coder-llm:8080/v1/models", "http://coder-llm:8080/v1"));
    let (url, shown) = super::pages::probe_of("", "http://server:11434/");
    assert_eq!((url.as_str(), shown.as_str()), ("http://server:11434/api/tags", "http://server:11434"));
    assert_eq!(super::pages::probe_of("", "").0, format!("{}/api/tags", super::OLLAMA_DEFAULT));
}

#[test]
fn his_state_is_read_from_the_ollama_the_host_names() {
    // a caller that names the endpoint of its steps sends it in X-Coder-Endpoint
    assert_eq!(super::pages::ollama_of(" http://host.docker.internal:11434 ", "http://localhost:11434"), "http://host.docker.internal:11434");
    assert_eq!(super::pages::ollama_of("", "http://localhost:11434"), "http://localhost:11434");
    assert_eq!(super::pages::ollama_of("  ", ""), "");
}
// ---- the library -------------------------------------------------

const SHELF: &str = "#title\tDataFlex 2016 (18.2) help
#names\tdataflex vdf
#weight\tLanguageReference\t1.5
#weight\tVdfClassRef\t1.0
LanguageReference\tProperty › Purpose\tTo create properties in class and object definitions.
LanguageReference\tProperty › Syntax\tProperty {type} {name} [{initial-value}]
LanguageReference\tProperty › What It Does\tYou may define properties of classes and objects with the property command.
VdfClassRef\tcWebButton [Property piWidth] › piWidth - cWebButton\tDeclare a property piWidth: Property Integer piWidth. Type: Property\\nAccess: Read/Write
VdfClassRef\tClass: cWebButton › Object Placement\tButton controls must be placed within a web container.\\nObject oOkBtn is a cWebButton\\nEnd_Object
LanguageReference\tFunction_Return › Purpose\tTo return execution from a function with a return value.
LanguageReference\tFunction_Return › Syntax\tFunction_Return {returnValue}
LanguageReference\tLoop › Syntax\tFor\\nLoop
";

#[test]
fn the_library_reads_its_file() {
    let lib = crate::Library::parse(SHELF);
    assert_eq!(lib.title, "DataFlex 2016 (18.2) help");
    assert_eq!(lib.rows.len(), 8);
    assert_eq!(lib.rows[4].text, "Button controls must be placed within a web container.\nObject oOkBtn is a cWebButton\nEnd_Object");
    assert_eq!(crate::library::topic_names("Class: cWebButton (Abstract)"), ["cwebbutton"]);
    assert_eq!(crate::library::topic_names("cWebHtmlBox [Property piHeight]"), ["cwebhtmlbox", "piheight"]);
    assert_eq!(crate::library::topic_names("Message_Box"), ["message_box", "message box"]);
}

#[test]
fn the_library_shows_the_command_and_its_syntax() {
    let lib = crate::Library::parse(SHELF);
    let note = crate::library_note(&lib, "How do I declare a property in DataFlex?").unwrap();
    let first = note.lines().nth(1).unwrap();
    assert_eq!(first, "[LanguageReference: Property › Purpose]");
    assert!(note.contains("Property <type> <name> [<initial-value>]"), "{note}");
    assert!(note.starts_with("From the DataFlex 2016 (18.2) help, the pages nearest this ask:"));
    assert!(note.ends_with("Answer with DataFlex code written like the code in these pages."));
    // a name the ask says: Function_Return as one word, cWebButton as two
    assert!(crate::library_note(&lib, "What does Function_Return do?").unwrap().contains("Function_Return <returnValue>"));
    assert!(crate::library_note(&lib, "put a web button on a DataFlex page").unwrap().contains("[VdfClassRef: Class: cWebButton › Object Placement]"));
}

#[test]
fn the_library_stays_out_of_other_asks() {
    let lib = crate::Library::parse(SHELF);
    assert_eq!(crate::library_note(&lib, "Write a hello world in python please"), None);
    assert_eq!(crate::library_note(&lib, "hi there"), None);
    // words the manual shares are not enough: the deploy's git ask
    assert_eq!(crate::library_note(&lib, "show the branch and uncommitted changes in the current checkout"), None);
    assert_eq!(crate::library_note(&lib, "declare a property"), None);
    // a topic in its own spelling is enough
    assert!(crate::library_note(&lib, "how does Function_Return work").is_some());
    assert!(crate::library_note(&lib, "place a cWebButton").is_some());
    // naming the subject brings it back
    assert!(crate::library_note(&lib, "a python script that writes a DataFlex property").is_some());
}

#[test]
fn the_library_goes_before_the_clock_once() {
    let lib = crate::Library::parse(SHELF);
    let mut messages = vec![json!({"role": "system", "content": "card"}), json!({"role": "user", "content": "declare a property in DataFlex"})];
    assert!(crate::library::add(&lib, &mut messages).is_some());
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[2]["role"], "system");
    // comfy-bot's study already gave pages: none from here
    let mut studied = vec![json!({"role": "system", "content": "card\n\nFrom the documents you studied (DataFlex), the pages nearest this ask:"}),
                           json!({"role": "user", "content": "declare a property"})];
    assert!(crate::library::add(&lib, &mut studied).is_none());
    assert_eq!(studied.len(), 2);
}

#[test]
fn a_tutorial_shows_its_code() {
    let shelf = "#title\tDataFlex 2016 (18.2) help\n#names\tdataflex vdf\n\
QuickStart\tFirst View › Creating a \"Hello, World\" view\tWe are going to make a Hello World view with two forms and a button. The view you will create is simple.\n\
QuickStart\tFirst View › Creating a \"Hello, World\" view › Tip\tPress F1 on a property for its help.\n\
QuickStart\tFirst View › Creating a \"Hello, World\" view › Commenting Code\t".to_string()
        + &"Comments are lines of prose about the code, and this one says a lot about them. ".repeat(6)
        + "\\nObject oGoButton is a Button\\nSet Label to \"Go\"\\nProcedure OnClick\\nMove \"Hello, \" to sHello\\nEnd_Procedure\\nEnd_Object\n";
    let lib = crate::Library::parse(&shelf);
    let note = crate::library_note(&lib, "make a hello world view in dataflex").unwrap();
    assert!(note.contains("› Commenting Code]\nObject oGoButton is a Button\n"), "{note}");
}

#[test]
fn the_manuals_braces_become_angles() {
    use crate::library::unbraced;
    assert_eq!(unbraced("Property {type} {name} [{initial-value}]"), "Property <type> <name> [<initial-value>]");
    // code's own braces stay
    assert_eq!(unbraced("{ WebProperty=True }"), "{ WebProperty=True }");
    assert_eq!(unbraced("Move {x} to {"), "Move <x> to {");
}

#[test]
fn his_own_calls_are_told_from_the_hosts() {
    let call = |name: &str| json!({"id": name, "type": "function", "function": {"name": name, "arguments": {}}});
    let calls = || vec![call("now"), call("list_directory"), call("run")];
    let names = |v: &[serde_json::Value]| v.iter().map(|c| c["function"]["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let (own, others) = super::clock::mine(calls(), true);
    assert_eq!(names(&own), ["now"]);
    assert_eq!(names(&others), ["list_directory", "run"]);
    // put away, his call is dropped, not handed to the host
    let (own, others) = super::clock::mine(calls(), false);
    assert!(own.is_empty());
    assert_eq!(names(&others), ["list_directory", "run"]);
}

#[test]
fn a_reply_that_is_only_a_written_call_is_known() {
    assert!(super::clock::lone_call(r#"{"name": "read_file", "arguments": {"path": "/srv"}}"#));
    assert!(super::clock::lone_call("```json\n{\"name\": \"x\", \"arguments\": {}}\n```"));
    for words in ["", "It is in /srv.", r#"{"name": 3, "arguments": {}}"#, r#"{"name": "x"}"#, r#"Here: {"name": "x", "arguments": {}}"#] {
        assert!(!super::clock::lone_call(words), "{words}");
    }
}

#[test]
fn module_json_matches_the_server() {
    let module: serde_json::Value = serde_json::from_str(include_str!("../module.json")).unwrap();
    assert_eq!(module["id"], "coder");
    assert_eq!(module["port"], 8091);
    assert_eq!(module["health"], "/health");
    let mut named: Vec<String> = module["host_only"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_string()).collect();
    named.sort();
    let mut served: Vec<String> = super::http::ROUTES.iter().map(|r| r.to_string()).collect();
    served.sort();
    assert_eq!(named, served);
}

#[tokio::test]
async fn every_route_named_is_served() {
    use tower::ServiceExt;
    for route in super::http::ROUTES {
        let (method, path) = route.split_once(' ').unwrap();
        let ask = axum::http::Request::builder().method(method).uri(path).header("content-type", "application/json");
        let got = super::http::router().oneshot(ask.body(axum::body::Body::from("{}")).unwrap()).await.unwrap();
        assert!(got.status() != 404 && got.status() != 405, "{route}: {}", got.status());
    }
}
