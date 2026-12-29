use std::{
    env, fs,
    io::{Error, ErrorKind},
    os::unix::net::UnixListener,
    path::Path,
    process, thread,
    time::Duration,
};

use unixd_os::{lock::LockError, private::PathError};

use super::{
    connect_trusted_unix_socket, current_uid, lock_error_to_kiban, path_error_to_kiban,
    verify_trusted_peer_uid,
};
use crate::error::KibanError;

fn io_error_category(err: &KibanError) -> Option<ErrorKind> {
    let KibanError::Io { path: _, source } = err else {
        return None;
    };
    Some(source.kind())
}

#[test]
fn maps_unixd_path_and_lock_errors() {
    let target = Path::new("/tmp/private.lock");
    assert_eq!(
        io_error_category(&path_error_to_kiban(target, PathError::UnsafePath)),
        Some(ErrorKind::PermissionDenied)
    );
    assert_eq!(
        io_error_category(&path_error_to_kiban(
            target,
            PathError::Io(Error::from(ErrorKind::NotFound))
        )),
        Some(ErrorKind::NotFound)
    );
    assert_eq!(
        io_error_category(&lock_error_to_kiban(target, LockError::UnsafePath)),
        Some(ErrorKind::PermissionDenied)
    );
    assert_eq!(
        io_error_category(&lock_error_to_kiban(target, LockError::AlreadyHeld)),
        Some(ErrorKind::WouldBlock)
    );
    assert_eq!(
        io_error_category(&lock_error_to_kiban(
            target,
            LockError::Io(Error::from(ErrorKind::Interrupted))
        )),
        Some(ErrorKind::Interrupted)
    );
}

#[test]
fn trusted_unix_socket_connect_verifies_peer_uid() {
    let target = Path::new("/tmp/trusted-peer-check.sock");
    assert!(verify_trusted_peer_uid(target, current_uid()).is_ok());
    let foreign_uid = if current_uid() == u32::MAX - 1 { u32::MAX - 2 } else { u32::MAX - 1 };
    let rejected = verify_trusted_peer_uid(target, foreign_uid)
        .expect_err("foreign peer uid must be rejected");
    assert_eq!(
        io_error_category(&rejected),
        Some(ErrorKind::PermissionDenied)
    );

    let sock_path = env::temp_dir().join(format!("kiban-peer-uid-{}.sock", process::id()));
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path).expect("bind local socket");
    let server = thread::spawn(move || {
        let _ = listener.accept();
    });
    let connected = connect_trusted_unix_socket(&sock_path, Some(Duration::from_secs(2)));
    let _ = fs::remove_file(&sock_path);
    let _ = server.join();
    assert!(
        connected.is_ok(),
        "own-uid unix listener must connect cleanly: {connected:?}"
    );
}
