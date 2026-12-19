//! `POST /api/generate`: answers from the generate scenarios.

use std::io;

use crate::app::AppState;
use crate::clock::now;
use crate::http::{Request, Responder};
use crate::log;
use crate::scenarios::{Chunk, Scenario, ScenarioSet};
use crate::stream::{Piece, has_text, ndjson, scenario_pieces, supported_prompts, text_pieces};
use crate::wire::{self, ApiError};

const UNSUPPORTED_PROMPT: &str = "Sorry, only these prompts are supported for this endpoint:";
const NO_SCENARIOS: &str = "(no scenarios configured)";
const NO_FINAL_RESPONSE: &str = "This scenario does not have a final response configured yet.";

/// The request fields the mock reads. Others (`options`, `system`, ...) are
/// accepted and ignored; `null` counts as missing.
struct GenerateRequest {
    model: String,
    prompt: String,
    think: bool,
    stream: bool,
}

fn read(request: &Request) -> Result<GenerateRequest, ApiError> {
    let map = wire::json_body(request)?;
    Ok(GenerateRequest {
        model: wire::string_field(&map, "model")?,
        prompt: wire::string_field(&map, "prompt")?,
        think: wire::bool_field(&map, "think", false)?,
        stream: wire::bool_field(&map, "stream", true)?,
    })
}

/// One response object: every field always present, `null` when unused.
fn response_object(
    model: &str,
    response: Option<&str>,
    thinking: Option<&str>,
    done: bool,
) -> String {
    wire::object(&[
        ("model", wire::string(model)),
        ("created_at", wire::string(&now())),
        ("response", wire::optional(response)),
        ("thinking", wire::optional(thinking)),
        ("done", wire::boolean(done)),
        ("context", "null".to_string()),
        ("total_duration", "null".to_string()),
    ])
}

/// Handles `POST /api/generate`: NDJSON tokens by default, one object with
/// `"stream": false`.
pub fn generate(state: &AppState, request: &Request, responder: &mut Responder) -> io::Result<()> {
    let body = match read(request) {
        Ok(body) => body,
        Err(error) => return responder.json(error.status(), &error.body()),
    };
    if body.model.trim().is_empty() {
        let error = ApiError::BadRequest("model is required".to_string());
        return responder.json(error.status(), &error.body());
    }
    if body.prompt.trim().is_empty() {
        let error = ApiError::BadRequest("prompt is required".to_string());
        return responder.json(error.status(), &error.body());
    }
    let Some(model) = state.config.resolve_model(&body.model) else {
        let error = ApiError::ModelNotFound(body.model.clone());
        return responder.json(error.status(), &error.body());
    };
    let scenarios = &state.scenarios.generate;

    if !body.stream {
        let (response, thinking) = reply(scenarios, &body.prompt, body.think);
        let text = response_object(model, Some(&response), thinking.as_deref(), true);
        return responder.json(200, &text);
    }

    let scenario = scenarios.find(&body.prompt);
    let pieces = match scenario {
        Some(scenario) => scenario_pieces(scenario, body.think),
        None => text_pieces(&unsupported_prompt(scenarios)),
    };
    // The prompt is the client's text, so `info` only gets its length and the
    // scenario it matched; the text itself is `debug`.
    log::info(&format!(
        "[generate-stream] {:?} model={model} think={} tokens={} prompt_chars={}",
        scenario.map(|scenario| scenario.prompt.as_str()),
        body.think,
        pieces.len(),
        body.prompt.chars().count()
    ));
    if log::debug_enabled() {
        log::debug(&format!("[generate-stream] prompt={:?}", body.prompt));
    }
    let delay = state.config.token_delay;
    ndjson(
        responder,
        pieces,
        |_| delay,
        |piece| match piece {
            Piece::Response(text) => response_object(model, Some(text), None, false),
            Piece::Thinking(text) => response_object(model, None, Some(text), false),
        },
        || response_object(model, None, None, true),
    )
}

/// The whole answer to `prompt`: the last response chunk, plus every thinking
/// chunk joined together when `think` is on, as real Ollama does in
/// non-streamed replies.
fn reply(scenarios: &ScenarioSet<Scenario>, prompt: &str, think: bool) -> (String, Option<String>) {
    let Some(scenario) = scenarios.find(prompt) else {
        return (unsupported_prompt(scenarios), None);
    };
    let mut response = None;
    let mut thinking = String::new();
    for chunk in &scenario.chunks {
        match chunk {
            Chunk::Response(text) => {
                if has_text(text) {
                    response = Some(text.clone());
                }
            }
            Chunk::Thinking(text) => {
                if has_text(text) {
                    thinking.push_str(text);
                }
            }
        }
    }
    let response = match response {
        Some(response) => response,
        None => NO_FINAL_RESPONSE.to_string(),
    };
    let thinking = if think && !thinking.is_empty() {
        Some(thinking)
    } else {
        None
    };
    (response, thinking)
}

fn unsupported_prompt(scenarios: &ScenarioSet<Scenario>) -> String {
    supported_prompts(scenarios, UNSUPPORTED_PROMPT, NO_SCENARIOS)
}
