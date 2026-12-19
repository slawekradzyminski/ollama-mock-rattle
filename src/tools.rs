//! Tool calling: `POST /api/chat/tools`, `/api/chat` with `tools`, and
//! `GET /api/chat/tools/definitions`.
//!
//! A conversation runs in stages. The user's prompt starts the scenario's
//! `user` stage, which usually calls a tool. The client runs the tool and
//! sends its result back as a `tool` message, which starts the stage for that
//! tool: call the next tool, or answer from the results.

use std::collections::BTreeMap;
use std::io;

use crate::app::AppState;
use crate::chat::{self, ChatRequest, IncomingMessage, find_scenario, message_object, response_object};
use crate::grounded::{self, LIST_PRODUCTS, PRODUCT_SNAPSHOT};
use crate::http::{Request, Responder};
use crate::json::Value;
use crate::log;
use crate::random;
use crate::scenarios::{ScenarioSet, Stage, ToolScenario};
use crate::stream::{Piece, has_text, ndjson, supported_prompts, text_pieces};
use crate::wire::{self, ApiError};

const UNSUPPORTED_PROMPT: &str = "Sorry, only these chat tool prompts are supported:";
const NO_SCENARIOS: &str = "(no tool prompts configured)";
const NO_MATCHING_PRODUCTS: &str = "The catalog returned no matching products.";
const NO_STAGE_RESPONSE: &str = "(no response configured for this stage)";

/// A tool call in an assistant message.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: BTreeMap<String, Value>,
}

impl ToolCall {
    /// A call with a fresh id, `toolcall-<random UUID>`. The format is part of
    /// the contract: the AI Testers API course asserts `^toolcall-[0-9a-f-]+$`.
    fn new(name: String, arguments: BTreeMap<String, Value>) -> ToolCall {
        ToolCall {
            id: format!("toolcall-{}", random::uuid_v4()),
            name,
            arguments,
        }
    }

    pub fn to_json(&self) -> String {
        let function = wire::object(&[
            ("name", wire::string(&self.name)),
            ("arguments", Value::Object(self.arguments.clone()).to_json()),
        ]);
        wire::object(&[("id", wire::string(&self.id)), ("function", function)])
    }
}

/// One streamed item of a tool chat: a content token, or a whole tool call.
enum ToolPiece {
    Content(String),
    Call(ToolCall),
}

/// What to answer, decided before anything is sent.
#[derive(Debug)]
enum Reply {
    /// A stage of a scenario: text to say, a tool to call, or both.
    Stage {
        content: Option<String>,
        call: Option<(String, BTreeMap<String, Value>)>,
    },
    /// Plain text: no scenario matches, or this step is not configured.
    Text(String),
}

/// Handles `POST /api/chat/tools`.
pub fn chat_tools(state: &AppState, request: &Request, responder: &mut Responder) -> io::Result<()> {
    match chat::read(request) {
        Ok(body) => answer(state, &body, responder),
        Err(error) => responder.json(error.status(), &error.body()),
    }
}

/// Answers a tool chat, streamed or whole. `/api/chat` calls this too when the
/// request carries tools.
pub fn answer(state: &AppState, body: &ChatRequest, responder: &mut Responder) -> io::Result<()> {
    let Some(model) = state.config.resolve_model(&body.model) else {
        let error = ApiError::ModelNotFound(body.model.clone());
        return responder.json(error.status(), &error.body());
    };
    let reply = reply(&state.scenarios.tools, &body.messages);
    log::info(&format!("[chat-tools] model={model} reply={reply:?}"));

    if !body.stream {
        let message = match reply {
            Reply::Text(text) => message_object(Some(&text), None, &[]),
            Reply::Stage {
                call: Some((name, arguments)),
                ..
            } => message_object(None, None, &[ToolCall::new(name, arguments)]),
            Reply::Stage {
                content,
                call: None,
            } => {
                let content = match content {
                    Some(text) if has_text(&text) => text,
                    _ => NO_STAGE_RESPONSE.to_string(),
                };
                message_object(Some(&content), None, &[])
            }
        };
        return responder.json(200, &response_object(model, Some(message), true));
    }

    let mut items = Vec::new();
    let (content, call) = match reply {
        Reply::Text(text) => (Some(text), None),
        Reply::Stage { content, call } => (content, call),
    };
    if let Some(content) = content {
        if has_text(&content) {
            for piece in text_pieces(&content) {
                match piece {
                    Piece::Response(text) | Piece::Thinking(text) => {
                        items.push(ToolPiece::Content(text));
                    }
                }
            }
        }
    }
    if let Some((name, arguments)) = call {
        items.push(ToolPiece::Call(ToolCall::new(name, arguments)));
    }
    let token_delay = state.config.token_delay;
    let tool_call_delay = state.config.tool_call_delay;
    ndjson(
        responder,
        items,
        |item| match item {
            ToolPiece::Content(_) => token_delay,
            ToolPiece::Call(_) => tool_call_delay,
        },
        |item| {
            let message = match item {
                ToolPiece::Content(text) => message_object(Some(text), None, &[]),
                ToolPiece::Call(call) => message_object(None, None, std::slice::from_ref(call)),
            };
            response_object(model, Some(message), false)
        },
        || response_object(model, None, true),
    )
}

/// Picks the scenario, then the stage for the newest message, then plans it.
fn reply(scenarios: &ScenarioSet<ToolScenario>, messages: &[IncomingMessage]) -> Reply {
    let Some(scenario) = find_scenario(scenarios, messages) else {
        return Reply::Text(supported_prompts(scenarios, UNSUPPORTED_PROMPT, NO_SCENARIOS));
    };
    let Some(stage) = current_stage(scenario, messages) else {
        return Reply::Text(format!(
            "This step for prompt \"{}\" is not configured yet. Please restart the conversation.",
            scenario.prompt
        ));
    };
    plan(scenario, stage, current_turn(messages))
}

/// The stage for the newest message with a role: the `user` stage after a user
/// message, the stage for that tool after a tool result, nothing otherwise.
fn current_stage<'a>(scenario: &'a ToolScenario, messages: &[IncomingMessage]) -> Option<&'a Stage> {
    let mut latest = None;
    for message in messages.iter().rev() {
        if let Some(role) = &message.role {
            if has_text(role) {
                latest = Some(message);
                break;
            }
        }
    }
    let latest = latest?;
    if latest.has_role("tool") {
        match &latest.tool_name {
            Some(name) if has_text(name) => scenario.tool_stage(name),
            _ => None,
        }
    } else if latest.has_role("user") {
        scenario.user_stage()
    } else {
        None
    }
}

/// The messages after the newest user message: the tool results that answer
/// the current question.
fn current_turn(messages: &[IncomingMessage]) -> &[IncomingMessage] {
    let mut index = messages.len();
    while index > 0 {
        index -= 1;
        if messages[index].has_role("user") {
            return &messages[index + 1..];
        }
    }
    messages
}

/// What a stage says and which tool it calls. A call that needs a product from
/// an empty `list_products` result is skipped, and the scenario's grounded
/// answer is given instead.
fn plan(scenario: &ToolScenario, stage: &Stage, turn: &[IncomingMessage]) -> Reply {
    let content = || match &stage.grounded {
        Some(answer) => Some(grounded::compose(answer, turn)),
        None => stage.response.clone(),
    };
    let Some(template) = &stage.tool_call else {
        return Reply::Stage {
            content: content(),
            call: None,
        };
    };
    match grounded::resolve_arguments(&template.arguments, turn) {
        Some(arguments) => Reply::Stage {
            content: content(),
            call: Some((template.name.clone(), arguments)),
        },
        None => Reply::Stage {
            content: Some(grounded_answer(scenario, turn)),
            call: None,
        },
    }
}

/// The scenario's last grounded answer, composed from `turn`.
fn grounded_answer(scenario: &ToolScenario, turn: &[IncomingMessage]) -> String {
    for stage in scenario.stages.iter().rev() {
        if let Some(answer) = &stage.grounded {
            return grounded::compose(answer, turn);
        }
    }
    NO_MATCHING_PRODUCTS.to_string()
}

/// Handles `GET /api/chat/tools/definitions`.
pub fn definitions(responder: &mut Responder) -> io::Result<()> {
    responder.json(200, &tool_definitions())
}

/// The tools the backend implements, in Ollama's `tools` format.
pub fn tool_definitions() -> String {
    let property = |kind: &str, description: &str| {
        wire::object(&[
            ("type", wire::string(kind)),
            ("description", wire::string(description)),
        ])
    };
    let required = |name: &str| wire::object(&[("required", wire::array(&[wire::string(name)]))]);
    let definition = |name: &str, description: &str, properties: String, one_of: Vec<String>| {
        let parameters = wire::object(&[
            ("type", wire::string("object")),
            ("properties", properties),
            ("oneOf", wire::array(&one_of)),
        ]);
        let function = wire::object(&[
            ("name", wire::string(name)),
            ("description", wire::string(description)),
            ("parameters", parameters),
        ]);
        wire::object(&[("function", function)])
    };
    // Properties are in key order, as a BTreeMap writes them.
    let snapshot = definition(
        PRODUCT_SNAPSHOT,
        "Return a trusted snapshot for a product so the assistant can cite real pricing/stock.",
        wire::object(&[
            ("name", property("string", "Exact product name when the id is unknown.")),
            ("productId", property("integer", "Numeric product id shown in the catalog.")),
        ]),
        vec![required("productId"), required("name")],
    );
    let list = definition(
        LIST_PRODUCTS,
        "Return a lightweight catalog slice before calling get_product_snapshot for details.",
        wire::object(&[
            (
                "category",
                property("string", "Case-insensitive category filter, e.g., 'electronics'."),
            ),
            (
                "inStockOnly",
                property("boolean", "If true, only return products with stockQuantity > 0."),
            ),
            ("limit", property("integer", "Number of products to fetch (default 25).")),
            ("offset", property("integer", "Zero-based offset (default 0).")),
        ]),
        Vec::new(),
    );
    wire::array(&[snapshot, list])
}
