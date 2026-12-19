//! A small HTTP/1.1 server on blocking sockets: one thread per connection,
//! keep-alive, `Expect: 100-continue`, chunked request bodies and chunked
//! streaming responses. Just enough for Ollama clients, curl, reqwest and
//! hyper.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::clock;

/// The largest request body accepted; bigger ones get 413.
pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// The largest request head (request line and headers); bigger ones get 431.
const MAX_HEAD_BYTES: usize = 64 * 1024;
/// How long an idle keep-alive connection stays open.
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);

/// What the server knows about a request after reading it.
pub struct Request {
    pub method: String,
    /// The path without the query string.
    pub path: String,
    /// Header names in lower case, in the order they came.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The body was larger than [`MAX_BODY_BYTES`] and was not read.
    pub body_too_large: bool,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        for (key, value) in &self.headers {
            if key == name {
                return Some(value.as_str());
            }
        }
        None
    }
}

/// Writes the response to one request.
pub struct Responder<'a> {
    stream: &'a mut TcpStream,
    /// HTTP/1.0 clients get close-delimited streams and no keep-alive.
    http10: bool,
    keep_alive: bool,
    is_head: bool,
    /// A response has been started; a second one would corrupt the stream.
    pub started: bool,
}

impl Responder<'_> {
    fn head_text(&self, status: u16, headers: &[(&str, String)]) -> String {
        // Like hyper: an HTTP/1.0 request gets an HTTP/1.0 status line.
        let version = if self.http10 { "HTTP/1.0" } else { "HTTP/1.1" };
        let mut head = format!("{version} {status} {}\r\n", reason(status));
        for (name, value) in headers {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        if !self.keep_alive {
            head.push_str("connection: close\r\n");
        }
        head.push_str("date: ");
        head.push_str(&clock::http_date());
        head.push_str("\r\n\r\n");
        head
    }

    /// A whole response with a body of known length.
    pub fn send(
        &mut self,
        status: u16,
        content_type: Option<&str>,
        extra: &[(&str, String)],
        body: &[u8],
    ) -> io::Result<()> {
        self.started = true;
        let mut headers: Vec<(&str, String)> = Vec::new();
        if let Some(content_type) = content_type {
            headers.push(("content-type", content_type.to_string()));
        }
        for (name, value) in extra {
            headers.push((name, value.clone()));
        }
        headers.push(("content-length", body.len().to_string()));
        let mut bytes = self.head_text(status, &headers).into_bytes();
        if !self.is_head {
            bytes.extend_from_slice(body);
        }
        self.stream.write_all(&bytes)?;
        self.stream.flush()
    }

    /// A JSON response.
    pub fn json(&mut self, status: u16, body: &str) -> io::Result<()> {
        self.send(status, Some("application/json"), &[], body.as_bytes())
    }

    /// Starts a streamed 200 response; write it with [`Chunks::send`] and end it
    /// with [`Chunks::finish`].
    pub fn stream(&mut self, content_type: &str) -> io::Result<Chunks<'_>> {
        self.started = true;
        let chunked = !self.http10;
        if !chunked {
            // An HTTP/1.0 client reads until the connection closes.
            self.keep_alive = false;
        }
        let mut headers = vec![("content-type", content_type.to_string())];
        if chunked {
            headers.push(("transfer-encoding", "chunked".to_string()));
        }
        let head = self.head_text(200, &headers);
        self.stream.write_all(head.as_bytes())?;
        self.stream.flush()?;
        Ok(Chunks {
            stream: self.stream,
            chunked,
            is_head: self.is_head,
        })
    }
}

/// The body of a streamed response.
pub struct Chunks<'a> {
    stream: &'a mut TcpStream,
    chunked: bool,
    is_head: bool,
}

impl Chunks<'_> {
    /// Sends `bytes` at once, as one chunk.
    pub fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.is_head || bytes.is_empty() {
            return Ok(());
        }
        if self.chunked {
            let mut frame = format!("{:x}\r\n", bytes.len()).into_bytes();
            frame.extend_from_slice(bytes);
            frame.extend_from_slice(b"\r\n");
            self.stream.write_all(&frame)?;
        } else {
            self.stream.write_all(bytes)?;
        }
        self.stream.flush()
    }

    /// Ends the body.
    pub fn finish(self) -> io::Result<()> {
        if self.chunked && !self.is_head {
            self.stream.write_all(b"0\r\n\r\n")?;
        }
        self.stream.flush()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        505 => "HTTP Version Not Supported",
        _ => "Unknown",
    }
}

/// Bytes read from the socket but not used yet: the start of a pipelined
/// request, or the body after the head.
struct Buffered {
    bytes: Vec<u8>,
}

impl Buffered {
    /// Reads more from `stream`; `Ok(0)` at the end of the stream.
    fn fill(&mut self, stream: &mut TcpStream) -> io::Result<usize> {
        let mut chunk = [0u8; 16 * 1024];
        let count = stream.read(&mut chunk)?;
        self.bytes.extend_from_slice(&chunk[..count.min(chunk.len())]);
        Ok(count)
    }

    /// Removes and returns the first `count` bytes.
    fn take(&mut self, count: usize) -> Vec<u8> {
        let count = count.min(self.bytes.len());
        let rest = self.bytes.split_off(count);
        std::mem::replace(&mut self.bytes, rest)
    }
}

/// Where `needle` first appears in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    let mut index = 0;
    while index + needle.len() <= haystack.len() {
        if &haystack[index..index + needle.len()] == needle {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// What reading a request ended with.
enum Incoming {
    Request(Request, bool, bool),
    /// The client closed the connection, or stayed idle too long.
    Closed,
    /// A broken request: answer `status` and close.
    Broken(u16),
}

/// Serves one connection until it closes. `handle` writes the response to each
/// request; it may leave the response unstarted only to signal a bug, which
/// is answered with 500.
pub fn serve_connection<F>(mut stream: TcpStream, handle: F)
where
    F: Fn(&Request, &mut Responder) -> io::Result<()>,
{
    let _ = stream.set_nodelay(true);
    let mut buffered = Buffered { bytes: Vec::new() };
    loop {
        let _ = stream.set_read_timeout(Some(IDLE_TIMEOUT));
        let (request, http10, keep_alive) = match read_request(&mut stream, &mut buffered) {
            Incoming::Request(request, http10, keep_alive) => (request, http10, keep_alive),
            Incoming::Closed => return,
            Incoming::Broken(status) => {
                let mut responder = Responder {
                    stream: &mut stream,
                    http10: false,
                    keep_alive: false,
                    is_head: false,
                    started: false,
                };
                let _ = responder.send(status, None, &[], b"");
                return;
            }
        };
        // A body we did not read is still on the wire; the connection cannot
        // carry another request after it.
        let keep_alive = keep_alive && !request.body_too_large;
        let mut responder = Responder {
            stream: &mut stream,
            http10,
            keep_alive,
            is_head: request.method == "HEAD",
            started: false,
        };
        let outcome = handle(&request, &mut responder);
        if outcome.is_ok() && !responder.started {
            let _ = responder.json(500, "{\"error\":\"internal error in ollama-mock-rattle\"}");
        }
        let keep_alive = responder.keep_alive;
        if request.body_too_large {
            drain(&mut stream);
        }
        if outcome.is_err() || !keep_alive {
            return;
        }
    }
}

/// How long and how much a lingering close reads before it gives up.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
const DRAIN_LIMIT: usize = 64 * 1024 * 1024;

/// Reads and drops what the client is still sending, so that closing the
/// connection does not reset it before the client has read our answer.
fn drain(stream: &mut TcpStream) {
    let _ = stream.set_read_timeout(Some(DRAIN_TIMEOUT));
    let mut chunk = [0u8; 16 * 1024];
    let mut total = 0usize;
    while total < DRAIN_LIMIT {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(count) => total += count,
        }
    }
}

fn read_request(stream: &mut TcpStream, buffered: &mut Buffered) -> Incoming {
    // The head ends with an empty line.
    let head_end = loop {
        if let Some(end) = find(&buffered.bytes, b"\r\n\r\n") {
            break end;
        }
        if buffered.bytes.len() > MAX_HEAD_BYTES {
            return Incoming::Broken(431);
        }
        match buffered.fill(stream) {
            Ok(0) | Err(_) => return Incoming::Closed,
            Ok(_) => {}
        }
    };
    let head = buffered.take(head_end + 4);
    let Ok(head) = String::from_utf8(head) else {
        return Incoming::Broken(400);
    };
    let mut lines = head.split("\r\n");
    let Some(request_line) = lines.next() else {
        return Incoming::Broken(400);
    };
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Incoming::Broken(400);
    };
    let http10 = match version {
        "HTTP/1.1" => false,
        "HTTP/1.0" => true,
        _ => return Incoming::Broken(505),
    };
    if method.is_empty() || !method.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Incoming::Broken(400);
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Incoming::Broken(400);
        };
        if name.is_empty() || name.contains(' ') {
            return Incoming::Broken(400);
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
    }
    let path = match target.split_once('?') {
        Some((path, _)) => path.to_string(),
        None => target.to_string(),
    };
    let mut request = Request {
        method: method.to_string(),
        path,
        headers,
        body: Vec::new(),
        body_too_large: false,
    };

    let connection = request.header("connection").map(str::to_ascii_lowercase);
    let keep_alive = match connection.as_deref() {
        Some(value) if value.contains("close") => false,
        Some(value) if value.contains("keep-alive") => true,
        _ => !http10,
    };
    let chunked = request
        .header("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let length = match request.header("content-length") {
        None => 0,
        Some(value) => match value.parse::<usize>() {
            Ok(length) => length,
            Err(_) => return Incoming::Broken(400),
        },
    };
    if !chunked && length > MAX_BODY_BYTES {
        request.body_too_large = true;
        return Incoming::Request(request, http10, keep_alive);
    }
    let expects_continue = request
        .header("expect")
        .is_some_and(|value| value.eq_ignore_ascii_case("100-continue"));
    if expects_continue && (chunked || length > 0) && !http10 {
        if stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").is_err() {
            return Incoming::Closed;
        }
    }
    if chunked {
        match read_chunked(stream, buffered) {
            Ok(Some(body)) => request.body = body,
            Ok(None) => request.body_too_large = true,
            Err(status) => return Incoming::Broken(status),
        }
    } else {
        while buffered.bytes.len() < length {
            match buffered.fill(stream) {
                Ok(0) | Err(_) => return Incoming::Closed,
                Ok(_) => {}
            }
        }
        request.body = buffered.take(length);
    }
    Incoming::Request(request, http10, keep_alive)
}

/// A chunked body; `Ok(None)` when it grows past [`MAX_BODY_BYTES`].
fn read_chunked(stream: &mut TcpStream, buffered: &mut Buffered) -> Result<Option<Vec<u8>>, u16> {
    let mut body = Vec::new();
    loop {
        let line_end = loop {
            if let Some(end) = find(&buffered.bytes, b"\r\n") {
                break end;
            }
            if buffered.bytes.len() > 1024 {
                return Err(400);
            }
            match buffered.fill(stream) {
                Ok(0) | Err(_) => return Err(400),
                Ok(_) => {}
            }
        };
        let line = buffered.take(line_end + 2);
        let Ok(line) = std::str::from_utf8(&line[..line_end]) else {
            return Err(400);
        };
        let size_text = match line.split_once(';') {
            Some((size, _)) => size.trim(),
            None => line.trim(),
        };
        let Ok(size) = usize::from_str_radix(size_text, 16) else {
            return Err(400);
        };
        if size == 0 {
            // Trailers, if any, then the empty line.
            loop {
                let end = loop {
                    if let Some(end) = find(&buffered.bytes, b"\r\n") {
                        break end;
                    }
                    if buffered.bytes.len() > MAX_HEAD_BYTES {
                        return Err(400);
                    }
                    match buffered.fill(stream) {
                        Ok(0) | Err(_) => return Err(400),
                        Ok(_) => {}
                    }
                };
                buffered.take(end + 2);
                if end == 0 {
                    return Ok(Some(body));
                }
            }
        }
        if size > MAX_BODY_BYTES || body.len() + size > MAX_BODY_BYTES {
            return Ok(None);
        }
        while buffered.bytes.len() < size + 2 {
            match buffered.fill(stream) {
                Ok(0) | Err(_) => return Err(400),
                Ok(_) => {}
            }
        }
        let data = buffered.take(size + 2);
        body.extend_from_slice(&data[..size]);
    }
}
