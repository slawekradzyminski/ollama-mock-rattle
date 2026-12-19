//! ollama-mock-rattle: a scenario-driven mock of the Ollama HTTP API.
//!
//! `ollama-mock-rattle [healthcheck]`. Any other argument is ignored.

mod app;
mod chat;
mod clock;
mod config;
mod duration;
mod generate;
mod grounded;
mod http;
mod json;
mod log;
mod models;
mod random;
mod scenarios;
mod stream;
mod tokens;
mod tools;
mod wire;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use app::AppState;
use config::Config;
use scenarios::Scenarios;

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck();
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            log::error(&message);
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let config = Config::from_env().map_err(|error| error.to_string())?;
    let scenarios = Scenarios::load(&config.scenarios_dir).map_err(|error| error.to_string())?;
    log::info(&format!(
        "loaded scenarios from {} generate={} dialog={} tools={}",
        config.scenarios_dir,
        scenarios.generate.len(),
        scenarios.dialog.len(),
        scenarios.tools.len()
    ));
    let port = config.port;
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        .map_err(|error| format!("cannot listen on port {port}: {error}"))?;
    match listener.local_addr() {
        Ok(address) => log::info(&format!("ollama-mock-rattle listening on {address}")),
        Err(_) => log::info(&format!("ollama-mock-rattle listening on port {port}")),
    }
    stop_on_signal();

    let state = Arc::new(AppState { config, scenarios });
    for connection in listener.incoming() {
        match connection {
            Ok(stream) => {
                let state = Arc::clone(&state);
                let spawned = thread::Builder::new().spawn(move || {
                    http::serve_connection(stream, |request, responder| {
                        app::handle(&state, request, responder)
                    });
                });
                if let Err(error) = spawned {
                    log::warn(&format!("cannot start a connection thread: {error}"));
                }
            }
            Err(error) => {
                log::warn(&format!("accept failed: {error}"));
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    Ok(())
}

/// Exits on SIGTERM or SIGINT. As PID 1 in a container the process gets no
/// default handler, and `docker stop` would wait 10 seconds before killing it.
/// Requests in flight are cut off: the mock keeps no state worth finishing.
fn stop_on_signal() {
    use std::signal::{Signal, Signals};
    let signals = match Signals::new(&[Signal::Terminate, Signal::Interrupt]) {
        Ok(signals) => signals,
        Err(error) => {
            log::warn(&format!("cannot listen for SIGTERM: {error}"));
            return;
        }
    };
    let spawned = thread::Builder::new().spawn(move || {
        if signals.wait().is_ok() {
            log::info("shutdown signal received, stopping");
            std::process::exit(0);
        }
    });
    if let Err(error) = spawned {
        log::warn(&format!("cannot start the signal thread: {error}"));
    }
}

/// `GET /api/version` on the configured port; exit 0 on 200. The image has no
/// shell or curl, so the Docker `HEALTHCHECK` runs the binary itself.
fn healthcheck() -> ExitCode {
    let Ok(config) = Config::from_env() else {
        return ExitCode::FAILURE;
    };
    let attempt = || -> std::io::Result<bool> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, config.port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
        stream.set_read_timeout(Some(Duration::from_secs(4)))?;
        stream.write_all(b"GET /api/version HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
        let mut head = [0u8; 12];
        stream.read_exact(&mut head)?;
        Ok(head.starts_with(b"HTTP/1.1 200") || head.starts_with(b"HTTP/1.0 200"))
    };
    match attempt() {
        Ok(true) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
