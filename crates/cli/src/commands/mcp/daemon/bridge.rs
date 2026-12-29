//! Stdio-to-Unix-socket MCP bridge with default `dir` fill for user daemons.

#[cfg(test)]
mod tests;

use std::{
    io::{self, BufRead, Read, Write},
    path::Path,
    str,
};

use kiban_core::daemon_os::{SocketProbe, probe_socket};
use serde_json::{Map, Value};
use unixd_mcp::run_stdio_bridge;

use super::{McpDaemonConfig, McpDaemonError};

/// Returns `true` when `socket_path` exists and accepts connections.
#[must_use]
pub fn is_daemon_socket_live(socket_path: &Path) -> bool {
    socket_path.exists() && matches!(probe_socket(socket_path), Ok(SocketProbe::Live))
}

/// Bridges `stdin`/`stdout` JSON-RPC frames to the MCP daemon.
///
/// Fills `default_root` as `arguments.dir` on `tools/call` frames that omit
/// `dir`.
///
/// # Errors
///
/// Returns [`McpDaemonError::Bridge`] on read, connect, or frame errors.
pub fn bridge_stdio_with_default_dir(
    config: &McpDaemonConfig,
    default_root: &Path,
) -> Result<(), McpDaemonError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    bridge_stdio_io_with_default_dir(config, default_root, stdin.lock(), stdout)
}

/// Bridges custom `reader`/`writer` streams to the MCP daemon.
///
/// Fills `default_root` on `tools/call` frames that omit `dir`.
///
/// # Errors
///
/// Returns [`McpDaemonError::Bridge`] on read, connect, write, or frame errors.
pub fn bridge_stdio_io_with_default_dir<R: BufRead, W: Write + Send + 'static>(
    config: &McpDaemonConfig,
    default_root: &Path,
    reader: R,
    writer: W,
) -> Result<(), McpDaemonError> {
    let bridge = config.bridge_config("kiban");
    let canonical = default_root
        .canonicalize()
        .unwrap_or_else(|_| default_root.to_path_buf());
    let wrapped = DefaultDirReader::new(
        reader,
        canonical.display().to_string(),
        bridge.limits.max_body_bytes,
    );
    Ok(run_stdio_bridge(&bridge, wrapped, writer)?)
}

/// Line-based [`BufRead`] adapter filling `dir` on `tools/call` frames.
pub(crate) struct DefaultDirReader<R> {
    inner: R,
    default_dir: String,
    max_parse_bytes: usize,
    raw_line: Vec<u8>,
    out_buf: Vec<u8>,
    pos: usize,
}

impl<R> DefaultDirReader<R> {
    pub(crate) const fn new(inner: R, default_dir: String, max_parse_bytes: usize) -> Self {
        Self {
            inner,
            default_dir,
            max_parse_bytes,
            raw_line: Vec::new(),
            out_buf: Vec::new(),
            pos: 0,
        }
    }
}

impl<R: BufRead> Read for DefaultDirReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let count = available.len().min(buf.len());
        if let (Some(src), Some(dst)) = (available.get(..count), buf.get_mut(..count)) {
            dst.copy_from_slice(src);
        }
        self.consume(count);
        Ok(count)
    }
}

impl<R: BufRead> BufRead for DefaultDirReader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.pos < self.out_buf.len() {
            return Ok(self.out_buf.get(self.pos..).unwrap_or_default());
        }
        self.out_buf.clear();
        self.pos = 0;
        self.raw_line.clear();
        let read = self.inner.read_until(b'\n', &mut self.raw_line)?;
        if read > 0 {
            rewrite_tools_call_dir(
                &self.raw_line,
                &self.default_dir,
                self.max_parse_bytes,
                &mut self.out_buf,
            );
        }
        Ok(self.out_buf.as_slice())
    }

    fn consume(&mut self, amount: usize) {
        self.pos = self.pos.saturating_add(amount).min(self.out_buf.len());
    }
}

fn rewrite_tools_call_dir(
    raw: &[u8],
    default_dir: &str,
    max_parse_bytes: usize,
    out: &mut Vec<u8>,
) {
    let has_newline = raw.ends_with(b"\n");
    let rewritten = (raw.len() <= max_parse_bytes)
        .then(|| str::from_utf8(raw).ok())
        .flatten()
        .and_then(|text| serde_json::from_str::<Value>(text.trim()).ok())
        .and_then(|mut val| inject_default_dir_into_call(&mut val, default_dir).then_some(val))
        .and_then(|val| serde_json::to_vec(&val).ok());
    match rewritten {
        Some(mut bytes) => {
            if has_newline {
                bytes.push(b'\n');
            }
            out.extend_from_slice(&bytes);
        }
        None => out.extend_from_slice(raw),
    }
}

fn inject_default_dir_into_call(val: &mut Value, default_dir: &str) -> bool {
    val.as_object_mut()
        .filter(|obj| obj.get("method").and_then(Value::as_str) == Some("tools/call"))
        .and_then(|obj| obj.get_mut("params").and_then(Value::as_object_mut))
        .and_then(|params| {
            params
                .entry("arguments")
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
        })
        .is_some_and(|args_obj| {
            let resolved = match args_obj.get("dir") {
                None => default_dir.to_owned(),
                Some(Value::String(raw)) if Path::new(raw).is_relative() => {
                    Path::new(default_dir).join(raw).display().to_string()
                }
                Some(_) => return false,
            };
            args_obj.insert("dir".to_owned(), Value::String(resolved));
            true
        })
}
