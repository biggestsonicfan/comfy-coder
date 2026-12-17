//! Coder: the coding chatbot of comfy-bot, as a server of its own.
//!
//! comfy-bot (the host) calls `POST /v1/step`. A step is one round with a
//! model: the server asks it and returns its words and the tool calls it
//! made. Nothing here runs a command, reads a file of the host's or holds a
//! login to it: git, the terminal, the approvals and the lookups (match
//! times, schedules) are the host's, done with the calls a step returns.
//!
//! The model is asked at the endpoint the step names, or `OLLAMA_URL`, or
//! `http://localhost:11434` (the Ollama on the same machine);
//! `CODER_ENDPOINT` set pins it, whatever the step names. An endpoint ending
//! in `/v1` is spoken to in OpenAI's dialect (openai.rs). Every step is told
//! the time, may read the clock (`now`, the one tool Coder answers himself),
//! and ends with a ⏱ line saying how long it took (clock.rs). With
//! `CODER_LIBRARY` set, the pages of a help set nearest the ask go in first
//! (library.rs).

mod chat;
mod clock;
mod http;
pub mod library;
mod loose;
mod openai;
mod pages;
mod persona;

pub use chat::{OLLAMA_DEFAULT, Step, StepRequest, complete, endpoint_or};
pub use clock::{Spent, civil, footer, tool as now_tool};
pub use http::{ROUTES, pinned, serve};
pub use library::{Library, note as library_note};
pub use loose::calls_in_text;

#[cfg(test)]
mod tests;
