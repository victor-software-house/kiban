//! Stdio-to-Unix-socket MCP bridge with default `dir` fill and root
//! confinement.

#[cfg(test)]
mod tests;

use std::{
    io::{self, BufRead, Cursor, Read, Write},
    path::{Path, PathBuf},
    str,
    sync::{Arc, Mutex, PoisonError},
};

use kiban_core::daemon_os::{SocketProbe, probe_socket};
use serde_json::{Map, Value};
use unixd_mcp::run_stdio_bridge;

use super::{McpDaemonConfig, McpDaemonError};

const REJECTED_CONFINED_DIR: &str = "\0dir-outside-server-root";

/// How [`DefaultDirReader`] rewrites `arguments.dir` on `tools/call` frames.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum BridgeScope {
    /// Fill missing `dir` and resolve relative paths against this base
    /// directory.
    DefaultDir(PathBuf),
    /// Confine all `tools/call` requests strictly within this canonical root.
    Confined(PathBuf),
}

/// Returns `true` when `socket_path` exists and accepts connections.
#[must_use]
pub fn is_daemon_socket_live(socket_path: &Path) -> bool {
    socket_path.exists() && matches!(probe_socket(socket_path), Ok(SocketProbe::Live))
}

#[derive(Clone, Default)]
struct ProbeSink(Arc<Mutex<Vec<u8>>>);

impl Write for ProbeSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Queries the running daemon's workspace scope and returns `true` only when
/// the daemon can serve `repo_root` without failing root confinement.
pub(crate) fn daemon_accepts_root(config: &McpDaemonConfig, repo_root: &Path) -> bool {
    let bridge = config.bridge_config("kiban");
    let payload = format!(
        "{}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"kiban/daemonScope","params":{}}"#
    );
    let sink = ProbeSink::default();
    let reply = run_stdio_bridge(&bridge, Cursor::new(payload), sink.clone())
        .ok()
        .and_then(|()| {
            let raw = sink
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            str::from_utf8(&raw)
                .ok()
                .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
                .and_then(|line| serde_json::from_str::<Value>(line).ok())
        });
    match reply
        .as_ref()
        .and_then(|val| val.get("result"))
        .and_then(|res| res.get("confinedRoot"))
    {
        Some(Value::Null) => true,
        Some(Value::String(root)) => {
            let confined = Path::new(root);
            let confined_canon = confined
                .canonicalize()
                .unwrap_or_else(|_| confined.to_path_buf());
            let target_canon = repo_root
                .canonicalize()
                .unwrap_or_else(|_| repo_root.to_path_buf());
            target_canon.starts_with(&confined_canon)
        }
        Some(Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) | None => {
            false
        }
    }
}

/// Bridges `stdin`/`stdout` JSON-RPC frames to the MCP daemon.
///
/// Fills `default_root` as `arguments.dir` on `tools/call` frames that omit
/// `dir` and resolves relative `dir` values against `default_root`.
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

/// Bridges `stdin`/`stdout` JSON-RPC frames to the MCP daemon while enforcing
/// repository confinement inside `confined_root`.
///
/// # Errors
///
/// Returns [`McpDaemonError::Bridge`] on read, connect, or frame errors.
pub(crate) fn bridge_stdio_confined(
    config: &McpDaemonConfig,
    confined_root: &Path,
) -> Result<(), McpDaemonError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let bridge = config.bridge_config("kiban");
    let canonical = confined_root
        .canonicalize()
        .unwrap_or_else(|_| confined_root.to_path_buf());
    let wrapped = DefaultDirReader::new(
        stdin.lock(),
        BridgeScope::Confined(canonical),
        bridge.limits.max_body_bytes,
    );
    Ok(run_stdio_bridge(&bridge, wrapped, stdout)?)
}

/// Bridges custom `reader`/`writer` streams to the MCP daemon.
///
/// Fills `default_root` on `tools/call` frames that omit `dir` and resolves
/// relative `dir` values against `default_root`.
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
        BridgeScope::DefaultDir(canonical),
        bridge.limits.max_body_bytes,
    );
    Ok(run_stdio_bridge(&bridge, wrapped, writer)?)
}

/// Line-based [`BufRead`] adapter normalizing `dir` on `tools/call` frames.
pub(crate) struct DefaultDirReader<R> {
    inner: R,
    scope: BridgeScope,
    max_parse_bytes: usize,
    raw_line: Vec<u8>,
    out_buf: Vec<u8>,
    pos: usize,
}

impl<R> DefaultDirReader<R> {
    pub(crate) const fn new(inner: R, scope: BridgeScope, max_parse_bytes: usize) -> Self {
        Self {
            inner,
            scope,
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
                &self.scope,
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
    scope: &BridgeScope,
    max_parse_bytes: usize,
    out: &mut Vec<u8>,
) {
    let has_newline = raw.ends_with(b"\n");
    let rewritten = (raw.len() <= max_parse_bytes)
        .then(|| str::from_utf8(raw).ok())
        .flatten()
        .and_then(|text| serde_json::from_str::<Value>(text.trim()).ok())
        .and_then(|mut val| rewrite_dir_in_call(&mut val, scope).then_some(val))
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

fn rewrite_dir_in_call(val: &mut Value, scope: &BridgeScope) -> bool {
    let Some(params) = val
        .as_object_mut()
        .filter(|obj| obj.get("method").and_then(Value::as_str) == Some("tools/call"))
        .and_then(|obj| obj.get_mut("params").and_then(Value::as_object_mut))
    else {
        return false;
    };
    if params.get("arguments").is_none_or(|args| !args.is_object()) {
        params.insert("arguments".to_owned(), Value::Object(Map::new()));
    }
    params
        .get_mut("arguments")
        .and_then(Value::as_object_mut)
        .is_some_and(|args_obj| {
            let Some(resolved) = resolve_bridge_dir(args_obj.get("dir"), scope) else {
                return false;
            };
            args_obj.insert("dir".to_owned(), Value::String(resolved));
            true
        })
}

fn resolve_bridge_dir(current: Option<&Value>, scope: &BridgeScope) -> Option<String> {
    match scope {
        BridgeScope::DefaultDir(base) => match current {
            None => Some(base.display().to_string()),
            Some(Value::String(raw)) if Path::new(raw).is_relative() => {
                Some(base.join(raw).display().to_string())
            }
            Some(_) => None,
        },
        BridgeScope::Confined(base) => match current {
            None => Some(base.display().to_string()),
            Some(Value::String(raw)) => {
                let raw_path = Path::new(raw);
                let candidate = if raw_path.is_absolute() {
                    raw_path.to_path_buf()
                } else {
                    base.join(raw_path)
                };
                let confined = candidate
                    .canonicalize()
                    .ok()
                    .filter(|canonical| canonical.starts_with(base))
                    .map_or_else(
                        || REJECTED_CONFINED_DIR.to_owned(),
                        |canonical| canonical.display().to_string(),
                    );
                Some(confined)
            }
            Some(_) => Some(REJECTED_CONFINED_DIR.to_owned()),
        },
    }
}
