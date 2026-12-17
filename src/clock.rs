//! Coder's sense of time. Asked the unix time twice, he gave one
//! number twice: nothing told him the time, and nothing ran. Now every step
//! is wrapped in the clock. Before the prompt, a system line says what time
//! it is. A tool of his own, `now`, reads the clock the moment he calls it;
//! the agent answers that call itself (it runs nothing else) and asks the
//! model again with the reading, a few rounds at most, so two readings are
//! two readings. After the answer, a postprocessor appends one line to the
//! reply: when it was asked, when it was answered, how long that was, and
//! what the model server itself counted (prompt and generation time, in
//! llama-server's `timings` or Ollama's `*_duration`). That line is in his
//! text, so his next turn sees how long each earlier one took.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::chat::{Step, StepRequest, complete_spent};

/// The tool that reads the clock. No arguments.
pub const TOOL: &str = "now";
/// Clock rounds in one step: ask, answer the clock, ask again. After the
/// last, one more round with the tool put away, so he answers in words. Two:
/// the 1.5B calls again whenever the tool is offered, each round is 6-10 s
/// warm on a small machine, and Cloudflare cuts a reply off at 100 s.
const ROUNDS: usize = 2;

/// Milliseconds since the epoch.
pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// `YYYY-MM-DD HH:MM:SS UTC` of a unix time (Howard Hinnant's civil-from-days).
pub fn civil(unix: u64) -> String {
    format!("{} {} UTC", date_of(unix), time_of(unix))
}

fn date_of(unix: u64) -> String {
    let z = (unix / 86400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn time_of(unix: u64) -> String {
    let secs = unix % 86400;
    format!("{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// The `now` tool, for a caller that offers it (the talk page does).
pub fn tool() -> Value {
    json!({"type": "function", "function": {
        "name": TOOL,
        "description": "Reads the clock now: the unix time and the UTC date and time at this moment. Call it each time the time is asked for.",
        "parameters": {"type": "object", "properties": {}, "required": []},
    }})
}

fn offers(tools: &[Value]) -> bool {
    tools.iter().any(|t| t.pointer("/function/name").and_then(Value::as_str) == Some(TOOL))
}

fn is_now(call: &Value) -> bool {
    call.pointer("/function/name").and_then(Value::as_str) == Some(TOOL)
}

/// The system line before the prompt: when it was sent, that time passes,
/// and (when the tool is offered) that `now` is how he reads the clock. Tried
/// on a 1.5B: told "it is now X" beside the tool, it copied X and
/// wrote a ⏱ line of its own; told the time was X when sent and that it does
/// not know the time now, it calls the tool.
pub fn told(unix: u64, offered: bool) -> Value {
    let mut line = format!(
        "It was {} (unix {unix}) when this was sent to you; time has passed since, and passes while you read and write. \
A time in an earlier reply was right then and is past now. Do not write a ⏱ line yourself: the clock adds one to each reply, \
saying when it was asked and when it was answered.",
        civil(unix)
    );
    if offered {
        line.push_str(
            " You do not know the time now: the tool `now` reads the clock at the moment it runs. \
When asked the time, call `now`, and call it again each time it is asked again.",
        );
    }
    json!({"role": "system", "content": line})
}

/// What the `now` tool answers.
pub fn reading(ms: u128) -> String {
    let unix = (ms / 1000) as u64;
    format!("unix {}.{:03} ({})", unix, ms % 1000, civil(unix))
}

/// What the model server counted while it worked: prompt and generation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spent {
    pub prompt_n: u64,
    pub prompt_ms: f64,
    pub predicted_n: u64,
    pub predicted_ms: f64,
}

impl Spent {
    /// llama-server's `timings` (ms), else Ollama's `*_duration` (ns) and counts.
    pub fn of(data: &Value) -> Spent {
        let num = |path: &str| data.pointer(path).and_then(Value::as_f64).unwrap_or(0.0);
        if data.get("timings").is_some() {
            return Spent {
                prompt_n: num("/timings/prompt_n") as u64,
                prompt_ms: num("/timings/prompt_ms"),
                predicted_n: num("/timings/predicted_n") as u64,
                predicted_ms: num("/timings/predicted_ms"),
            };
        }
        Spent {
            prompt_n: num("/prompt_eval_count") as u64,
            prompt_ms: num("/prompt_eval_duration") / 1e6,
            predicted_n: num("/eval_count") as u64,
            predicted_ms: num("/eval_duration") / 1e6,
        }
    }

    fn add(&mut self, other: &Spent) {
        self.prompt_n += other.prompt_n;
        self.prompt_ms += other.prompt_ms;
        self.predicted_n += other.predicted_n;
        self.predicted_ms += other.predicted_ms;
    }

    fn is_empty(&self) -> bool {
        self.prompt_ms == 0.0 && self.predicted_ms == 0.0
    }
}

/// The line appended to a reply: asked, answered, how long, the model's own
/// count, and the clock readings he took on the way.
pub fn footer(asked: u64, answered: u64, spent: &Spent, readings: &[String]) -> String {
    let date = date_of(asked);
    let same_day = date_of(answered) == date;
    let end = if same_day { time_of(answered) } else { format!("{} {}", date_of(answered), time_of(answered)) };
    let mut line = format!(
        "⏱ Asked {date} {} UTC (unix {asked}), answered {end} (unix {answered}): {} s passed.",
        time_of(asked),
        answered.saturating_sub(asked)
    );
    if !spent.is_empty() {
        line.push_str(&format!(
            " The model itself counted {:.1} s reading {} tokens and {:.1} s writing {}.",
            spent.prompt_ms / 1000.0,
            spent.prompt_n,
            spent.predicted_ms / 1000.0,
            spent.predicted_n
        ));
    }
    match readings.len() {
        0 => {}
        1 => line.push_str(&format!(" The clock was read once: {}.", readings[0])),
        n => line.push_str(&format!(" The clock was read {n} times: {}.", readings.join(", "))),
    }
    line
}

fn readings_of(ran: &[Value]) -> Vec<String> {
    ran.iter()
        .filter(|r| r["name"] == TOOL)
        .filter_map(|r| r.get("result").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// A step through the clock: the done step, and what the agent ran for it
/// (each `now` call with its reading).
pub struct Done {
    pub step: Step,
    pub ran: Vec<Value>,
}

/// The unix seconds a reading (`unix 1796418558.537 (...)`) says.
fn seconds_of(reading: &str) -> Option<f64> {
    reading.strip_prefix("unix ")?.split_whitespace().next()?.parse().ok()
}

/// The readings numbered, each after the first with the seconds since the one
/// before, so the model sees that two readings are two times.
pub fn numbered(readings: &[String]) -> String {
    let mut out = Vec::with_capacity(readings.len());
    for (i, read) in readings.iter().enumerate() {
        let since = i
            .checked_sub(1)
            .and_then(|p| Some(seconds_of(read)? - seconds_of(&readings[p])?))
            .map(|d| format!(", {d:.3} s after reading {i}"))
            .unwrap_or_default();
        out.push(format!("reading {}: {read}{since}", i + 1));
    }
    out.join("; ")
}

/// The tool put away after the last clock round, and the model told to answer
/// with the readings: each of them, and the time between, when there are two.
fn put_away(req: &mut StepRequest, ran: &[Value]) {
    req.tools.retain(|t| !is_now(t));
    let readings = readings_of(ran);
    let told = match readings.len() {
        1 => format!("You read the clock once: {}. Now answer the user in plain words with that time.", readings[0]),
        n => format!(
            "You read the clock {n} times, each at a different moment: {}. Now answer the user in plain words: \
give the unix time of each reading, in order, and say how many seconds passed between them.",
            numbered(&readings)
        ),
    };
    req.messages.push(json!({"role": "system", "content": told}));
}

/// Whether a reply says nothing: no letter or digit in it. After a clock
/// round a 1.5B sometimes writes only `}`, the tail of the
/// call it made the round before.
pub fn wordless(text: &str) -> bool {
    !text.chars().any(char::is_alphanumeric)
}

/// A step's calls, the clock's apart from the caller's. One asked for after
/// the clock was put away is dropped, never handed to the caller.
pub fn mine(calls: Vec<Value>, clock_out: bool) -> (Vec<Value>, Vec<Value>) {
    let (own, others): (Vec<Value>, Vec<Value>) = calls.into_iter().partition(is_now);
    (if clock_out { own } else { Vec::new() }, others)
}

/// The rounds of one step: ask, answer his `now` calls, ask again. The clock
/// is put away after ROUNDS rounds of it. The last step, what the model
/// server counted, and what ran.
async fn rounds(req: &mut StepRequest) -> Result<(Step, Spent, Vec<Value>), String> {
    let mut spent = Spent::default();
    let mut ran = Vec::new();
    let mut clock_rounds = 0;
    loop {
        let (step, took) = complete_spent(req).await?;
        spent.add(&took);
        let (calls, others) = mine(step.calls, clock_rounds < ROUNDS);
        let last = Step { text: step.text, calls: others };
        if calls.is_empty() {
            return Ok((last, spent, ran));
        }
        let mut results = Vec::with_capacity(calls.len());
        for _ in &calls {
            let read = reading(now_ms());
            ran.push(json!({"name": TOOL, "result": read}));
            results.push(json!({"role": "tool", "content": read}));
        }
        req.messages.push(json!({"role": "assistant", "content": last.text, "tool_calls": calls}));
        req.messages.extend(results);
        clock_rounds += 1;
        if clock_rounds == ROUNDS {
            put_away(req, &ran);
        }
    }
}

const NO_WORDS: &str = "Your reply had no words in it. Answer the visitor now, in plain words.";
const NO_TOOL: &str = "Your reply was a call to a tool you do not have, and nothing ran. Answer the visitor now, in plain words: \
say what you cannot do here, and what you can.";

/// Whether a reply is nothing but a call written out, to a tool he does not
/// have (one he has was read as a call, loose.rs): `{"name": "create_file",
/// "arguments": {...}}`, which the 7B writes when asked to change a file
/// it was given no tool for.
pub fn lone_call(text: &str) -> bool {
    let text = text.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    serde_json::from_str::<Value>(text).is_ok_and(|v| v.get("name").is_some_and(Value::is_string) && v.get("arguments").is_some())
}

/// A reply with no words and no call is asked for once more: the tool put
/// away, told so plainly, and the caller's last line read last again.
async fn mend(req: &mut StepRequest, why: &str, last: Option<&str>, spent: &mut Spent) -> Result<Step, String> {
    req.tools.retain(|t| !is_now(t));
    req.messages.push(json!({"role": "system", "content": why}));
    if let Some(line) = last {
        req.messages.push(json!({"role": "system", "content": line}));
    }
    let (step, took) = complete_spent(req).await?;
    spent.add(&took);
    let calls: Vec<Value> = step.calls.into_iter().filter(|c| !is_now(c)).collect();
    Ok(Step { text: step.text, calls })
}

/// One step, with the clock told before, `now` answered in between, and the
/// ⏱ line after. `last` is a system line the caller wants read last of all,
/// after the clock's own: the talk page restates the ask there. Put
/// before the clock line it did not work: the 1.5B greeted again, or skipped
/// `now` and made the times up. A reply with no words is asked for again once.
pub async fn answer(mut req: StepRequest, last: Option<&str>) -> Result<Done, String> {
    let asked = (now_ms() / 1000) as u64;
    req.messages.push(told(asked, offers(&req.tools)));
    let last = last.map(str::trim).filter(|l| !l.is_empty());
    if let Some(line) = last {
        req.messages.push(json!({"role": "system", "content": line}));
    }
    let (mut step, mut spent, ran) = rounds(&mut req).await?;
    if step.calls.is_empty() && wordless(&step.text) {
        step = mend(&mut req, NO_WORDS, last, &mut spent).await?;
    } else if step.calls.is_empty() && lone_call(&step.text) {
        step = mend(&mut req, NO_TOOL, last, &mut spent).await?;
    }
    if wordless(&step.text) {
        step.text.clear();
    }
    let answered = (now_ms() / 1000) as u64;
    let line = footer(asked, answered, &spent, &readings_of(&ran));
    step.text = if step.text.trim().is_empty() { line } else { format!("{}\n\n{line}", step.text.trim_end()) };
    Ok(Done { step, ran })
}
