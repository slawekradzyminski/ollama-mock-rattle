//! Log lines on standard output, in the shape tracing's `fmt` writer uses:
//! `<time>  INFO ollama_mock_rattle: <message>`. `RUST_LOG` picks the level
//! (`error`, `warn`, `info` by default, `debug`, `trace`).

use std::env;
use std::io::Write;
use std::sync::OnceLock;

use crate::clock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

static LEVEL: OnceLock<Level> = OnceLock::new();

fn level() -> Level {
    *LEVEL.get_or_init(|| {
        let wanted = env::var("RUST_LOG").unwrap_or_default().to_ascii_lowercase();
        if wanted.contains("trace") || wanted.contains("debug") {
            Level::Debug
        } else if wanted.contains("error") {
            Level::Error
        } else if wanted.contains("warn") {
            Level::Warn
        } else {
            Level::Info
        }
    })
}

fn write(label: &str, message: &str) {
    let line = format!("{} {label} ollama_mock_rattle: {message}\n", clock::now());
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = out.write_all(line.as_bytes());
    let _ = out.flush();
}

pub fn debug_enabled() -> bool {
    level() >= Level::Debug
}

pub fn debug(message: &str) {
    if level() >= Level::Debug {
        write("DEBUG", message);
    }
}

pub fn info(message: &str) {
    if level() >= Level::Info {
        write(" INFO", message);
    }
}

pub fn warn(message: &str) {
    if level() >= Level::Warn {
        write(" WARN", message);
    }
}

pub fn error(message: &str) {
    write("ERROR", message);
}
