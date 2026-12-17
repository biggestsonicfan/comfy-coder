//! Who Coder is on his own page: the owner's character card
//! (`persona/coder.json`, SillyTavern's chara_card_v2), compiled in. The
//! landing page gets it as JSON in its script: the system prompt (the card's
//! system prompt, description, personality and scenario, then how to answer),
//! the greetings, the instructions held after the talk, and the lore entries
//! with the words that call them up. comfy-bot's own
//! @coder steps do not use it: they bring their own short instructions.

use std::sync::OnceLock;

use serde_json::{Value, json};

pub const CARD: &str = include_str!("../persona/coder.json");

/// `{{user}}` in the card: whoever opened the page.
const USER: &str = "the visitor";

/// What the card leaves to the page: he answers the ask. Plain words: the
/// 1.5B copies a turn of phrase here into its answer ("Under the cheer,
/// here's...").
const WORK: &str = "Answer the visitor's questions about code briefly and concretely, \
with the code or the commands they ask for. A few sentences, then the code.";

fn text(data: &Value, key: &str, name: &str) -> String {
    data.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .replace("{{char}}", name)
        .replace("{{user}}", USER)
        .trim()
        .to_string()
}

/// The card as the page uses it. A card that does not read gives a plain
/// coder, so the page still works.
pub fn of(card: &str) -> Value {
    let card: Value = serde_json::from_str(card).unwrap_or(Value::Null);
    let data = card.get("data").unwrap_or(&card);
    let name = data
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or("Coder")
        .to_string();
    let scenario = text(data, "scenario", &name);
    let system = [
        text(data, "system_prompt", &name),
        text(data, "description", &name),
        text(data, "personality", &name),
        if scenario.is_empty() { String::new() } else { format!("Scenario: {scenario}") },
        WORK.to_string(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n");
    let mut greetings: Vec<String> = vec![text(data, "first_mes", &name)];
    if let Some(more) = data.get("alternate_greetings").and_then(Value::as_array) {
        greetings.extend(more.iter().filter_map(Value::as_str).map(|g| {
            g.replace("{{char}}", &name).replace("{{user}}", USER).trim().to_string()
        }));
    }
    greetings.retain(|g| !g.is_empty());
    let lore: Vec<Value> = data
        .pointer("/character_book/entries")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter(|e| e.get("enabled").and_then(Value::as_bool).unwrap_or(true))
                .filter_map(|e| {
                    let content = text(e, "content", &name);
                    let keys: Vec<String> = e
                        .get("keys")
                        .and_then(Value::as_array)?
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|k| k.trim().to_lowercase())
                        .filter(|k| !k.is_empty())
                        .collect();
                    let always = e.get("constant").and_then(Value::as_bool).unwrap_or(false);
                    (!content.is_empty() && (always || !keys.is_empty()))
                        .then(|| json!({"keys": keys, "always": always, "content": content}))
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "name": name,
        "system": system,
        "after": text(data, "post_history_instructions", &name),
        "greetings": greetings,
        "lore": lore,
    })
}

/// The landing page with the card in its script (`null/*PERSONA*/`).
pub fn landing(page: &str, card: &str) -> String {
    // `</` would end the script early
    let card = of(card).to_string().replace("</", "<\\/");
    page.replace("null/*PERSONA*/", &card)
}

pub fn landing_page() -> &'static str {
    static PAGE: OnceLock<String> = OnceLock::new();
    PAGE.get_or_init(|| landing(super::pages::LANDING, CARD))
}
