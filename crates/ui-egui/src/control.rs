//! The control channel's server (US-L0-09, ADR 0013 #8): JSON lines over TCP on 127.0.0.1, behind
//! a per-launch token. The token, its file and the constant-time compare are craft-libs
//! `craft-control`; the wire (an `auth` first line, `{id, ok, result | error}` replies) is the
//! NoteCraft spec's (commands.md §9.2). The server only reads lines and hands each request to the
//! window thread over a channel; it never touches the session (see `host.rs`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use craft_control::ControlRequest;
use craft_control::auth::{App, remove_token_file, tokens_match};
use craft_control::server::new_token;
use serde_json::{Value, json};

use crate::error::UiError;

/// Longest request line, in bytes.
pub const MAX_LINE: usize = 1024 * 1024;
/// Connections served at once.
pub const MAX_CONNECTIONS: usize = 16;
/// How long a new connection has to send its `auth` line.
const AUTH_WAIT: Duration = Duration::from_secs(5);
/// How often an idle, authenticated connection looks at the stop flag.
const IDLE_TICK: Duration = Duration::from_millis(250);
/// How long a request waits for the window to answer.
const ANSWER_WAIT: Duration = Duration::from_secs(60);

/// Where and how the channel starts.
#[derive(Debug, Clone)]
pub struct ControlConfig {
    /// The loopback port. `0` lets the system choose (tests); there is never a fallback port.
    pub port: u16,
    /// The folder the token file `<port>.token` is written to.
    pub token_dir: PathBuf,
}

/// The folder for token files when the person gave none: `NOTECRAFT_CONTROL_DIR`, else
/// `notecraft/control` in the user's data folder.
pub fn default_token_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NOTECRAFT_CONTROL_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
    };
    base.filter(|b| b.is_absolute()).map(|b| b.join("notecraft").join("control"))
}

fn token_app() -> App {
    fn data_dir() -> Option<PathBuf> {
        None
    }
    fn env(_: &str) -> Option<std::ffi::OsString> {
        None
    }
    fn utc(seconds: u64) -> String {
        format!("{seconds} s after the Unix epoch")
    }
    App { name: "NoteCraft", data_dir, env, utc, default_port: 0 }
}

/// A running server. Dropping it stops the listener, closes its connections and removes the token
/// file.
pub struct ControlServer {
    addr: SocketAddr,
    token: String,
    token_path: PathBuf,
    stop: Arc<AtomicBool>,
    streams: Arc<Mutex<Vec<(u64, TcpStream)>>>,
}

impl ControlServer {
    /// Binds `127.0.0.1:port`, writes the token file and starts serving. Requests arrive on the
    /// returned receiver. A port in use is an error naming it; no other port is tried.
    pub fn start(config: &ControlConfig) -> Result<(ControlServer, Receiver<ControlRequest>), UiError> {
        let listener = TcpListener::bind(("127.0.0.1", config.port))
            .map_err(|e| UiError::control(format!("the control channel could not listen on 127.0.0.1:{}: {}", config.port, e.kind())))?;
        let addr = listener.local_addr().map_err(|e| UiError::control(format!("the control channel has no address: {}", e.kind())))?;
        let token = new_token().ok_or_else(|| UiError::control("the control channel could not make a token: the system has no random source"))?;
        let token_path = config.token_dir.join(format!("{}.token", addr.port()));
        token_app()
            .write_token_file(&token_path, &token)
            .map_err(|e| UiError::control(format!("the control token could not be written to {}: {}", token_path.display(), e.kind())))?;
        let (tx, rx) = channel();
        let server = ControlServer {
            addr,
            token: token.clone(),
            token_path,
            stop: Arc::new(AtomicBool::new(false)),
            streams: Arc::new(Mutex::new(Vec::new())),
        };
        let shared = Shared {
            token: Arc::new(token),
            stop: Arc::clone(&server.stop),
            streams: Arc::clone(&server.streams),
            open: Arc::new(AtomicUsize::new(0)),
            requests: tx,
        };
        let spawned = std::thread::Builder::new().name("notecraft-control".into()).spawn(move || accept(listener, shared));
        if let Err(e) = spawned {
            // Dropping `server` removes the token file again.
            return Err(UiError::control(format!("the control channel thread could not start: {}", e.kind())));
        }
        Ok((server, rx))
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn token_path(&self) -> &Path {
        &self.token_path
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // The acceptor waits in `accept`: a connection of our own wakes it to see the flag.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
        for (_, stream) in self.streams.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
        remove_token_file(&self.token_path, &self.token);
    }
}

#[derive(Clone)]
struct Shared {
    token: Arc<String>,
    stop: Arc<AtomicBool>,
    streams: Arc<Mutex<Vec<(u64, TcpStream)>>>,
    open: Arc<AtomicUsize>,
    requests: Sender<ControlRequest>,
}

fn accept(listener: TcpListener, shared: Shared) {
    let mut next_id = 0u64;
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else {
            // A failed accept (no handles left, say) must not spin.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if shared.open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            shared.open.fetch_sub(1, Ordering::SeqCst);
            let mut refused = stream;
            let _ = send(&mut refused, &failure(Value::Null, "disabled", "too many connections", json!({ "reason": "too_many_connections" })));
            continue;
        }
        next_id += 1;
        let id = next_id;
        // The registered copy lets `ControlServer::drop` close this connection.
        let Ok(copy) = stream.try_clone() else {
            shared.open.fetch_sub(1, Ordering::SeqCst);
            continue;
        };
        shared.streams.lock().unwrap_or_else(PoisonError::into_inner).push((id, copy));
        let conn = shared.clone();
        let spawned = std::thread::Builder::new().name("notecraft-control-conn".into()).stack_size(256 * 1024).spawn(move || {
            serve(&stream, &conn);
            // Every copy of the socket is closed, whoever still holds one.
            let _ = stream.shutdown(Shutdown::Both);
            conn.streams.lock().unwrap_or_else(PoisonError::into_inner).retain(|(i, _)| *i != id);
            conn.open.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            shared.streams.lock().unwrap_or_else(PoisonError::into_inner).retain(|(i, _)| *i != id);
            shared.open.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// The error reply for `id`: `{"id", "ok": false, "error": {code, message, details}}`.
pub fn failure(id: Value, code: &str, message: &str, details: Value) -> Value {
    json!({ "id": id, "ok": false, "error": { "code": code, "message": message, "details": details } })
}

fn send(out: &mut impl Write, reply: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(reply).map_err(std::io::Error::other)?;
    line.push(b'\n');
    out.write_all(&line)
}

enum Line {
    Text(Vec<u8>),
    Closed,
    TooLong,
}

/// One line of at most `MAX_LINE` bytes without its newline. At most `MAX_LINE + 2` bytes are
/// buffered, so a client that sends gigabytes with no newline cannot grow memory. An idle read
/// that times out is `Closed` before authentication and a look at `stop` afterwards.
fn read_line(reader: &mut BufReader<TcpStream>, buf: &mut Vec<u8>, stop: &AtomicBool, authenticated: bool) -> Line {
    loop {
        if stop.load(Ordering::SeqCst) {
            return Line::Closed;
        }
        let room = (MAX_LINE + 2).saturating_sub(buf.len());
        if room == 0 {
            return Line::TooLong;
        }
        match reader.by_ref().take(room as u64).read_until(b'\n', buf) {
            Ok(0) => return Line::Closed,
            Ok(_) if buf.last() == Some(&b'\n') => {
                buf.pop();
                if buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                return if buf.len() > MAX_LINE { Line::TooLong } else { Line::Text(std::mem::take(buf)) };
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {
                if !authenticated {
                    return Line::Closed;
                }
            }
            Err(_) => return Line::Closed,
        }
    }
}

/// Most bytes read and dropped after a last reply, before the connection closes.
const DRAIN_MAX: u64 = 4 * MAX_LINE as u64;

/// Sends a last reply and ends the connection. What the client is still sending is read and
/// dropped (bounded, briefly): closing a socket with unread input resets the connection, and on
/// some systems the reset reaches the client before the reply, which it then never reads.
fn close_with(out: &mut TcpStream, reader: &mut BufReader<TcpStream>, reply: &Value) {
    let _ = send(out, reply);
    let _ = out.shutdown(Shutdown::Write);
    let _ = out.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = std::io::copy(&mut reader.by_ref().take(DRAIN_MAX), &mut std::io::sink());
}

/// Answers a connection that did not authenticate and ends it.
fn refuse_unauthenticated(out: &mut TcpStream, reader: &mut BufReader<TcpStream>) {
    close_with(out, reader, &failure(Value::Null, "unauthorized", "authentication required", json!({ "reason": "auth" })));
}

/// The request's `id` when it is a number or a short string, else null.
fn request_id(request: &Value) -> Value {
    match request.get("id") {
        Some(id @ Value::Number(_)) => id.clone(),
        Some(Value::String(s)) if s.len() <= 64 => Value::String(s.clone()),
        _ => Value::Null,
    }
}

/// The `id` of `line` when it is `{"method": "auth", "params": {"token": <the token>}}`.
fn valid_auth(line: &[u8], token: &str) -> Option<Value> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let given = v.get("params")?.get("token")?.as_str()?;
    (v.get("method")?.as_str()? == "auth" && tokens_match(given, token)).then(|| request_id(&v))
}

fn serve(stream: &TcpStream, shared: &Shared) {
    let Ok(read) = stream.try_clone() else { return };
    let Ok(mut out) = stream.try_clone() else { return };
    if out.set_read_timeout(Some(AUTH_WAIT)).is_err() {
        return;
    }
    let mut reader = BufReader::new(read);
    let mut buf = Vec::new();
    // The first line must be a valid `auth`; anything else is refused and the connection closed.
    let Line::Text(first) = read_line(&mut reader, &mut buf, &shared.stop, false) else { return };
    let Some(id) = valid_auth(&first, &shared.token) else {
        refuse_unauthenticated(&mut out, &mut reader);
        return;
    };
    if send(&mut out, &json!({ "id": id, "ok": true, "result": {} })).is_err() || out.set_read_timeout(Some(IDLE_TICK)).is_err() {
        return;
    }
    loop {
        let line = match read_line(&mut reader, &mut buf, &shared.stop, true) {
            Line::Text(l) => l,
            Line::Closed => return,
            Line::TooLong => {
                close_with(
                    &mut out,
                    &mut reader,
                    &failure(Value::Null, "invalid_params", "the request line is too long", json!({ "max": MAX_LINE })),
                );
                return;
            }
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match answer(&line, shared) {
            Some(r) if send(&mut out, &r).is_ok() => {}
            _ => return,
        }
    }
}

/// The reply to one request line; `None` when the window is gone and the connection must close.
fn answer(line: &[u8], shared: &Shared) -> Option<Value> {
    let Ok(request) = serde_json::from_slice::<Value>(line) else {
        return Some(failure(Value::Null, "invalid_params", "the request is not JSON", json!({ "reason": "json" })));
    };
    let id = request_id(&request);
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return Some(failure(id, "invalid_params", "the request needs a string `method`", json!({ "field": "method" })));
    };
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    let (req, rx) = ControlRequest::new(method, params);
    shared.requests.send(req).ok()?;
    let mut reply = match rx.recv_timeout(ANSWER_WAIT) {
        Ok(v) => v,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            return Some(failure(id, "io", "the app did not answer in time", json!({ "reason": "timeout" })));
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
    };
    if let Some(o) = reply.as_object_mut() {
        o.insert("id".into(), id);
    }
    Some(reply)
}
