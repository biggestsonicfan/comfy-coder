//! Coder's library: help sets, one text file each, searched for every step's ask; the nearest pages go
//! into his prompt as a system line before the clock's. The first is the
//! DataFlex 2016 help, so a small model writes DataFlex the way its manual
//! does instead of inventing it. The files are not in this repo.
//!
//! The search is BM25 over each section's label and text, with two pulls
//! toward the manual's own topics (on the DataFlex set, plain BM25 ranked
//! class-reference samples above the `Property` command's syntax): a topic
//! whose name the ask says (`Property`, `Function_Return`, `cWebButton` for
//! "web button") gains a fixed bonus, and each document counts by its weight
//! in the file (the Language Reference 1.5, the release notes 0.5). For each
//! of the best topics he is shown the section found and the topic's Syntax.
//!
//! `CODER_LIBRARY` names the folder of `.tsv` files (a rental has
//! them at /data/coder-library); unset, he has no library. It loads in
//! the background at start: a step that comes first goes without.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Value, json};

/// Topics he is shown for one ask.
const TOPICS: usize = 2;
/// Characters of his prompt the pages may take, in all: a slow
/// machine reads a prompt at about 9 tokens a second.
const BUDGET: usize = 1000;
/// Characters of one section at most, and the least worth showing.
const PIECE: usize = 420;
const PIECE_MIN: usize = 100;
/// The bonus for a topic the ask names, in BM25 points (an ordinary word
/// scores 1 to 8).
const NAMED: f64 = 12.0;
const K1: f64 = 1.2;
const B: f64 = 0.75;
/// Characters of the ask that are searched.
const ASK_CHARS: usize = 600;
/// The words comfy-bot's study starts its pages with: a step it already gave
/// pages is not given more.
const STUDIED: &str = "From the documents you studied";

/// Asks for code in another language get no pages, unless they name the
/// library's subject too.
const OTHER: &[&str] = &[
    "python", "javascript", "typescript", "java", "rust", "golang", "ruby", "php", "perl",
    "bash", "powershell", "kotlin", "swift", "haskell", "lua", "html", "css", "c++", "c#",
];
const COMMON: &str = "how what why when where which who can could would should does did done \
the and for with that this from into you your are was were use using write make give show code \
example please want need tell about there here them then than have has had not but all any its \
one two way get set new also just like some more most very";

pub struct Row {
    pub doc: String,
    pub label: String,
    pub text: String,
}

#[derive(Default)]
pub struct Library {
    pub title: String,
    names: Vec<String>,
    weight: HashMap<String, f64>,
    pub rows: Vec<Row>,
    lens: Vec<u32>,
    avg: f64,
    postings: HashMap<String, Vec<(u32, u32)>>,
    /// (doc, topic) to its rows, for a topic's Purpose, Syntax and Example
    under: HashMap<(String, String), Vec<usize>>,
    /// a topic's name, lowercased, to the rows under it
    named: HashMap<String, Vec<u32>>,
}

/// Lowercased runs of letters, digits and `_`.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn common() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| COMMON.split_whitespace().collect())
}

/// The topic a section is under: its label up to the first ` › `.
pub fn topic_of(label: &str) -> &str {
    label.split(" › ").next().unwrap_or(label).trim()
}

/// The names a topic answers to, lowercased: `Class: cWebButton (Abstract)`
/// is `cwebbutton`; `cWebHtmlBox [Property piHeight]` is the class and the
/// member; `Message_Box` is itself and `message box`.
pub fn topic_names(topic: &str) -> Vec<String> {
    let bare = topic.trim_start_matches("Class:").replace("(Abstract)", "");
    let (head, member) = match bare.split_once('[') {
        Some((head, rest)) => (head, rest.trim_end_matches(']').split_whitespace().last()),
        None => (bare.as_str(), None),
    };
    let mut out = vec![head.trim().to_lowercase()];
    if let Some(m) = member {
        out.push(m.to_lowercase());
    }
    if out[0].contains('_') {
        out.push(out[0].replace('_', " "));
    }
    out.retain(|n| n.chars().count() > 1);
    out
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            },
            (c, false) => out.push(c),
        }
    }
    out
}

impl Library {
    /// One library file's text (docs/library.md's format).
    pub fn parse(text: &str) -> Library {
        let mut lib = Library::default();
        lib.add_text(text);
        lib.index();
        lib
    }

    /// Every `.tsv` in `dir`, as one library; None when there is none.
    pub fn load(dir: &Path) -> Option<Library> {
        let mut files: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "tsv")).collect();
        files.sort();
        let mut lib = Library::default();
        for path in files {
            match std::fs::read_to_string(&path) {
                Ok(text) => lib.add_text(&text),
                Err(error) => eprintln!("comfy-coder: library {}: {error}", path.display()),
            }
        }
        lib.index();
        (!lib.rows.is_empty()).then_some(lib)
    }

    fn add_text(&mut self, text: &str) {
        for line in text.lines() {
            let mut cols = line.splitn(3, '\t');
            let (Some(a), Some(b)) = (cols.next(), cols.next()) else { continue };
            let c = cols.next().unwrap_or("");
            match a {
                "#title" => self.title = [self.title.as_str(), b].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join(", "),
                "#names" => self.names.extend(words(b)),
                "#weight" => { self.weight.insert(b.to_string(), c.trim().parse().unwrap_or(1.0)); }
                _ if a.starts_with('#') => {}
                _ => self.rows.push(Row { doc: a.into(), label: b.into(), text: unescape(c) }),
            }
        }
    }

    fn index(&mut self) {
        self.postings.clear();
        self.lens.clear();
        for (i, row) in self.rows.iter().enumerate() {
            let mut tf: HashMap<String, u32> = HashMap::new();
            for w in words(&row.label).into_iter().chain(words(&row.text)) {
                *tf.entry(w).or_default() += 1;
            }
            self.lens.push(tf.values().sum());
            for (w, n) in tf {
                self.postings.entry(w).or_default().push((i as u32, n));
            }
            self.under.entry((row.doc.clone(), topic_of(&row.label).to_string())).or_default().push(i);
            for name in topic_names(topic_of(&row.label)) {
                self.named.entry(name).or_default().push(i as u32);
            }
        }
        self.avg = self.lens.iter().map(|&n| n as f64).sum::<f64>() / self.lens.len().max(1) as f64;
    }

    fn idf(&self, word: &str) -> f64 {
        let n = self.rows.len() as f64;
        let df = self.postings.get(word).map_or(0, Vec::len) as f64;
        (1.0 + (n - df + 0.5) / (df + 0.5)).ln()
    }

    /// The ask's words worth searching: not everyday ones, not the subject's
    /// name; a plural as its singular when the library has that word.
    pub fn asked(&self, ask: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        words(ask).into_iter()
            .filter(|w| w.chars().count() > 2 && !common().contains(w.as_str()) && !self.names.contains(w))
            .map(|w| self.singular(w))
            .filter(|w| seen.insert(w.clone()))
            .collect()
    }

    fn singular(&self, word: String) -> String {
        match word.strip_suffix('s') {
            Some(one) if one.len() > 3 && !one.ends_with('s') && self.postings.contains_key(one) => one.to_string(),
            _ => word,
        }
    }

    /// The names the ask says: its words that are not everyday ones, each
    /// pair of those joined (with `_`, bare, and as a `c` class), and the
    /// pair with a space.
    fn said(&self, ask: &str) -> HashSet<String> {
        let all = words(ask);
        let plain = |w: &String| !common().contains(w.as_str());
        let mut out: HashSet<String> = all.iter().filter(|w| plain(w)).cloned().map(|w| self.singular(w)).collect();
        for pair in all.windows(2).filter(|p| plain(&p[0]) && plain(&p[1])) {
            out.insert(format!("{}_{}", pair[0], pair[1]));
            out.insert(format!("{} {}", pair[0], pair[1]));
            out.insert(format!("c{}{}", pair[0], pair[1]));
        }
        out
    }

    fn bm25(&self, asked: &[String]) -> HashMap<u32, f64> {
        let mut scores: HashMap<u32, f64> = HashMap::new();
        for w in asked {
            let idf = self.idf(w);
            for &(i, tf) in self.postings.get(w).into_iter().flatten() {
                let tf = tf as f64;
                let norm = tf + K1 * (1.0 - B + B * self.lens[i as usize] as f64 / self.avg);
                *scores.entry(i).or_default() += idf * tf * (K1 + 1.0) / norm;
            }
        }
        scores
    }

    /// Rows by score, best first: BM25, then the topic's words and name, then
    /// the document's weight.
    pub fn search(&self, ask: &str, k: usize) -> Vec<(usize, f64)> {
        let asked = self.asked(ask);
        let said = self.said(ask);
        let mut scores = self.bm25(&asked);
        for name in said.iter().filter(|n| n.chars().count() > 2) {
            for &i in self.named.get(name).into_iter().flatten() {
                scores.entry(i).or_default();
            }
        }
        let mut out: Vec<(usize, f64)> = scores.into_iter()
            .map(|(i, s)| (i as usize, self.pulled(i as usize, s, &asked, &said)))
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        out.truncate(k);
        out
    }

    fn pulled(&self, i: usize, score: f64, asked: &[String], said: &HashSet<String>) -> f64 {
        let row = &self.rows[i];
        let topic = topic_of(&row.label);
        // the whole heading: a tutorial's topic is "Creating Your First View",
        // its "Hello, World" is in the part after
        let in_topic: HashSet<String> = words(&row.label).into_iter().collect();
        let mut pull: f64 = asked.iter().filter(|w| in_topic.contains(*w)).map(|w| self.idf(w)).sum();
        if topic_names(topic).iter().any(|n| said.contains(n)) {
            pull += NAMED;
        }
        (score + pull) * self.weight.get(&row.doc).copied().unwrap_or(0.9)
    }

    /// The page ties to the ask: it holds two of its words (one, for a
    /// one-word ask), or its topic is one the ask names.
    fn ties(&self, i: usize, asked: &[String], said: &HashSet<String>) -> bool {
        let row = &self.rows[i];
        if topic_names(topic_of(&row.label)).iter().any(|n| said.contains(n)) {
            return true;
        }
        let page: HashSet<String> = words(&row.label).into_iter().chain(words(&row.text)).collect();
        asked.iter().filter(|w| page.contains(*w)).count() >= asked.len().clamp(1, 2)
    }

    /// The first section under (doc, topic) whose heading starts with `part`
    /// (`Syntax` finds `Syntax 1`).
    fn part(&self, key: &(String, String), part: &str) -> Option<usize> {
        let head = format!("{} › {part}", key.1);
        self.under.get(key)?.iter().copied().find(|&i| self.rows[i].label.starts_with(&head))
    }

    /// A topic with no Example (a tutorial): its section with code that holds
    /// the most of the ask's words, so the 1.5B sees the code the prose is about.
    fn coded(&self, key: &(String, String), asked: &[String]) -> Option<usize> {
        // the text's words: every section's heading repeats the topic's
        let held = |i: usize| {
            let page: HashSet<String> = words(&self.rows[i].text).into_iter().collect();
            asked.iter().filter(|w| page.contains(*w)).count()
        };
        self.under.get(key)?.iter().copied().filter(|&i| has_code(&self.rows[i].text))
            .max_by_key(|&i| (held(i), code_lines(&self.rows[i].text), std::cmp::Reverse(i)))
    }

    /// The best topics for the ask, at most TOPICS, the next only when it
    /// scores half the first: for each, its Purpose, Syntax and first
    /// Example, and the section found.
    pub fn pages(&self, ask: &str) -> Vec<&Row> {
        let (asked, said) = (self.asked(ask), self.said(ask));
        if asked.is_empty() && said.is_empty() {
            return vec![];
        }
        let mut topics: Vec<(String, String)> = vec![];
        let mut out: Vec<usize> = vec![];
        let mut best = 0.0;
        for (i, score) in self.search(ask, 40) {
            let row = &self.rows[i];
            let key = (row.doc.clone(), topic_of(&row.label).to_string());
            if topics.contains(&key) || !self.ties(i, &asked, &said) {
                continue;
            }
            if score < best / 2.0 {
                break;
            }
            best = f64::max(best, score);
            out.extend(["Purpose", "Syntax", "Example"].iter().filter_map(|p| self.part(&key, p)));
            out.push(i);
            if self.part(&key, "Example").is_none() && !has_code(&row.text) {
                out.extend(self.coded(&key, &asked));
            }
            topics.push(key);
            if topics.len() == TOPICS {
                break;
            }
        }
        let mut seen = HashSet::new();
        out.into_iter().filter(|i| seen.insert(*i)).map(|i| &self.rows[i]).collect()
    }
}

/// Lines a DataFlex program starts with; a section holding two such lines
/// shows code, not only prose about it.
const CODE_STARTS: &[&str] = &["Object ", "End_Object", "Procedure ", "End_Procedure", "Function ", "End_Function",
    "Class ", "End_Class", "Move ", "Set ", "Get ", "Send ", "Use ", "Showln "];

fn is_code(line: &str) -> bool {
    CODE_STARTS.iter().any(|c| line.starts_with(c)) && !line.trim_end().ends_with('.')
}

fn code_lines(text: &str) -> usize {
    text.lines().filter(|l| is_code(l)).count()
}

fn has_code(text: &str) -> bool {
    code_lines(text) >= 2
}

/// A section too long for its piece is shown from its code, when it has
/// some: a tutorial's prose would fill the piece before the code begins.
fn from_code(text: &str, chars: usize) -> &str {
    if text.chars().count() <= chars || !has_code(text) {
        return text;
    }
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if is_code(line) {
            return &text[at..];
        }
        at += line.len();
    }
    text
}

/// The ask is this library's: it names the subject (DataFlex, VDF) or a
/// topic by its own spelling (`Get_Registry_Root`, `cDbCJGrid`). Plain words
/// shared with the manual ("branch", "changes") are not enough: a git ask got
/// the registry pages and the 1.5B answered with only "```dataflex block".
fn on_subject(lib: &Library, ask: &str) -> bool {
    let named = |w: &str| {
        let shaped = w.contains('_') || w.chars().zip(w.chars().skip(1)).any(|(a, b)| a.is_lowercase() && b.is_uppercase());
        shaped && lib.named.contains_key(&w.to_lowercase())
    };
    words(&ask.to_lowercase()).iter().any(|w| lib.names.contains(w))
        || ask.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(named)
}

/// The ask names another language and not this library's subject.
fn elsewhere(lib: &Library, ask: &str) -> bool {
    let low = ask.to_lowercase();
    let said: HashSet<String> = words(&low).into_iter().collect();
    let other = OTHER.iter().any(|o| if o.chars().all(char::is_alphanumeric) { said.contains(*o) } else { low.contains(o) });
    other && !lib.names.iter().any(|n| said.contains(n))
}

fn clip(text: &str, chars: usize) -> String {
    let flat = text.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
    if flat.chars().count() <= chars {
        return flat;
    }
    let cut: String = flat.chars().take(chars).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head))
}

/// The manual's `{placeholder}` as `<placeholder>`: braces next to a tool
/// offered make the 1.5B write a JSON call instead of the code.
pub fn unbraced(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let inner = tail.find('}').map(|end| &tail[..end]).filter(|x| {
            x.len() <= 40 && x.starts_with(|c: char| c.is_alphabetic())
                && x.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.'))
        });
        match inner {
            Some(x) => { out.push_str(&format!("<{x}>")); rest = &tail[x.len() + 1..]; }
            None => { out.push('{'); rest = tail; }
        }
    }
    out.push_str(rest);
    out
}

/// The rows as his prompt shows them, in order, while BUDGET lasts.
fn shown(rows: &[&Row]) -> Vec<String> {
    let mut left = BUDGET;
    let mut out = vec![];
    for r in rows {
        if left < PIECE_MIN {
            break;
        }
        let piece = left.min(PIECE);
        let text = clip(&unbraced(from_code(&r.text, piece)), piece);
        left = left.saturating_sub(text.chars().count());
        out.push(format!("[{}: {}]\n{}", r.doc, r.label, text));
    }
    out
}

/// His prompt's line of pages for `ask`, or None: nothing near, or the ask is
/// not this library's.
pub fn note(lib: &Library, ask: &str) -> Option<String> {
    let ask: String = ask.chars().take(ASK_CHARS).collect();
    if elsewhere(lib, &ask) || !on_subject(lib, &ask) {
        return None;
    }
    let rows = lib.pages(&ask);
    if rows.is_empty() {
        return None;
    }
    let subject = match lib.names.first().map(String::as_str) {
        Some("dataflex") => "DataFlex",
        Some(n) => n,
        None => "this",
    };
    // No fence word here: the 1.5B copied "```dataflex block" as his answer.
    Some(format!(
        "From the {}, the pages nearest this ask:\n{}\nAnswer with {subject} code written like the code in these pages.",
        lib.title, shown(&rows).join("\n"),
    ))
}

/// The pages for the step's last user message, as a system message after the
/// conversation (the clock's line and the `last` line come after it). Nothing
/// when comfy-bot's study already gave pages.
pub fn add(lib: &Library, messages: &mut Vec<Value>) -> Option<String> {
    let studied = messages.iter().any(|m| m["role"] == "system" && m["content"].as_str().is_some_and(|c| c.contains(STUDIED)));
    let ask = messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str())?;
    let line = (!studied).then(|| note(lib, ask)).flatten()?;
    messages.push(json!({"role": "system", "content": line}));
    Some(line)
}

static LOADED: OnceLock<Option<Library>> = OnceLock::new();

/// Start reading `CODER_LIBRARY` in the background.
pub fn start() {
    let dir = std::env::var("CODER_LIBRARY").unwrap_or_default();
    if dir.trim().is_empty() {
        let _ = LOADED.set(None);
        return;
    }
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let lib = Library::load(Path::new(dir.trim()));
        match &lib {
            Some(l) => eprintln!("comfy-coder: library {} ({} sections) read in {:.1} s", l.title, l.rows.len(), started.elapsed().as_secs_f64()),
            None => eprintln!("comfy-coder: no library in {dir}"),
        }
        let _ = LOADED.set(lib);
    });
}

/// The library, once read; None before that or without one.
pub fn current() -> Option<&'static Library> {
    LOADED.get().and_then(Option::as_ref)
}

/// What /api/status says of it.
pub fn status() -> Value {
    match (LOADED.get(), current()) {
        (None, _) => json!({"state": "reading"}),
        (_, None) => json!({"state": "none"}),
        (_, Some(l)) => json!({"state": "read", "title": l.title, "sections": l.rows.len()}),
    }
}
