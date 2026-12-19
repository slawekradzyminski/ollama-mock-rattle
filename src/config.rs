//! Configuration read from environment variables (`PORT` and `OLLAMA_MOCK_*`).

use std::env;
use std::fmt;
use std::time::Duration;

use crate::duration::{ParseDurationError, parse_duration};
use crate::models;

pub const VERSION: &str = "1.0.0";
pub const DEFAULT_PORT: u16 = 11434;
pub const DEFAULT_MODEL: &str = "qwen3.5:2b";
pub const DEFAULT_SCENARIOS_DIR: &str = "scenarios";

/// Settings shared by every handler.
#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub version: String,
    pub default_model: String,
    /// Models accepted besides `default_model`; any other model gets a 404.
    pub models: Vec<String>,
    pub token_delay: Duration,
    pub tool_call_delay: Duration,
    pub scenarios_dir: String,
}

impl Config {
    /// The same defaults the server uses when no environment variable is set.
    pub fn defaults() -> Config {
        let mut extra = Vec::new();
        for model in models::DEFAULT_EXTRA_MODELS {
            extra.push(model.to_string());
        }
        Config {
            port: DEFAULT_PORT,
            version: VERSION.to_string(),
            default_model: DEFAULT_MODEL.to_string(),
            models: extra,
            token_delay: Duration::from_millis(50),
            tool_call_delay: Duration::from_secs(1),
            scenarios_dir: DEFAULT_SCENARIOS_DIR.to_string(),
        }
    }

    /// The model a reply is attributed to, or `None` when it is unknown.
    pub fn resolve_model<'a>(&'a self, requested: &'a str) -> Option<&'a str> {
        models::resolve(&self.default_model, &self.models, requested)
    }

    /// Reads the configuration from the process environment. Empty or
    /// whitespace-only values count as unset; a value that is set but invalid
    /// is an error instead of a silent fallback.
    pub fn from_env() -> Result<Config, ConfigError> {
        let mut config = Config::defaults();
        if let Some(value) = var("PORT") {
            match value.trim().parse::<u16>() {
                Ok(port) => config.port = port,
                Err(_) => return Err(ConfigError::InvalidPort { value }),
            }
        }
        if let Some(value) = var("OLLAMA_MOCK_VERSION") {
            config.version = value;
        }
        if let Some(value) = var("OLLAMA_MOCK_MODEL") {
            config.default_model = value;
        }
        if let Some(list) = var("OLLAMA_MOCK_MODELS") {
            let mut extra = Vec::new();
            for model in list.split(',') {
                let model = model.trim();
                if !model.is_empty() {
                    extra.push(model.to_string());
                }
            }
            config.models = extra;
        }
        config.token_delay = duration("OLLAMA_MOCK_TOKEN_DELAY", config.token_delay)?;
        config.tool_call_delay = duration("OLLAMA_MOCK_TOOL_DELAY", config.tool_call_delay)?;
        if let Some(value) = var("OLLAMA_MOCK_SCENARIOS_DIR") {
            config.scenarios_dir = value;
        }
        Ok(config)
    }
}

fn var(name: &str) -> Option<String> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    }
}

fn duration(variable: &'static str, default: Duration) -> Result<Duration, ConfigError> {
    match var(variable) {
        Some(value) => match parse_duration(&value) {
            Ok(parsed) => Ok(parsed),
            Err(source) => Err(ConfigError::InvalidDuration {
                variable,
                value,
                source,
            }),
        },
        None => Ok(default),
    }
}

/// A configuration value that is set but invalid.
#[derive(Debug, Clone)]
pub enum ConfigError {
    InvalidPort {
        value: String,
    },
    InvalidDuration {
        variable: &'static str,
        value: String,
        source: ParseDurationError,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::InvalidPort { value } => {
                write!(f, "PORT={value:?} is not a port number (0-65535)")
            }
            ConfigError::InvalidDuration {
                variable,
                value,
                source,
            } => write!(f, "{variable}={value:?} is not a duration: {source}"),
        }
    }
}
