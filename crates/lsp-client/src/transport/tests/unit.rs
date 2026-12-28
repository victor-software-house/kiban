use std::{
    io::{self, BufReader, Cursor, Error as IoError, ErrorKind, Write},
    path::Path,
    time::Duration,
};

use kiban_core::error::KibanError;
use rstest::rstest;
use serde_json::json;

use crate::{
    config::ServerSpec,
    encoding::OffsetEncoding,
    transport::{
        LspConnection, file_uri_to_rel_path, path_to_file_uri, read_framed_json, write_framed_json,
    },
};

struct FailingWriter;

impl Write for FailingWriter {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(IoError::new(ErrorKind::BrokenPipe, "broken pipe"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn read_framed_json_handles_clean_eof_and_valid_frame() {
    let mut empty = BufReader::new(Cursor::new(Vec::<u8>::new()));
    let eof = read_framed_json(&mut empty).expect("clean eof returns Ok(None)");
    assert_eq!(eof, None, "empty stream yields None");

    let mut wire = Vec::new();
    let payload = json!({"jsonrpc": "2.0", "id": 7, "result": true});
    write_framed_json(&mut wire, &payload).expect("encode frame");
    let mut reader = BufReader::new(Cursor::new(wire));
    assert_eq!(
        read_framed_json(&mut reader).expect("decode frame"),
        Some(payload),
        "decoded frame matches payload"
    );
}

#[rstest]
#[case::eof_mid_headers(
    b"Content-Length: 10\r\n".as_slice(),
    ErrorKind::UnexpectedEof,
    "EOF while reading JSON-RPC headers"
)]
#[case::invalid_content_length(
    b"Content-Length: nope\r\n\r\n".as_slice(),
    ErrorKind::InvalidData,
    "invalid Content-Length header"
)]
#[case::missing_content_length(
    b"Content-Type: application/json\r\n\r\n".as_slice(),
    ErrorKind::InvalidData,
    "missing Content-Length header in JSON-RPC frame"
)]
#[case::oversized_frame(
    b"Content-Length: 99999999\r\n\r\n".as_slice(),
    ErrorKind::InvalidData,
    "JSON-RPC frame exceeds"
)]
#[case::invalid_json_body(
    b"Content-Length: 3\r\n\r\n{{{".as_slice(),
    ErrorKind::InvalidData,
    "key must be a string"
)]
fn read_framed_json_rejects_malformed_frames(
    #[case] raw: &[u8],
    #[case] expected_kind: ErrorKind,
    #[case] expected_prefix: &str,
) {
    let mut reader = BufReader::new(Cursor::new(raw));
    let err = read_framed_json(&mut reader).expect_err("malformed frame must fail");
    assert_eq!(err.kind(), expected_kind, "io error kind");
    assert!(
        err.to_string().starts_with(expected_prefix),
        "expected prefix {expected_prefix:?}, got {err}"
    );
}

#[test]
fn connect_socket_and_spawn_stdio_report_structured_errors() {
    let spec = ServerSpec::new("test-lsp", &["rust"], "test-lsp", &[], &[]);
    let root = Path::new("/tmp");

    let bad_scheme = LspConnection::connect_socket(&spec, "http://127.0.0.1:9999", root)
        .expect_err("unsupported scheme must fail");
    let KibanError::Lsp { server, detail } = bad_scheme else {
        panic!("expected Lsp error for scheme, got {bad_scheme:?}");
    };
    assert_eq!(server, "test-lsp", "server id");
    assert_eq!(
        detail, r#"unsupported socket endpoint "http://127.0.0.1:9999""#,
        "unsupported scheme detail"
    );

    let bad_addr = LspConnection::connect_socket(&spec, "tcp://not-a-socket-addr", root)
        .expect_err("invalid tcp addr must fail");
    let KibanError::Lsp { server, detail } = bad_addr else {
        panic!("expected Lsp error for addr, got {bad_addr:?}");
    };
    assert_eq!(server, "test-lsp", "server id");
    assert!(
        detail.starts_with("invalid tcp socket address `not-a-socket-addr`"),
        "invalid tcp address detail: {detail}"
    );

    let missing_bin = Path::new("/nonexistent/kiban-missing-lsp-binary");
    let spawn_err =
        LspConnection::spawn_stdio(&spec, missing_bin, root).expect_err("missing binary must fail");
    let KibanError::Io { path, source: _ } = spawn_err else {
        panic!("expected Io error for missing binary, got {spawn_err:?}");
    };
    assert_eq!(path, missing_bin, "missing binary path");
}

#[test]
fn connection_streams_surface_write_read_disconnect_and_zero_timeout_errors() {
    let mut failing = LspConnection::from_streams(
        "mock".to_owned(),
        Box::new(Cursor::new(Vec::<u8>::new())),
        Box::new(FailingWriter),
        None,
        None,
        Duration::from_millis(50),
    );
    assert_eq!(failing.server_id(), "mock", "server_id getter");
    assert_eq!(
        failing.offset_encoding(),
        OffsetEncoding::Utf16,
        "default offset encoding"
    );
    assert!(
        format!("{failing:?}").starts_with("LspConnection"),
        "Debug impl formats struct name"
    );

    let notify_err = failing
        .notify("initialized", &json!({}))
        .expect_err("failing writer rejects notify");
    let KibanError::Lsp { server, detail } = notify_err else {
        panic!("expected Lsp error on notify, got {notify_err:?}");
    };
    assert_eq!(server, "mock", "notify server");
    assert_eq!(detail, "notify failed: broken pipe", "notify detail");

    let write_err = failing
        .request("hover", &json!({}))
        .expect_err("failing writer rejects request");
    let KibanError::Lsp { server, detail } = write_err else {
        panic!("expected Lsp error on write, got {write_err:?}");
    };
    assert_eq!(server, "mock", "write server");
    assert_eq!(
        detail, "write failed for `hover`: broken pipe",
        "write detail"
    );

    let mut disconnected = LspConnection::from_streams(
        "mock".to_owned(),
        Box::new(Cursor::new(Vec::<u8>::new())),
        Box::new(Vec::<u8>::new()),
        None,
        None,
        Duration::from_millis(50),
    );
    let zero_timeout = disconnected
        .request_with_timeout("hover", &json!({}), Duration::ZERO)
        .expect_err("zero timeout expires immediately");
    let KibanError::Lsp { server, detail } = zero_timeout else {
        panic!("expected Lsp error on zero timeout, got {zero_timeout:?}");
    };
    assert_eq!(server, "mock", "timeout server");
    assert_eq!(
        detail, "timed out after 0 ms waiting for `hover`",
        "zero timeout detail"
    );

    let closed = disconnected
        .request("hover", &json!({}))
        .expect_err("closed reader returns disconnect error");
    let KibanError::Lsp { server, detail } = closed else {
        panic!("expected Lsp error on disconnect, got {closed:?}");
    };
    assert_eq!(server, "mock", "disconnect server");
    assert_eq!(detail, "closed connection during `hover`", "closed detail");

    let mut bad_frame = LspConnection::from_streams(
        "mock".to_owned(),
        Box::new(Cursor::new(b"Content-Length: nope\r\n\r\n".to_vec())),
        Box::new(Vec::<u8>::new()),
        None,
        None,
        Duration::from_millis(100),
    );
    let read_err = bad_frame
        .request("hover", &json!({}))
        .expect_err("malformed frame returns read error");
    let KibanError::Lsp { server, detail } = read_err else {
        panic!("expected Lsp error on bad frame, got {read_err:?}");
    };
    assert_eq!(server, "mock", "read err server");
    assert!(
        detail.starts_with("read error during `hover`:"),
        "read error detail: {detail}"
    );
}

#[test]
fn file_uri_helpers_encode_and_decode_special_characters() {
    let encoded = path_to_file_uri(Path::new("/tmp/a b%c#d?e.rs"));
    assert_eq!(
        encoded, "file:///tmp/a%20b%25c%23d%3Fe.rs",
        "special URI characters percent-encoded"
    );

    let rel_encoded = path_to_file_uri(Path::new("rel/file.rs"));
    assert_eq!(
        rel_encoded, "file:///rel/file.rs",
        "relative path gains leading slash"
    );

    let root = Path::new("/nonexistent/repo-root");
    assert_eq!(
        file_uri_to_rel_path("file:///nonexistent/repo-root/src/a%20b.rs", root),
        "src/a b.rs",
        "strip_prefix against raw repo_root decodes spaces"
    );
    assert_eq!(
        file_uri_to_rel_path("file:///elsewhere/c%23d%3Fe%25.rs", root),
        "/elsewhere/c#d?e%.rs",
        "outside-root URI returns decoded absolute path"
    );
}
