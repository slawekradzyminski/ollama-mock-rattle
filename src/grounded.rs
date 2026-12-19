//! Builds tool-chat answers from the tool messages of the current turn: the
//! products a `list_products` result returned and the product a
//! `get_product_snapshot` result described. Nothing outside those results is
//! named.

use std::collections::BTreeMap;

use crate::chat::IncomingMessage;
use crate::json::{self, Number, Value};
use crate::scenarios::GroundedAnswer;
use crate::stream::has_text;

pub const LIST_PRODUCTS: &str = "list_products";
pub const PRODUCT_SNAPSHOT: &str = "get_product_snapshot";
/// Argument placeholder for the id of the first product `list_products` returned.
pub const FIRST_LISTED_PRODUCT_ID: &str = "{{firstListedProductId}}";

/// The answer for `answer`'s scenario, built from the results in `turn`.
pub fn compose(answer: &GroundedAnswer, turn: &[IncomingMessage]) -> String {
    let mut sentences = Vec::new();
    if let Some(result) = latest_tool_result(turn, LIST_PRODUCTS) {
        sentences.push(describe_list(answer, &result));
    }
    if let Some(result) = latest_tool_result(turn, PRODUCT_SNAPSHOT) {
        sentences.push(describe_snapshot(&result));
    }
    if sentences.is_empty() {
        sentences.push(
            "No tool result was returned, so there is nothing from the catalog to report."
                .to_string(),
        );
    }
    if let Some(closing) = trimmed(answer.closing.as_deref()) {
        sentences.push(closing.to_string());
    }
    sentences.join(" ")
}

fn is_placeholder(value: &Value) -> bool {
    value.as_str() == Some(FIRST_LISTED_PRODUCT_ID)
}

/// `arguments` with every placeholder replaced by the id of the first product
/// the latest `list_products` result returned. `None` when a placeholder is
/// used but there is no such product.
pub fn resolve_arguments(
    arguments: &BTreeMap<String, Value>,
    turn: &[IncomingMessage],
) -> Option<BTreeMap<String, Value>> {
    if !arguments.values().any(is_placeholder) {
        return Some(arguments.clone());
    }
    let result = latest_tool_result(turn, LIST_PRODUCTS)?;
    // Only a whole-number id can be passed on; anything else counts as no product.
    let id = listed_products(&result).first()?.field("id").as_i64()?;
    let id = if id >= 0 {
        Value::Number(Number::Unsigned(id as u64))
    } else {
        Value::Number(Number::Signed(id))
    };
    let mut resolved = BTreeMap::new();
    for (key, value) in arguments {
        let value = if is_placeholder(value) {
            id.clone()
        } else {
            value.clone()
        };
        resolved.insert(key.clone(), value);
    }
    Some(resolved)
}

fn describe_list(answer: &GroundedAnswer, result: &Value) -> String {
    if let Some(error) = error_of(result) {
        return format!("The catalog lookup failed: {}.", strip_period(&error));
    }
    let mut matching = Vec::new();
    for product in listed_products(result) {
        if within_price(product, answer.max_price) {
            matching.push(product);
        }
    }
    if matching.is_empty() {
        return trimmed(answer.empty_answer.as_deref())
            .unwrap_or("The catalog returned no matching products.")
            .to_string();
    }
    let intro = trimmed(answer.list_intro.as_deref()).unwrap_or("The catalog returned:");
    let mut names = Vec::new();
    let mut unpriced = false;
    for product in &matching {
        names.push(describe_product(product));
        if !product.field("price").is_number() {
            unpriced = true;
        }
    }
    let caveat = match answer.max_price {
        Some(max_price) if unpriced => format!(
            " The catalog list has no prices, so I cannot confirm which of them cost under ${}.",
            display_float(max_price)
        ),
        _ => String::new(),
    };
    format!("{intro} {}.{caveat}", join_names(&names))
}

fn describe_snapshot(result: &Value) -> String {
    if let Some(error) = error_of(result) {
        return format!(
            "The product snapshot lookup failed: {}.",
            strip_period(&error)
        );
    }
    format!(
        "Snapshot for {}: priced at {} with {} unit(s) in stock.",
        text(result, "name"),
        price(result.field("price")),
        text(result, "stockQuantity")
    )
}

/// `list_products` returns ids and names only; price and stock are added when
/// a result carries them.
fn describe_product(product: &Value) -> String {
    let mut details = Vec::new();
    if product.field("price").is_number() {
        details.push(price(product.field("price")));
    }
    if let Value::Number(stock) = product.field("stockQuantity") {
        details.push(format!("{} in stock", number_text(*stock)));
    }
    let name = text(product, "name");
    if details.is_empty() {
        name
    } else {
        format!("{name} ({})", details.join(", "))
    }
}

/// The `products` array of a result, or nothing.
fn listed_products(result: &Value) -> &[Value] {
    match result.field("products").as_array() {
        Some(items) => items.as_slice(),
        None => &[],
    }
}

/// Without a price a product cannot be excluded; the answer then says the
/// prices are unconfirmed.
fn within_price(product: &Value, max_price: Option<f64>) -> bool {
    match (max_price, product.field("price").as_f64()) {
        (Some(max), Some(price)) => price <= max,
        _ => true,
    }
}

/// The newest result of `tool_name` in `turn`, parsed.
fn latest_tool_result(turn: &[IncomingMessage], tool_name: &str) -> Option<Value> {
    for message in turn.iter().rev() {
        if message.is_result_of(tool_name) {
            return Some(parse(message.content.as_deref()));
        }
    }
    None
}

fn error_object(message: &str) -> Value {
    Value::object(vec![("error", Value::str(message))])
}

/// A tool result as a JSON object; anything else becomes `{"error": ...}`,
/// which the answer then reports.
fn parse(content: Option<&str>) -> Value {
    let content = match content {
        Some(content) if has_text(content) => content,
        _ => return error_object("the tool returned no content"),
    };
    match json::parse(content) {
        Ok(object @ Value::Object(_)) => object,
        Ok(_) => error_object("the tool result is not a JSON object"),
        Err(_) => error_object("the tool result is not valid JSON"),
    }
}

fn error_of(result: &Value) -> Option<String> {
    let error = result.field("error");
    if error.is_null() {
        None
    } else {
        Some(value_text(error))
    }
}

/// `"A"`, `"A and B"`, `"A, B and C"`.
fn join_names(names: &[String]) -> String {
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// `$999.00`; a non-number is "an unknown price".
fn price(value: &Value) -> String {
    match value.as_f64() {
        Some(price) => format!("${}", two_decimals(price)),
        None => "an unknown price".to_string(),
    }
}

/// A field as text, or "unknown" when it is missing or `null`.
fn text(node: &Value, field: &str) -> String {
    match node.field(field) {
        Value::Null => "unknown".to_string(),
        value => value_text(value),
    }
}

/// Strings without their quotes; anything else as JSON.
fn value_text(value: &Value) -> String {
    match value.as_str() {
        Some(text) => text.to_string(),
        None => value.to_json(),
    }
}

/// A number as serde_json's `Display` writes it.
fn number_text(number: Number) -> String {
    match number {
        Number::Unsigned(n) => n.to_string(),
        Number::Signed(n) => n.to_string(),
        Number::Float(n) => json::float_text(n),
    }
}

/// `f64`'s `Display`: no trailing `.0`, so 1500.0 prints as `1500`.
fn display_float(n: f64) -> String {
    format!("{n}")
}

/// `{:.2}`: rounded half to even on the exact binary value, as Rust does.
fn two_decimals(n: f64) -> String {
    format!("{n:.2}")
}

fn strip_period(message: &str) -> &str {
    message.strip_suffix('.').unwrap_or(message)
}

fn trimmed(text: Option<&str>) -> Option<&str> {
    match text {
        Some(text) => {
            let text = text.trim();
            if text.is_empty() { None } else { Some(text) }
        }
        None => None,
    }
}
