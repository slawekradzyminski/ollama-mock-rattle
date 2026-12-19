//! A small JSON library: a `Value` tree, a strict parser (RFC 8259) and a
//! compact writer whose output matches `serde_json::to_string`.
//!
//! Objects keep their keys sorted, as `serde_json::Map` does without its
//! `preserve_order` feature, so responses come out byte for byte the same as
//! the Rust service's.

use std::collections::BTreeMap;
use std::fmt;

/// A JSON number. Whole numbers stay exact; anything with a fraction or an
/// exponent, or out of the 64-bit ranges, is a float.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    Unsigned(u64),
    Signed(i64),
    Float(f64),
}

impl Number {
    pub fn as_f64(self) -> f64 {
        match self {
            Number::Unsigned(n) => n as f64,
            Number::Signed(n) => n as f64,
            Number::Float(n) => n,
        }
    }

    pub fn as_i64(self) -> Option<i64> {
        match self {
            Number::Unsigned(n) => i64::try_from(n).ok(),
            Number::Signed(n) => Some(n),
            Number::Float(_) => None,
        }
    }
}

/// A JSON value. `Object` is a `BTreeMap`, so keys come out in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

/// What `value.get(...)` returns for a missing key: a shared `null`.
static NULL: Value = Value::Null;

impl Value {
    pub fn str(text: &str) -> Value {
        Value::String(text.to_string())
    }

    pub fn object(fields: Vec<(&str, Value)>) -> Value {
        let mut map = BTreeMap::new();
        for (key, value) in fields {
            map.insert(key.to_string(), value);
        }
        Value::Object(map)
    }

    pub fn opt_str(text: Option<&str>) -> Value {
        match text {
            Some(text) => Value::str(text),
            None => Value::Null,
        }
    }

    /// The field `key` of an object, or `null` for a missing key or a non-object,
    /// like `serde_json`'s `value["key"]`.
    pub fn field(&self, key: &str) -> &Value {
        match self {
            Value::Object(map) => match map.get(key) {
                Some(value) => value,
                None => &NULL,
            },
            _ => &NULL,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn is_number(&self) -> bool {
        matches!(self, Value::Number(_))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(text) => Some(text.as_str()),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(number) => Some(number.as_f64()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Number(number) => number.as_i64(),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&Vec<Value>> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::Object(map) => Some(map),
            _ => None,
        }
    }

    /// Compact JSON text, as `serde_json::to_string` writes it.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_value(self, &mut out);
        out
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_json())
    }
}

// ---------------------------------------------------------------- writing

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => write_number(*number, out),
        Value::String(text) => write_string(text, out),
        Value::Array(items) => {
            out.push('[');
            let mut first = true;
            for item in items {
                if !first {
                    out.push(',');
                }
                first = false;
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut first = true;
            for (key, item) in map {
                if !first {
                    out.push(',');
                }
                first = false;
                write_string(key, out);
                out.push(':');
                write_value(item, out);
            }
            out.push('}');
        }
    }
}

fn write_number(number: Number, out: &mut String) {
    match number {
        Number::Unsigned(n) => out.push_str(&n.to_string()),
        Number::Signed(n) => out.push_str(&n.to_string()),
        Number::Float(n) => {
            if !n.is_finite() {
                // serde_json writes non-finite floats as null.
                out.push_str("null");
            } else {
                out.push_str(&float_text(n));
            }
        }
    }
}

/// A float as serde_json writes it: the shortest text that reads back to the
/// same value, always with a `.0` or an exponent so it stays a float.
pub fn float_text(n: f64) -> String {
    let text = format!("{n:?}");
    if text.contains('.') || text.contains('e') || text.contains("inf") || text.contains("NaN") {
        text
    } else {
        format!("{text}.0")
    }
}

/// A JSON string literal. Like serde_json: `"` and `\` are escaped, control
/// characters use the short escapes or `\u00XX`, everything else is written
/// as UTF-8, `/` included.
pub fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => {
                out.push_str("\\u00");
                out.push(hex_digit((ch as u32) >> 4));
                out.push(hex_digit((ch as u32) & 0xf));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn hex_digit(n: u32) -> char {
    let n = (n & 0xf) as u8;
    if n < 10 {
        (b'0' + n) as char
    } else {
        (b'a' + n - 10) as char
    }
}

// ---------------------------------------------------------------- parsing

/// Why a text is not JSON, with the 1-based line and column, like serde_json.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at line {} column {}", self.message, self.line, self.column)
    }
}

/// Nesting deeper than this is refused, as serde_json refuses past 128,
/// so a hostile body cannot overflow the stack.
const MAX_DEPTH: usize = 128;

/// Parses a whole JSON text; trailing characters other than whitespace fail.
pub fn parse(text: &str) -> Result<Value, ParseError> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        position: 0,
        depth: 0,
    };
    parser.skip_whitespace();
    let value = parser.value()?;
    parser.skip_whitespace();
    if parser.position < parser.bytes.len() {
        return Err(parser.error("trailing characters"));
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    position: usize,
    depth: usize,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> ParseError {
        let end = self.position.min(self.bytes.len());
        let mut line = 1;
        let mut column = 0;
        for &byte in &self.bytes[..end] {
            if byte == b'\n' {
                line += 1;
                column = 0;
            } else {
                column += 1;
            }
        }
        ParseError {
            message: message.to_string(),
            line,
            column: column + 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn skip_whitespace(&mut self) {
        while let Some(byte) = self.peek() {
            if byte == b' ' || byte == b'\n' || byte == b'\r' || byte == b'\t' {
                self.position += 1;
            } else {
                break;
            }
        }
    }

    fn expect_word(&mut self, word: &str, value: Value) -> Result<Value, ParseError> {
        let end = self.position + word.len();
        if end <= self.bytes.len() && &self.bytes[self.position..end] == word.as_bytes() {
            self.position = end;
            Ok(value)
        } else {
            Err(self.error("expected value"))
        }
    }

    fn value(&mut self) -> Result<Value, ParseError> {
        match self.peek() {
            None => Err(self.error("EOF while parsing a value")),
            Some(b'n') => self.expect_word("null", Value::Null),
            Some(b't') => self.expect_word("true", Value::Bool(true)),
            Some(b'f') => self.expect_word("false", Value::Bool(false)),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b'[') => self.array(),
            Some(b'{') => self.object(),
            Some(byte) if byte == b'-' || byte.is_ascii_digit() => self.number(),
            Some(_) => Err(self.error("expected value")),
        }
    }

    fn enter(&mut self) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(self.error("recursion limit exceeded"))
        } else {
            Ok(())
        }
    }

    fn array(&mut self) -> Result<Value, ParseError> {
        self.enter()?;
        self.position += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b']') {
            self.position += 1;
            self.depth -= 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.skip_whitespace();
            items.push(self.value()?);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b']') => {
                    self.position += 1;
                    break;
                }
                None => return Err(self.error("EOF while parsing a list")),
                Some(_) => return Err(self.error("expected `,` or `]`")),
            }
        }
        self.depth -= 1;
        Ok(Value::Array(items))
    }

    fn object(&mut self) -> Result<Value, ParseError> {
        self.enter()?;
        self.position += 1;
        let mut map = BTreeMap::new();
        self.skip_whitespace();
        if self.peek() == Some(b'}') {
            self.position += 1;
            self.depth -= 1;
            return Ok(Value::Object(map));
        }
        loop {
            self.skip_whitespace();
            match self.peek() {
                Some(b'"') => {}
                None => return Err(self.error("EOF while parsing an object")),
                Some(_) => return Err(self.error("key must be a string")),
            }
            let key = self.string()?;
            self.skip_whitespace();
            if self.peek() != Some(b':') {
                return Err(self.error("expected `:`"));
            }
            self.position += 1;
            self.skip_whitespace();
            let value = self.value()?;
            // Like serde_json's Value: a repeated key keeps the last value.
            map.insert(key, value);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b'}') => {
                    self.position += 1;
                    break;
                }
                None => return Err(self.error("EOF while parsing an object")),
                Some(_) => return Err(self.error("expected `,` or `}`")),
            }
        }
        self.depth -= 1;
        Ok(Value::Object(map))
    }

    fn hex4(&mut self) -> Result<u32, ParseError> {
        let mut code = 0u32;
        for _ in 0..4 {
            let digit = match self.peek() {
                Some(byte @ b'0'..=b'9') => u32::from(byte - b'0'),
                Some(byte @ b'a'..=b'f') => u32::from(byte - b'a') + 10,
                Some(byte @ b'A'..=b'F') => u32::from(byte - b'A') + 10,
                None => return Err(self.error("EOF while parsing a string")),
                Some(_) => return Err(self.error("invalid escape")),
            };
            code = code * 16 + digit;
            self.position += 1;
        }
        Ok(code)
    }

    fn string(&mut self) -> Result<String, ParseError> {
        self.position += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(self.error("EOF while parsing a string"));
            };
            match byte {
                b'"' => {
                    self.position += 1;
                    break;
                }
                b'\\' => {
                    self.position += 1;
                    let Some(escape) = self.peek() else {
                        return Err(self.error("EOF while parsing a string"));
                    };
                    self.position += 1;
                    match escape {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&first) {
                                // A high surrogate must be followed by `\u` and a low one.
                                if self.peek() != Some(b'\\') {
                                    return Err(self.error("unexpected end of hex escape"));
                                }
                                self.position += 1;
                                if self.peek() != Some(b'u') {
                                    return Err(self.error("unexpected end of hex escape"));
                                }
                                self.position += 1;
                                let second = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&second) {
                                    return Err(self.error("lone leading surrogate in hex escape"));
                                }
                                0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
                            } else if (0xDC00..0xE000).contains(&first) {
                                return Err(self.error("lone trailing surrogate in hex escape"));
                            } else {
                                first
                            };
                            let Some(ch) = char::from_u32(code) else {
                                return Err(self.error("invalid unicode code point"));
                            };
                            let mut buffer = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return Err(self.error("invalid escape")),
                    }
                }
                byte if byte < 0x20 => {
                    return Err(self.error("control character (\\u0000-\\u001F) found while parsing a string"));
                }
                byte => {
                    out.push(byte);
                    self.position += 1;
                }
            }
        }
        // The input was a &str and escapes add whole characters, so this holds.
        match String::from_utf8(out) {
            Ok(text) => Ok(text),
            Err(_) => Err(self.error("invalid unicode")),
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while let Some(byte) = self.peek() {
            if byte.is_ascii_digit() {
                self.position += 1;
            } else {
                break;
            }
        }
        self.position - start
    }

    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.position;
        let negative = self.peek() == Some(b'-');
        if negative {
            self.position += 1;
        }
        let int_start = self.position;
        let int_digits = self.digits();
        if int_digits == 0 {
            return Err(self.error("invalid number"));
        }
        if int_digits > 1 && self.bytes[int_start] == b'0' {
            return Err(self.error("invalid number"));
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            self.position += 1;
            if self.digits() == 0 {
                return Err(self.error("invalid number"));
            }
            is_float = true;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if self.digits() == 0 {
                return Err(self.error("invalid number"));
            }
            is_float = true;
        }
        // Only ASCII digits, signs, `.` and `e` were consumed: valid UTF-8.
        let text = match std::str::from_utf8(&self.bytes[start..self.position]) {
            Ok(text) => text,
            Err(_) => return Err(self.error("invalid number")),
        };
        if !is_float {
            if negative {
                if let Ok(n) = text.parse::<i64>() {
                    return Ok(Value::Number(if n == 0 {
                        Number::Unsigned(0)
                    } else {
                        Number::Signed(n)
                    }));
                }
            } else if let Ok(n) = text.parse::<u64>() {
                return Ok(Value::Number(Number::Unsigned(n)));
            }
        }
        match text.parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(Value::Number(Number::Float(n))),
            _ => Err(self.error("number out of range")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_objects_with_sorted_keys_and_compact_separators() {
        let value = parse(r#"{"b": 1, "a": [true, null, "x"], "c": {"z": -2, "y": 1.5}}"#).unwrap();
        assert_eq!(value.to_json(), r#"{"a":[true,null,"x"],"b":1,"c":{"y":1.5,"z":-2}}"#);
    }

    #[test]
    fn escapes_like_serde_json() {
        let value = Value::str("quote \" backslash \\ slash / newline \n tab \t bell \u{7} zł 🦀");
        assert_eq!(
            value.to_json(),
            "\"quote \\\" backslash \\\\ slash / newline \\n tab \\t bell \\u0007 zł 🦀\""
        );
    }

    #[test]
    fn reads_escapes_and_surrogate_pairs() {
        let value = parse(r#""a\u0041\n\/\ud83e\udd80""#).unwrap();
        assert_eq!(value, Value::str("aA\n/🦀"));
    }

    #[test]
    fn keeps_whole_numbers_exact_and_floats_as_floats() {
        assert_eq!(parse("25").unwrap().to_json(), "25");
        assert_eq!(parse("-7").unwrap().to_json(), "-7");
        assert_eq!(parse("18446744073709551615").unwrap().to_json(), "18446744073709551615");
        assert_eq!(parse("1500.0").unwrap().to_json(), "1500.0");
        assert_eq!(parse("0.1").unwrap().to_json(), "0.1");
        assert_eq!(parse("1e3").unwrap().to_json(), "1000.0");
    }

    #[test]
    fn refuses_what_is_not_json() {
        for text in ["", "{", "[1,]", "{\"a\" 1}", "01", "1.", "tru", "\"\u{1}\"", "{} x", "'a'", "\"\\ud800\""] {
            assert!(parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn refuses_deep_nesting() {
        let deep = "[".repeat(200) + &"]".repeat(200);
        assert!(parse(&deep).is_err());
        let fine = "[".repeat(100) + &"]".repeat(100);
        assert!(parse(&fine).is_ok());
    }
}
