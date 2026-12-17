//! A small model's tool call, written into its text instead of made. The
//! 1.5B answers a tool question with a JSON block in its prose,
//! `{"name": "run", "arguments": {"command": "ls"}}`, often in a ```json
//! fence, and sometimes under a name that is not a tool but with the fields
//! of one. This reads such a block back as the call, when it names a tool
//! she has or its fields fit exactly one of them, and takes it out of the
//! text. A proper `tool_calls` answer never comes here.

use serde_json::{Map, Value, json};

/// A tool's name and its required fields, from the request's tool list.
fn shapes(tools: &[Value]) -> Vec<(String, Vec<String>)> {
    tools
        .iter()
        .filter_map(|tool| {
            let fun = tool.get("function")?;
            let name = fun.get("name")?.as_str()?.to_string();
            let fields = fun
                .pointer("/parameters/required")
                .and_then(Value::as_array)
                .map(|rows| rows.iter().filter_map(|f| f.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            Some((name, fields))
        })
        .collect()
}

/// The tool the block means: by name, else the one tool whose required
/// fields are exactly the arguments' keys.
fn tool_for(name: &str, arguments: &Map<String, Value>, shapes: &[(String, Vec<String>)]) -> Option<String> {
    if shapes.iter().any(|(have, _)| have == name) {
        return Some(name.to_string());
    }
    let mut keys: Vec<&str> = arguments.keys().map(String::as_str).collect();
    keys.sort_unstable();
    let fits: Vec<&String> = shapes
        .iter()
        .filter(|(_, fields)| {
            let mut fields: Vec<&str> = fields.iter().map(String::as_str).collect();
            fields.sort_unstable();
            !fields.is_empty() && fields == keys
        })
        .map(|(name, _)| name)
        .collect();
    match fits.as_slice() {
        [one] => Some((*one).clone()),
        _ => None,
    }
}

/// The span of the first balanced `{...}` in `text` starting at `from`.
fn object_span(text: &str, from: usize) -> Option<(usize, usize)> {
    let start = from + text[from..].find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (at, ch) in text[start..].char_indices() {
        match (in_string, escaped, ch) {
            (true, true, _) => escaped = false,
            (true, false, '\\') => escaped = true,
            (true, false, '"') => in_string = false,
            (true, _, _) => {}
            (false, _, '"') => in_string = true,
            (false, _, '{') => depth += 1,
            (false, _, '}') => {
                depth -= 1;
                if depth == 0 {
                    return Some((start, start + at + ch.len_utf8()));
                }
            }
            _ => {}
        }
    }
    None
}

/// The block as JSON. The 1.5B sometimes doubles the braces
/// (`{{"name": "now", "arguments": {}}}`): one pair is taken off then.
fn parsed(block: &str) -> Option<Value> {
    serde_json::from_str(block).ok().or_else(|| {
        let inner = block.strip_prefix('{')?.strip_suffix('}')?.trim();
        serde_json::from_str(inner).ok()
    })
}

/// One block read as a call, if it is one.
fn call_in(block: &str, shapes: &[(String, Vec<String>)]) -> Option<Value> {
    let value = parsed(block)?;
    let name = value.get("name").and_then(Value::as_str).unwrap_or("").trim();
    let arguments = match value.get("arguments").or_else(|| value.get("parameters")) {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    let tool = tool_for(name, &arguments, shapes)?;
    Some(json!({"function": {"name": tool, "arguments": Value::Object(arguments)}}))
}

/// Takes the fence around a cut block out of the text with it.
fn without(text: &str, start: usize, end: usize) -> String {
    let head = text[..start].trim_end();
    let tail = text[end..].trim_start();
    let head = head.strip_suffix("```json").or_else(|| head.strip_suffix("```")).unwrap_or(head);
    let tail = tail.strip_prefix("```").unwrap_or(tail);
    format!("{}\n{}", head.trim_end(), tail.trim_start()).trim().to_string()
}

/// The text without the chat template's tags the 1.5B sometimes writes into
/// its reply: a `<tool_response>` block (it echoes the clock reading it was
/// given) and stray `<tool_call>` tags around a call it wrote.
pub fn untagged(text: &str) -> String {
    let mut kept = text.to_string();
    while let Some(start) = kept.find("<tool_response>") {
        let end = kept[start..]
            .find("</tool_response>")
            .map_or(kept.len(), |at| start + at + "</tool_response>".len());
        kept.replace_range(start..end, "");
    }
    for tag in ["<tool_call>", "</tool_call>", "</tool_response>"] {
        kept = kept.replace(tag, "");
    }
    if kept == text { kept } else { kept.trim().to_string() }
}

/// The calls written into `text`, and the text without them.
pub fn calls_in_text(text: &str, tools: &[Value]) -> (String, Vec<Value>) {
    let text = &untagged(text);
    let shapes = shapes(tools);
    if shapes.is_empty() {
        return (text.to_string(), Vec::new());
    }
    let mut kept = text.to_string();
    let mut calls = Vec::new();
    let mut from = 0usize;
    while let Some((start, end)) = object_span(&kept, from) {
        match call_in(&kept[start..end], &shapes) {
            Some(call) => {
                calls.push(call);
                kept = without(&kept, start, end);
                from = 0;
            }
            None => from = end,
        }
    }
    (kept, calls)
}
