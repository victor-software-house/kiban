//! Blocking Content-Length JSON-RPC 2.0 transport over stdio, Unix sockets,
//! and loopback TCP.

#[cfg(test)]
mod tests;

#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::{
    fmt,
    io::{self, BufRead, BufReader, Error as IoError, ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    path::Path,
    process::{self, Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use kiban_core::error::KibanError;
use serde_json::{Value, json};

use crate::{config::ServerSpec, encoding::OffsetEncoding};

/// Maximum accepted single JSON-RPC frame size (16 MiB).
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Active blocking JSON-RPC 2.0 connection to one language server.
pub struct LspConnection {
    writer: Box<dyn Write + Send>,
    rx: Receiver<io::Result<Value>>,
    child: Option<Child>,
    close_socket: Option<Box<dyn FnOnce() + Send>>,
    reader_thread: Option<JoinHandle<()>>,
    next_id: u64,
    encoding: OffsetEncoding,
    server_id: String,
    request_timeout: Duration,
}

type StreamBundle = (
    Box<dyn Read + Send>,
    Box<dyn Write + Send>,
    Box<dyn FnOnce() + Send>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TcpHostPolicy {
    LoopbackOnly,
    AllowRemote,
}

impl fmt::Debug for LspConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LspConnection")
            .field("server_id", &self.server_id)
            .field("encoding", &self.encoding)
            .field("next_id", &self.next_id)
            .finish_non_exhaustive()
    }
}

impl LspConnection {
    /// Connects to a warm socket (`unix://...` or `tcp://127.0.0.1:<port>`) and
    /// performs the `initialize` handshake.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when the socket endpoint is invalid, refuses
    /// connection, or times out during handshake.
    pub fn connect_socket(
        spec: &ServerSpec,
        socket_uri: &str,
        repo_root: &Path,
    ) -> Result<Self, KibanError> {
        let startup_timeout = Duration::from_millis(spec.startup_timeout_ms);
        let request_timeout = Duration::from_millis(spec.request_timeout_ms);

        let (reader, writer, close_socket): StreamBundle =
            if let Some(unix_path) = socket_uri.strip_prefix("unix://") {
                connect_unix(spec.id.as_str(), unix_path)?
            } else if let Some(host_port) = socket_uri.strip_prefix("tcp://") {
                let policy = if spec.allow_remote_tcp {
                    TcpHostPolicy::AllowRemote
                } else {
                    TcpHostPolicy::LoopbackOnly
                };
                connect_tcp(spec.id.as_str(), host_port, policy, startup_timeout)?
            } else {
                return Err(KibanError::lsp(
                    spec.id.as_str(),
                    format!("unsupported socket endpoint {socket_uri:?}"),
                ));
            };

        let mut conn = Self::from_streams(
            spec.id.clone(),
            reader,
            writer,
            None,
            Some(close_socket),
            request_timeout,
        );
        conn.initialize(spec, repo_root, startup_timeout)?;
        Ok(conn)
    }

    /// Spawns a stdio child process for `binary` and performs the `initialize`
    /// handshake.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when spawning fails or the handshake times out.
    pub fn spawn_stdio(
        spec: &ServerSpec,
        binary: &Path,
        repo_root: &Path,
    ) -> Result<Self, KibanError> {
        let mut cmd = Command::new(binary);
        cmd.args(&spec.args)
            .current_dir(repo_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in &spec.env.0 {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn().map_err(|err| KibanError::io(binary, err))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| KibanError::lsp(spec.id.as_str(), "failed to capture stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| KibanError::lsp(spec.id.as_str(), "failed to capture stdout"))?;

        let startup_timeout = Duration::from_millis(spec.startup_timeout_ms);
        let request_timeout = Duration::from_millis(spec.request_timeout_ms);
        let mut conn = Self::from_streams(
            spec.id.clone(),
            Box::new(stdout),
            Box::new(stdin),
            Some(child),
            None,
            request_timeout,
        );
        if let Err(err) = conn.initialize(spec, repo_root, startup_timeout) {
            conn.kill_child();
            return Err(err);
        }
        Ok(conn)
    }

    fn from_streams(
        server_id: String,
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
        child: Option<Child>,
        close_socket: Option<Box<dyn FnOnce() + Send>>,
        request_timeout: Duration,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut buf = BufReader::new(reader);
            loop {
                match read_framed_json(&mut buf) {
                    Ok(Some(msg)) => {
                        if tx.send(Ok(msg)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        });
        Self {
            writer,
            rx,
            child,
            close_socket,
            reader_thread: Some(handle),
            next_id: 1,
            encoding: OffsetEncoding::Utf16,
            server_id,
            request_timeout,
        }
    }

    /// Negotiated offset encoding for this session.
    #[must_use]
    pub const fn offset_encoding(&self) -> OffsetEncoding {
        self.encoding
    }

    /// Server identifier for this connection.
    #[must_use]
    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    fn initialize(
        &mut self,
        spec: &ServerSpec,
        repo_root: &Path,
        timeout: Duration,
    ) -> Result<(), KibanError> {
        let root_uri = path_to_file_uri(repo_root);
        let preferred: Vec<&str> = spec.offset_encoding.map_or_else(
            || vec!["utf-8", "utf-16", "utf-32"],
            |enc| vec![enc.as_str(), "utf-16"],
        );
        let params = json!({
            "processId": process::id(),
            "rootUri": root_uri,
            "workspaceFolders": [{ "uri": root_uri, "name": "workspace" }],
            "initializationOptions": spec.initialization_options,
            "capabilities": {
                "general": { "positionEncodings": preferred },
                "textDocument": {
                    "hover": { "contentFormat": ["plaintext", "markdown"] },
                    "definition": { "linkSupport": false },
                    "references": {},
                    "inlayHint": {},
                    "callHierarchy": {},
                    "diagnostic": {},
                    "semanticTokens": {
                        "requests": { "full": true },
                        "tokenTypes": [],
                        "tokenModifiers": [],
                        "formats": ["relative"]
                    }
                }
            }
        });

        let result = self.request_with_timeout("initialize", &params, timeout)?;
        if let Some(enc_str) = result
            .get("capabilities")
            .and_then(|c| c.get("positionEncoding"))
            .and_then(Value::as_str)
            && let Some(parsed) = OffsetEncoding::parse_str(enc_str)
        {
            self.encoding = parsed;
        } else if let Some(configured) = spec.offset_encoding {
            self.encoding = configured;
        }

        self.notify("initialized", &json!({}))?;
        Ok(())
    }

    /// Sends a JSON-RPC 2.0 notification without waiting for a response.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when encoding or writing fails.
    pub fn notify(&mut self, method: &str, params: &Value) -> Result<(), KibanError> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        write_framed_json(&mut self.writer, &payload).map_err(|err| {
            KibanError::lsp(self.server_id.as_str(), format!("notify failed: {err}"))
        })
    }

    /// Sends a JSON-RPC 2.0 request using the configured per-request timeout.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on timeout, transport failure, or server error.
    pub fn request(&mut self, method: &str, params: &Value) -> Result<Value, KibanError> {
        self.request_with_timeout(method, params, self.request_timeout)
    }

    /// Sends a JSON-RPC 2.0 request bounded by `timeout`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on timeout, transport close, or server error.
    pub fn request_with_timeout(
        &mut self,
        method: &str,
        params: &Value,
        timeout: Duration,
    ) -> Result<Value, KibanError> {
        let req_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params,
        });
        write_framed_json(&mut self.writer, &payload).map_err(|err| {
            KibanError::lsp(
                self.server_id.as_str(),
                format!("write failed for `{method}`: {err}"),
            )
        })?;

        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(KibanError::lsp(
                    self.server_id.as_str(),
                    format!(
                        "timed out after {} ms waiting for `{method}`",
                        timeout.as_millis()
                    ),
                ));
            }
            let remaining = deadline.saturating_duration_since(now);
            match self.rx.recv_timeout(remaining) {
                Ok(Ok(msg)) => {
                    if msg.get("method").is_none()
                        && msg.get("id").and_then(Value::as_u64) == Some(req_id)
                    {
                        if let Some(err_obj) = msg.get("error") {
                            let err_msg = err_obj
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("server returned JSON-RPC error");
                            return Err(KibanError::lsp(
                                self.server_id.as_str(),
                                format!("`{method}` error: {err_msg}"),
                            ));
                        }
                        return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
                    }
                    // Ignore server notifications or unrelated messages.
                }
                Ok(Err(err)) => {
                    return Err(KibanError::lsp(
                        self.server_id.as_str(),
                        format!("read error during `{method}`: {err}"),
                    ));
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(KibanError::lsp(
                        self.server_id.as_str(),
                        format!(
                            "timed out after {} ms waiting for `{method}`",
                            timeout.as_millis()
                        ),
                    ));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(KibanError::lsp(
                        self.server_id.as_str(),
                        format!("closed connection during `{method}`"),
                    ));
                }
            }
        }
    }

    fn kill_child(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for LspConnection {
    fn drop(&mut self) {
        if self.child.is_some() {
            let _ = self.request_with_timeout("shutdown", &Value::Null, Duration::from_millis(250));
            let _ = self.notify("exit", &json!({}));
        } else if let Some(close) = self.close_socket.take() {
            close();
        }
        self.kill_child();
        if let Some(handle) = self.reader_thread.take() {
            drop(handle);
        }
    }
}

#[cfg(unix)]
fn connect_unix(server_id: &str, path: &str) -> Result<StreamBundle, KibanError> {
    let stream = UnixStream::connect(path).map_err(|err| {
        KibanError::lsp(
            server_id,
            format!("unix socket connect `{path}` failed: {err}"),
        )
    })?;
    let reader = stream.try_clone().map_err(|err| {
        KibanError::lsp(
            server_id,
            format!("unix socket clone `{path}` failed: {err}"),
        )
    })?;
    let closer = stream.try_clone().map_err(|err| {
        KibanError::lsp(
            server_id,
            format!("unix socket clone `{path}` failed: {err}"),
        )
    })?;
    let close = Box::new(move || {
        let _ = closer.shutdown(Shutdown::Both);
    });
    Ok((Box::new(reader), Box::new(stream), close))
}

#[cfg(not(unix))]
fn connect_unix(server_id: &str, path: &str) -> Result<StreamBundle, KibanError> {
    Err(KibanError::lsp(
        server_id,
        format!("unix sockets are not supported on this platform ({path})"),
    ))
}

fn connect_tcp(
    server_id: &str,
    host_port: &str,
    policy: TcpHostPolicy,
    timeout: Duration,
) -> Result<StreamBundle, KibanError> {
    let addr: SocketAddr = host_port.parse().map_err(|err| {
        KibanError::lsp(
            server_id,
            format!("invalid tcp socket address `{host_port}`: {err}"),
        )
    })?;
    if policy == TcpHostPolicy::LoopbackOnly && !addr.ip().is_loopback() {
        return Err(KibanError::lsp(
            server_id,
            format!("refusing non-loopback endpoint `{host_port}` without allow_remote_tcp = true"),
        ));
    }
    let stream = TcpStream::connect_timeout(&addr, timeout).map_err(|err| {
        KibanError::lsp(
            server_id,
            format!("tcp connect `{host_port}` failed: {err}"),
        )
    })?;
    let reader = stream.try_clone().map_err(|err| {
        KibanError::lsp(server_id, format!("tcp clone `{host_port}` failed: {err}"))
    })?;
    let closer = stream.try_clone().map_err(|err| {
        KibanError::lsp(server_id, format!("tcp clone `{host_port}` failed: {err}"))
    })?;
    let close = Box::new(move || {
        let _ = closer.shutdown(Shutdown::Both);
    });
    Ok((Box::new(reader), Box::new(stream), close))
}

/// Writes one `Content-Length` framed JSON-RPC message.
///
/// # Errors
///
/// Returns [`io::Error`] when writing or flushing fails.
pub fn write_framed_json(writer: &mut dyn Write, msg: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(msg).map_err(IoError::other)?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

/// Reads one `Content-Length` framed JSON-RPC message.
///
/// Returns `Ok(None)` on clean end-of-stream.
///
/// # Errors
///
/// Returns [`io::Error`] on malformed headers, oversized frames, or invalid
/// JSON.
pub fn read_framed_json(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut header_line = String::new();
    let mut saw_any_header = false;

    loop {
        header_line.clear();
        let bytes = reader.read_line(&mut header_line)?;
        if bytes == 0 {
            if !saw_any_header {
                return Ok(None);
            }
            return Err(IoError::new(
                ErrorKind::UnexpectedEof,
                "EOF while reading JSON-RPC headers",
            ));
        }
        saw_any_header = true;
        let trimmed = header_line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            let parsed = val.trim().parse::<usize>().map_err(|err| {
                IoError::new(
                    ErrorKind::InvalidData,
                    format!("invalid Content-Length header: {err}"),
                )
            })?;
            content_length = Some(parsed);
        }
    }

    let len = content_length.ok_or_else(|| {
        IoError::new(
            ErrorKind::InvalidData,
            "missing Content-Length header in JSON-RPC frame",
        )
    })?;
    if len > MAX_FRAME_BYTES {
        return Err(IoError::new(
            ErrorKind::InvalidData,
            format!("JSON-RPC frame exceeds {MAX_FRAME_BYTES} bytes ({len})"),
        ));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let parsed: Value =
        serde_json::from_slice(&body).map_err(|err| IoError::new(ErrorKind::InvalidData, err))?;
    Ok(Some(parsed))
}

/// Converts a filesystem path into a `file://` URI string.
#[must_use]
pub fn path_to_file_uri(path: &Path) -> String {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let raw = abs.to_string_lossy();
    let mut out = String::from("file://");
    if !raw.starts_with('/') {
        out.push('/');
    }
    for ch in raw.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            _ => out.push(ch),
        }
    }
    out
}

/// Converts a `file://` URI back into a repo-relative path string when under
/// `repo_root`.
#[must_use]
pub fn file_uri_to_rel_path(uri: &str, repo_root: &Path) -> String {
    let stripped = uri.strip_prefix("file://").unwrap_or(uri);
    let decoded = percent_decode_uri_path(stripped);
    let path = Path::new(&decoded);
    let canon_root = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    let relative = path
        .strip_prefix(&canon_root)
        .or_else(|_| path.strip_prefix(repo_root))
        .ok()
        .map(|rel| rel.to_string_lossy().into_owned());
    relative.unwrap_or(decoded)
}

fn percent_decode_uri_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while let Some(&byte) = bytes.get(idx) {
        if byte == b'%'
            && let Some((hi, lo)) = bytes
                .get(idx + 1)
                .and_then(|&b| hex_nibble(b))
                .zip(bytes.get(idx + 2).and_then(|&b| hex_nibble(b)))
        {
            out.push((hi << 4) | lo);
            idx += 3;
            continue;
        }
        out.push(byte);
        idx += 1;
    }
    String::from_utf8(out)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
