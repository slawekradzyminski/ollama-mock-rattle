//! What `/api/generate` and `/api/chat` share: turning a scenario into tokens
//! and streaming them as NDJSON.

use std::io;
use std::thread;
use std::time::Duration;

use crate::http::Responder;
use crate::log;
use crate::scenarios::{Chunk, Prompted, Scenario, ScenarioSet};
use crate::tokens::{printable, tokenize};

/// Content type of a streamed reply: one JSON object per line.
pub const NDJSON: &str = "application/x-ndjson";

/// One token of a streamed reply, before it becomes a JSON line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Thinking(String),
    Response(String),
}

/// Every token of `scenario`, in order: per chunk, its thinking tokens when
/// `think` is on, then its response tokens.
pub fn scenario_pieces(scenario: &Scenario, think: bool) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for chunk in &scenario.chunks {
        match chunk {
            Chunk::Thinking(text) => {
                if think && has_text(text) {
                    for token in tokenize(text) {
                        pieces.push(Piece::Thinking(token.to_string()));
                    }
                }
            }
            Chunk::Response(text) => {
                if has_text(text) {
                    for token in tokenize(text) {
                        pieces.push(Piece::Response(token.to_string()));
                    }
                }
            }
        }
    }
    pieces
}

/// `text` as response tokens, for answers that do not come from a scenario.
pub fn text_pieces(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for token in tokenize(text) {
        pieces.push(Piece::Response(token.to_string()));
    }
    pieces
}

/// `"<prefix>\n- first prompt\n- second prompt"`, or `"<prefix> <when_empty>"`.
pub fn supported_prompts<S: Prompted>(
    scenarios: &ScenarioSet<S>,
    prefix: &str,
    when_empty: &str,
) -> String {
    if scenarios.is_empty() {
        return format!("{prefix} {when_empty}");
    }
    let mut list = Vec::new();
    for prompt in scenarios.prompts() {
        list.push(format!("- {prompt}"));
    }
    format!("{prefix}\n{}", list.join("\n"))
}

/// Streams `items` as NDJSON: after `delay(item)`, each one as the line
/// `line(item)`, then the `done` line without delay. A client that hangs up
/// ends the stream at the next write.
pub fn ndjson<I>(
    responder: &mut Responder,
    items: Vec<I>,
    delay: impl Fn(&I) -> Duration,
    line: impl Fn(&I) -> String,
    done: impl FnOnce() -> String,
) -> io::Result<()> {
    let mut chunks = responder.stream(NDJSON)?;
    for item in &items {
        let wait = delay(item);
        if !wait.is_zero() {
            thread::sleep(wait);
        }
        let text = line(item);
        if log::debug_enabled() {
            log::debug(&format!("[stream] {}", printable(&text)));
        }
        let mut bytes = text.into_bytes();
        bytes.push(b'\n');
        chunks.send(&bytes)?;
    }
    // Built only now, so its `created_at` is when the stream ends.
    let done = done();
    if log::debug_enabled() {
        log::debug(&format!("[stream] {}", printable(&done)));
    }
    let mut bytes = done.into_bytes();
    bytes.push(b'\n');
    chunks.send(&bytes)?;
    chunks.finish()
}

/// `true` unless `text` is empty or only whitespace.
pub fn has_text(text: &str) -> bool {
    !text.trim().is_empty()
}
