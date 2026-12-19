//! `POST /api/chat`: answers from the dialog scenarios. Requests with tools
//! are handed to `tools.rs`.

use std::io;

use crate::app::AppState;
use crate::clock::now;
use crate::http::{Request, Responder};
use crate::log;
use crate::scenarios::{Chunk, Prompted, Scenario, ScenarioSet};
use crate::stream::{Piece, has_text, ndjson, scenario_pieces, supported_prompts, text_pieces};
use crate::tools::{self, ToolCall};
use crate::wire::{self, ApiError};

const UNSUPPORTED_PROMPT: &str = "Sorry, only these chat prompts are supported:";
const NO_SCENARIOS: &str = "(no chat prompts configured)";
/// How a non-streamed reply joins the text of several chunks.
const SECTION_BREAK: &str = "\n\n";

/// The request fields the mock reads. The model is optional (blank means the
/// default model) and so are the messages.
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<IncomingMessage>,
    /// Any tool definitions at all switch to the tool-calling flow.
    pub has_tools: bool,
    pub think: bool,
    pub stream: bool,
}

/// One message of the conversation so far. A `tool` message carries a tool
/// result and names the tool in `tool_name`.
pub struct IncomingMessage {
    pub role: Option<String>,
    pub content: Option<String>,
    pub tool_name: Option<String>,
}

impl IncomingMessage {
    /// Whether the message has `role`, ignoring case.
    pub fn has_role(&self, role: &str) -> bool {
        match &self.role {
            Some(actual) => actual.eq_ignore_ascii_case(role),
            None => false,
        }
    }

    /// Whether the message is a `tool` message with the result of `tool`.
    pub fn is_result_of(&self, tool: &str) -> bool {
        self.has_role("tool")
            && match &self.tool_name {
                Some(name) => name.eq_ignore_ascii_case(tool),
                None => false,
            }
    }
}

pub fn read(request: &Request) -> Result<ChatRequest, ApiError> {
    let map = wire::json_body(request)?;
    let mut messages = Vec::new();
    for item in wire::list_field(&map, "messages")? {
        let message = wire::object_of(item, "messages")?;
        messages.push(IncomingMessage {
            role: wire::optional_string_field(&message, "role")?,
            content: wire::optional_string_field(&message, "content")?,
            tool_name: wire::optional_string_field(&message, "tool_name")?,
        });
    }
    Ok(ChatRequest {
        model: wire::string_field(&map, "model")?,
        messages,
        has_tools: !wire::list_field(&map, "tools")?.is_empty(),
        think: wire::bool_field(&map, "think", false)?,
        stream: wire::bool_field(&map, "stream", true)?,
    })
}

/// The assistant's message, with every field Ollama sends.
pub fn message_object(
    content: Option<&str>,
    thinking: Option<&str>,
    tool_calls: &[ToolCall],
) -> String {
    let mut calls = Vec::new();
    for call in tool_calls {
        calls.push(call.to_json());
    }
    wire::object(&[
        ("role", wire::string("assistant")),
        ("content", wire::optional(content)),
        ("thinking", wire::optional(thinking)),
        ("tool_calls", wire::array(&calls)),
        ("tool_name", "null".to_string()),
    ])
}

/// One response object; `message` is JSON text, or `None` on the `done` line.
pub fn response_object(model: &str, message: Option<String>, done: bool) -> String {
    wire::object(&[
        ("model", wire::string(model)),
        ("created_at", wire::string(&now())),
        ("message", message.unwrap_or_else(|| "null".to_string())),
        ("done", wire::boolean(done)),
    ])
}

/// Handles `POST /api/chat`: NDJSON tokens by default, one object with
/// `"stream": false`.
pub fn chat(state: &AppState, request: &Request, responder: &mut Responder) -> io::Result<()> {
    let body = match read(request) {
        Ok(body) => body,
        Err(error) => return responder.json(error.status(), &error.body()),
    };
    if body.has_tools {
        return tools::answer(state, &body, responder);
    }
    let Some(model) = state.config.resolve_model(&body.model) else {
        let error = ApiError::ModelNotFound(body.model.clone());
        return responder.json(error.status(), &error.body());
    };
    let scenarios = &state.scenarios.dialog;
    let scenario = find_scenario(scenarios, &body.messages);

    if !body.stream {
        let message = match scenario {
            Some(scenario) => whole_reply(scenario, body.think),
            None => message_object(Some(&unsupported_prompt(scenarios)), None, &[]),
        };
        return responder.json(200, &response_object(model, Some(message), true));
    }

    let pieces = match scenario {
        Some(scenario) => scenario_pieces(scenario, body.think),
        None => text_pieces(&unsupported_prompt(scenarios)),
    };
    log::info(&format!(
        "[chat-stream] {:?} model={model} think={} tokens={}",
        scenario.map(|scenario| scenario.prompt.as_str()),
        body.think,
        pieces.len()
    ));
    let delay = state.config.token_delay;
    ndjson(
        responder,
        pieces,
        |_| delay,
        |piece| {
            let message = match piece {
                Piece::Response(text) => message_object(Some(text), None, &[]),
                Piece::Thinking(text) => message_object(None, Some(text), &[]),
            };
            response_object(model, Some(message), false)
        },
        || response_object(model, None, true),
    )
}

/// The scenario for the newest user message that has one, so a follow-up like
/// "And what else?" keeps answering the last known prompt.
pub fn find_scenario<'a, S: Prompted>(
    scenarios: &'a ScenarioSet<S>,
    messages: &[IncomingMessage],
) -> Option<&'a S> {
    for message in messages.iter().rev() {
        if !message.has_role("user") {
            continue;
        }
        if let Some(content) = &message.content {
            if has_text(content) {
                if let Some(scenario) = scenarios.find(content) {
                    return Some(scenario);
                }
            }
        }
    }
    None
}

/// A non-streamed reply: every response chunk, and every thinking chunk when
/// `think` is on, each joined with a blank line.
fn whole_reply(scenario: &Scenario, think: bool) -> String {
    let joined = |thinking: bool| -> Option<String> {
        let mut sections: Vec<&str> = Vec::new();
        for chunk in &scenario.chunks {
            let text = match chunk {
                Chunk::Thinking(text) if thinking => text.as_str(),
                Chunk::Response(text) if !thinking => text.as_str(),
                _ => continue,
            };
            if has_text(text) {
                sections.push(text);
            }
        }
        if sections.is_empty() {
            None
        } else {
            Some(sections.join(SECTION_BREAK))
        }
    };
    let content = joined(false);
    let thinking = if think { joined(true) } else { None };
    message_object(content.as_deref(), thinking.as_deref(), &[])
}

fn unsupported_prompt(scenarios: &ScenarioSet<Scenario>) -> String {
    supported_prompts(scenarios, UNSUPPORTED_PROMPT, NO_SCENARIOS)
}
