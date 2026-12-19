//! Canned answers loaded from `scenarios/*.json` at startup.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;

use crate::json::{self, Value};

pub const GENERATE_FILE: &str = "generate-scenarios.json";
pub const DIALOG_FILE: &str = "chat-dialog-scenarios.json";
pub const TOOLS_FILE: &str = "chat-scenarios.json";

/// One piece of a canned answer: `{"thinking": "..."}` or `{"response": "..."}`.
#[derive(Debug, Clone, PartialEq)]
pub enum Chunk {
    Thinking(String),
    Response(String),
}

/// A prompt and the chunks the mock answers it with.
#[derive(Debug, Clone)]
pub struct Scenario {
    pub prompt: String,
    pub chunks: Vec<Chunk>,
}

/// What every kind of scenario has: a prompt to be found by, and its own rules
/// for what makes it valid.
pub trait Prompted {
    fn prompt(&self) -> &str;
    fn validate(&self) -> Result<(), String>;
}

impl Prompted for Scenario {
    fn prompt(&self) -> &str {
        &self.prompt
    }

    fn validate(&self) -> Result<(), String> {
        for chunk in &self.chunks {
            if let Chunk::Response(_) = chunk {
                return Ok(());
            }
        }
        Err("has no response chunk".to_string())
    }
}

/// What starts a stage of a tool scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    User,
    Tool,
}

/// A tool-calling conversation: what to do when the user asks, and after each
/// tool result.
#[derive(Debug, Clone)]
pub struct ToolScenario {
    pub name: String,
    pub prompt: String,
    pub stages: Vec<Stage>,
}

/// One step of a tool scenario: text to say, a tool to call, or both.
#[derive(Debug, Clone)]
pub struct Stage {
    pub trigger: Trigger,
    pub tool_name: Option<String>,
    /// Accepted in tool scenario files, but never streamed.
    pub thinking: Option<String>,
    pub response: Option<String>,
    pub grounded: Option<GroundedAnswer>,
    pub tool_call: Option<ToolCallTemplate>,
}

/// A final answer built from the tool results. See `grounded.rs`.
#[derive(Debug, Clone)]
pub struct GroundedAnswer {
    pub list_intro: Option<String>,
    pub empty_answer: Option<String>,
    pub max_price: Option<f64>,
    pub closing: Option<String>,
}

/// A tool call to issue. An argument value `{{firstListedProductId}}` is
/// replaced with the id of the first product a `list_products` result returned.
#[derive(Debug, Clone)]
pub struct ToolCallTemplate {
    pub name: String,
    pub arguments: BTreeMap<String, Value>,
}

impl ToolScenario {
    /// The stage that answers the user's prompt.
    pub fn user_stage(&self) -> Option<&Stage> {
        self.stages.iter().find(|stage| stage.trigger == Trigger::User)
    }

    /// The stage that follows a result of `tool_name`, ignoring case.
    pub fn tool_stage(&self, tool_name: &str) -> Option<&Stage> {
        let wanted = tool_name.to_lowercase();
        for stage in &self.stages {
            if stage.trigger != Trigger::Tool {
                continue;
            }
            if let Some(name) = &stage.tool_name {
                if name.trim().to_lowercase() == wanted {
                    return Some(stage);
                }
            }
        }
        None
    }
}

impl Prompted for ToolScenario {
    fn prompt(&self) -> &str {
        &self.prompt
    }

    fn validate(&self) -> Result<(), String> {
        if self.user_stage().is_none() {
            return Err("is invalid: it has no stage with trigger \"user\"".to_string());
        }
        for stage in &self.stages {
            if stage.trigger == Trigger::Tool && stage.tool_name.is_none() {
                return Err("is invalid: a stage with trigger \"tool\" has no toolName".to_string());
            }
            if stage.response.is_none() && stage.grounded.is_none() && stage.tool_call.is_none() {
                return Err(
                    "is invalid: a stage has no response, grounded answer or toolCall".to_string(),
                );
            }
        }
        Ok(())
    }
}

/// Building a scenario from its JSON object.
pub trait FromJson: Sized {
    fn from_json(value: &Value) -> Result<Self, String>;
}

// ------------------------------------------------- typed reading of JSON

/// The fields of an object, refusing any not in `allowed`
/// (serde's `deny_unknown_fields`).
fn fields<'a>(
    value: &'a Value,
    what: &str,
    allowed: &[&str],
) -> Result<&'a BTreeMap<String, Value>, String> {
    let Some(map) = value.as_object() else {
        return Err(format!("{what} must be an object"));
    };
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown field `{key}` in {what}, expected one of {allowed:?}"));
        }
    }
    Ok(map)
}

fn required_string(map: &BTreeMap<String, Value>, key: &str) -> Result<String, String> {
    match map.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(format!("`{key}` must be a string")),
        None => Err(format!("missing field `{key}`")),
    }
}

fn optional_string(map: &BTreeMap<String, Value>, key: &str) -> Result<Option<String>, String> {
    match map.get(key) {
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(Value::Null) | None => Ok(None),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

impl FromJson for Scenario {
    fn from_json(value: &Value) -> Result<Scenario, String> {
        let map = fields(value, "a scenario", &["prompt", "chunks"])?;
        let prompt = required_string(map, "prompt")?;
        let Some(Value::Array(items)) = map.get("chunks") else {
            return Err("missing field `chunks` (a list)".to_string());
        };
        let mut chunks = Vec::new();
        for item in items {
            let Some(chunk) = item.as_object() else {
                return Err("a chunk must be an object".to_string());
            };
            if chunk.len() != 1 {
                return Err("a chunk must have exactly one key".to_string());
            }
            for (key, text) in chunk {
                let Some(text) = text.as_str() else {
                    return Err(format!("chunk `{key}` must be a string"));
                };
                match key.as_str() {
                    "thinking" => chunks.push(Chunk::Thinking(text.to_string())),
                    "response" => chunks.push(Chunk::Response(text.to_string())),
                    other => {
                        return Err(format!(
                            "unknown variant `{other}`, expected `thinking` or `response`"
                        ));
                    }
                }
            }
        }
        Ok(Scenario { prompt, chunks })
    }
}

impl FromJson for ToolScenario {
    fn from_json(value: &Value) -> Result<ToolScenario, String> {
        let map = fields(value, "a tool scenario", &["name", "prompt", "stages"])?;
        let name = required_string(map, "name")?;
        let prompt = required_string(map, "prompt")?;
        let Some(Value::Array(items)) = map.get("stages") else {
            return Err("missing field `stages` (a list)".to_string());
        };
        let mut stages = Vec::new();
        for item in items {
            stages.push(stage(item)?);
        }
        Ok(ToolScenario {
            name,
            prompt,
            stages,
        })
    }
}

fn stage(value: &Value) -> Result<Stage, String> {
    let map = fields(
        value,
        "a stage",
        &["trigger", "toolName", "thinking", "response", "grounded", "toolCall"],
    )?;
    let trigger = match required_string(map, "trigger")?.as_str() {
        "user" => Trigger::User,
        "tool" => Trigger::Tool,
        other => {
            return Err(format!("unknown variant `{other}`, expected `user` or `tool`"));
        }
    };
    let grounded = match map.get("grounded") {
        None | Some(Value::Null) => None,
        Some(value) => Some(grounded(value)?),
    };
    let tool_call = match map.get("toolCall") {
        None | Some(Value::Null) => None,
        Some(value) => Some(tool_call(value)?),
    };
    Ok(Stage {
        trigger,
        tool_name: optional_string(map, "toolName")?,
        thinking: optional_string(map, "thinking")?,
        response: optional_string(map, "response")?,
        grounded,
        tool_call,
    })
}

fn grounded(value: &Value) -> Result<GroundedAnswer, String> {
    let map = fields(
        value,
        "a grounded answer",
        &["listIntro", "emptyAnswer", "maxPrice", "closing"],
    )?;
    let max_price = match map.get("maxPrice") {
        None | Some(Value::Null) => None,
        Some(Value::Number(number)) => Some(number.as_f64()),
        Some(_) => return Err("`maxPrice` must be a number".to_string()),
    };
    Ok(GroundedAnswer {
        list_intro: optional_string(map, "listIntro")?,
        empty_answer: optional_string(map, "emptyAnswer")?,
        max_price,
        closing: optional_string(map, "closing")?,
    })
}

fn tool_call(value: &Value) -> Result<ToolCallTemplate, String> {
    let map = fields(value, "a toolCall", &["name", "arguments"])?;
    let arguments = match map.get("arguments") {
        None => BTreeMap::new(),
        Some(Value::Object(arguments)) => arguments.clone(),
        Some(_) => return Err("`arguments` must be an object".to_string()),
    };
    Ok(ToolCallTemplate {
        name: required_string(map, "name")?,
        arguments,
    })
}

// ------------------------------------------------------------- the sets

/// The scenarios of one file, looked up by prompt.
#[derive(Debug)]
pub struct ScenarioSet<S> {
    /// In file order, for the "only these prompts are supported" message.
    scenarios: Vec<S>,
    /// Normalized prompt to index in `scenarios`.
    index: HashMap<String, usize>,
}

impl<S: Prompted + FromJson> ScenarioSet<S> {
    /// Builds a set, rejecting duplicate prompts and invalid scenarios.
    pub fn new(path: &str, scenarios: Vec<S>) -> Result<ScenarioSet<S>, ScenarioError> {
        let mut index = HashMap::new();
        let mut position = 0;
        for scenario in &scenarios {
            if let Err(reason) = scenario.validate() {
                return Err(ScenarioError::Invalid {
                    path: path.to_string(),
                    prompt: scenario.prompt().to_string(),
                    reason,
                });
            }
            let key = normalize(scenario.prompt());
            if index.contains_key(&key) {
                return Err(ScenarioError::DuplicatePrompt {
                    path: path.to_string(),
                    prompt: scenario.prompt().to_string(),
                });
            }
            index.insert(key, position);
            position += 1;
        }
        Ok(ScenarioSet { scenarios, index })
    }

    /// Parses the JSON text of a scenario file: `{"scenarios": [...]}`.
    pub fn from_text(path: &str, text: &str) -> Result<ScenarioSet<S>, ScenarioError> {
        let parse_error = |message: String| ScenarioError::Parse {
            path: path.to_string(),
            message,
        };
        let value = match json::parse(text) {
            Ok(value) => value,
            Err(error) => return Err(parse_error(error.to_string())),
        };
        let file = match fields(&value, "a scenario file", &["scenarios"]) {
            Ok(file) => file,
            Err(message) => return Err(parse_error(message)),
        };
        let Some(Value::Array(items)) = file.get("scenarios") else {
            return Err(parse_error("missing field `scenarios` (a list)".to_string()));
        };
        let mut scenarios = Vec::new();
        for item in items {
            match S::from_json(item) {
                Ok(scenario) => scenarios.push(scenario),
                Err(message) => return Err(parse_error(message)),
            }
        }
        ScenarioSet::new(path, scenarios)
    }

    /// Reads and parses a scenario file.
    pub fn load(path: &str) -> Result<ScenarioSet<S>, ScenarioError> {
        match fs::read_to_string(path) {
            Ok(text) => ScenarioSet::from_text(path, &text),
            Err(error) => Err(ScenarioError::Read {
                path: path.to_string(),
                message: error.to_string(),
            }),
        }
    }
}

impl<S: Prompted> ScenarioSet<S> {
    /// Finds the scenario for `prompt`, ignoring case and surrounding whitespace.
    pub fn find(&self, prompt: &str) -> Option<&S> {
        match self.index.get(&normalize(prompt)) {
            Some(&position) => self.scenarios.get(position),
            None => None,
        }
    }

    /// The supported prompts, as written in the file and in file order.
    pub fn prompts(&self) -> Vec<&str> {
        let mut prompts = Vec::new();
        for scenario in &self.scenarios {
            prompts.push(scenario.prompt());
        }
        prompts
    }

    pub fn len(&self) -> usize {
        self.scenarios.len()
    }

    pub fn is_empty(&self) -> bool {
        self.scenarios.is_empty()
    }
}

/// Every scenario the server knows.
#[derive(Debug)]
pub struct Scenarios {
    /// For `/api/generate`.
    pub generate: ScenarioSet<Scenario>,
    /// For `/api/chat` without tools.
    pub dialog: ScenarioSet<Scenario>,
    /// For `/api/chat/tools` and `/api/chat` with tools.
    pub tools: ScenarioSet<ToolScenario>,
}

impl Scenarios {
    /// Loads every scenario file from `dir`. A missing file is an error, so a
    /// typo in the directory fails at startup instead of serving nothing.
    pub fn load(dir: &str) -> Result<Scenarios, ScenarioError> {
        let path = |file: &str| {
            if dir.ends_with('/') {
                format!("{dir}{file}")
            } else {
                format!("{dir}/{file}")
            }
        };
        Ok(Scenarios {
            generate: ScenarioSet::load(&path(GENERATE_FILE))?,
            dialog: ScenarioSet::load(&path(DIALOG_FILE))?,
            tools: ScenarioSet::load(&path(TOOLS_FILE))?,
        })
    }
}

/// Prompts match ignoring case and surrounding whitespace.
fn normalize(prompt: &str) -> String {
    prompt.trim().to_lowercase()
}

/// Why the scenarios could not be loaded.
#[derive(Debug)]
pub enum ScenarioError {
    Read { path: String, message: String },
    Parse { path: String, message: String },
    DuplicatePrompt { path: String, prompt: String },
    Invalid { path: String, prompt: String, reason: String },
}

impl fmt::Display for ScenarioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScenarioError::Read { path, message } => write!(f, "cannot read {path}: {message}"),
            ScenarioError::Parse { path, message } => {
                write!(f, "{path} is not a valid scenario file: {message}")
            }
            ScenarioError::DuplicatePrompt { path, prompt } => {
                write!(f, "{path} has the prompt {prompt:?} more than once")
            }
            ScenarioError::Invalid {
                path,
                prompt,
                reason,
            } => write!(f, "{path}: the scenario for {prompt:?} {reason}"),
        }
    }
}
