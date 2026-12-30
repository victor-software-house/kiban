//! Socket setup, JSON-RPC framing, and `file://` URI helpers.

use std::{
    io::{self, BufRead, Error as IoError, ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    path::Path,
    time::Duration,
};

#[cfg(unix)]
use kiban_core::private_io::connect_trusted_unix_socket;
use kiban_core::{error::KibanError, fs_path::percent_decode};
use serde_json::Value;

/// Maximum accepted single JSON-RPC frame size (16 MiB).
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub(super) type StreamBundle = (
    Box<dyn Read + Send>,
    Box<dyn Write + Send>,
    Box<dyn FnOnce() + Send>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TcpHostPolicy {
    LoopbackOnly,
    AllowRemote,
}

#[cfg(unix)]
pub(super) fn connect_unix(
    server_id: &str,
    path: &str,
    timeout: Duration,
) -> Result<StreamBundle, KibanError> {
    let stream = connect_trusted_unix_socket(Path::new(path), Some(timeout)).map_err(|err| {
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
pub(super) fn connect_unix(
    server_id: &str,
    path: &str,
    _timeout: Duration,
) -> Result<StreamBundle, KibanError> {
    Err(KibanError::lsp(
        server_id,
        format!("unix sockets are not supported on this platform ({path})"),
    ))
}

pub(super) fn connect_tcp(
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
    let decoded = percent_decode(stripped).unwrap_or_else(|| stripped.to_owned());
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
