//! Routing: which handler answers which method and path.

use std::io;

use crate::config::Config;
use crate::http::{Request, Responder};
use crate::scenarios::Scenarios;
use crate::wire;
use crate::{chat, generate, tools};

/// Everything the handlers share. It is read-only after startup.
pub struct AppState {
    pub config: Config,
    pub scenarios: Scenarios,
}

/// Answers one request. Unknown paths get an empty 404 and a known path with
/// the wrong method an empty 405 with `allow`, as axum answers them. `HEAD`
/// is served wherever `GET` is.
pub fn handle(state: &AppState, request: &Request, responder: &mut Responder) -> io::Result<()> {
    let method = request.method.as_str();
    let is_get = method == "GET" || method == "HEAD";
    match request.path.as_str() {
        "/api/version" if is_get => version(state, responder),
        "/api/chat/tools/definitions" if is_get => tools::definitions(responder),
        "/api/generate" if method == "POST" => generate::generate(state, request, responder),
        "/api/chat" if method == "POST" => chat::chat(state, request, responder),
        "/api/chat/tools" if method == "POST" => tools::chat_tools(state, request, responder),
        "/api/version" | "/api/chat/tools/definitions" => {
            responder.send(405, None, &[("allow", "GET,HEAD".to_string())], b"")
        }
        "/api/generate" | "/api/chat" | "/api/chat/tools" => {
            responder.send(405, None, &[("allow", "POST".to_string())], b"")
        }
        _ => responder.send(404, None, &[], b""),
    }
}

/// `GET /api/version`: version, default model and server time.
fn version(state: &AppState, responder: &mut Responder) -> io::Result<()> {
    let body = wire::object(&[
        ("version", wire::string(&state.config.version)),
        ("mockModel", wire::string(&state.config.default_model)),
        ("timestamp", wire::string(&crate::clock::now())),
    ]);
    responder.json(200, &body)
}
