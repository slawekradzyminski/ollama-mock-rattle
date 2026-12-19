//! What the endpoints share on the wire: JSON objects with fields in a fixed
//! order (serde writes struct fields in declaration order), the error body,
//! and reading a JSON request the way axum's `Json` extractor does.

use std::collections::BTreeMap;

use crate::http::Request;
use crate::json::{self, Value};

/// A JSON object whose fields are written in the given order. Each value is
/// already JSON text.
pub fn object(fields: &[(&str, String)]) -> String {
    let mut out = String::from("{");
    let mut first = true;
    for (key, value) in fields {
        if !first {
            out.push(',');
        }
        first = false;
        json::write_string(key, &mut out);
        out.push(':');
        out.push_str(value);
    }
    out.push('}');
    out
}

/// A JSON string literal.
pub fn string(text: &str) -> String {
    let mut out = String::new();
    json::write_string(text, &mut out);
    out
}

/// A string, or `null`.
pub fn optional(text: Option<&str>) -> String {
    match text {
        Some(text) => string(text),
        None => "null".to_string(),
    }
}

pub fn boolean(value: bool) -> String {
    if value { "true" } else { "false" }.to_string()
}

/// A JSON array of values that are already JSON text.
pub fn array(items: &[String]) -> String {
    let mut out = String::from("[");
    let mut first = true;
    for item in items {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(item);
    }
    out.push(']');
    out
}

/// An error handlers return, answered with `{"error": "..."}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// 400: the body is not valid JSON, has wrong types or misses a field.
    BadRequest(String),
    /// 404: the requested model is not one the mock serves.
    ModelNotFound(String),
    /// 413: the body is larger than the limit.
    PayloadTooLarge(String),
    /// 415: the request has no `Content-Type: application/json`.
    UnsupportedMediaType(String),
}

impl ApiError {
    pub fn status(&self) -> u16 {
        match self {
            ApiError::BadRequest(_) => 400,
            ApiError::ModelNotFound(_) => 404,
            ApiError::PayloadTooLarge(_) => 413,
            ApiError::UnsupportedMediaType(_) => 415,
        }
    }

    pub fn message(&self) -> String {
        match self {
            ApiError::BadRequest(message)
            | ApiError::PayloadTooLarge(message)
            | ApiError::UnsupportedMediaType(message) => message.clone(),
            ApiError::ModelNotFound(model) => format!("model '{model}' not found"),
        }
    }

    pub fn body(&self) -> String {
        error_body(&self.message())
    }
}

pub fn error_body(message: &str) -> String {
    object(&[("error", string(message))])
}

/// `application/json`, with or without parameters, or any `application/*+json`.
fn is_json(content_type: &str) -> bool {
    let essence = match content_type.split_once(';') {
        Some((essence, _)) => essence,
        None => content_type,
    };
    let essence = essence.trim().to_ascii_lowercase();
    essence == "application/json"
        || (essence.starts_with("application/") && essence.ends_with("+json"))
}

/// The request body as a JSON object, checked in axum's order: content type
/// (415), size (413), syntax (400), shape (400; axum says 422, Ollama 400).
pub fn json_body(request: &Request) -> Result<BTreeMap<String, Value>, ApiError> {
    if !request.header("content-type").is_some_and(is_json) {
        return Err(ApiError::UnsupportedMediaType(
            "Expected request with `Content-Type: application/json`".to_string(),
        ));
    }
    if request.body_too_large {
        return Err(ApiError::PayloadTooLarge(
            "Failed to buffer the request body: length limit exceeded".to_string(),
        ));
    }
    let Ok(text) = std::str::from_utf8(&request.body) else {
        return Err(ApiError::BadRequest(
            "Failed to parse the request body as JSON: invalid unicode code point".to_string(),
        ));
    };
    let value = match json::parse(text) {
        Ok(value) => value,
        Err(error) => {
            return Err(ApiError::BadRequest(format!(
                "Failed to parse the request body as JSON: {error}"
            )));
        }
    };
    match value {
        Value::Object(map) => Ok(map),
        other => Err(shape_error(format!(
            "invalid type: {}, expected a JSON object",
            kind(&other)
        ))),
    }
}

pub fn shape_error(detail: String) -> ApiError {
    ApiError::BadRequest(format!(
        "Failed to deserialize the JSON body into the target type: {detail}"
    ))
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "sequence",
        Value::Object(_) => "map",
    }
}

/// A string field; missing and `null` give `""`.
pub fn string_field(map: &BTreeMap<String, Value>, key: &str) -> Result<String, ApiError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(other) => Err(shape_error(format!(
            "{key}: invalid type: {}, expected a string",
            kind(other)
        ))),
    }
}

/// An optional string field; missing and `null` give `None`.
pub fn optional_string_field(
    map: &BTreeMap<String, Value>,
    key: &str,
) -> Result<Option<String>, ApiError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(other) => Err(shape_error(format!(
            "{key}: invalid type: {}, expected a string",
            kind(other)
        ))),
    }
}

/// A boolean field; missing and `null` give `default`.
pub fn bool_field(
    map: &BTreeMap<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, ApiError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(other) => Err(shape_error(format!(
            "{key}: invalid type: {}, expected a boolean",
            kind(other)
        ))),
    }
}

/// A list field; missing and `null` give an empty list.
pub fn list_field<'a>(
    map: &'a BTreeMap<String, Value>,
    key: &str,
) -> Result<&'a [Value], ApiError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) => Ok(items.as_slice()),
        Some(other) => Err(shape_error(format!(
            "{key}: invalid type: {}, expected a sequence",
            kind(other)
        ))),
    }
}

pub fn object_of(value: &Value, what: &str) -> Result<BTreeMap<String, Value>, ApiError> {
    match value {
        Value::Object(map) => Ok(map.clone()),
        other => Err(shape_error(format!(
            "{what}: invalid type: {}, expected a JSON object",
            kind(other)
        ))),
    }
}
