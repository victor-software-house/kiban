use std::io::{Error, ErrorKind};
use std::path::Path;

use unixd_os::lock::LockError;
use unixd_os::private::PathError;

use super::{lock_error_to_kiban, path_error_to_kiban};
use crate::error::KibanError;

fn expect_io_error(err: &KibanError) -> ErrorKind {
    let KibanError::Io { path: _, source } = err else {
        panic!("expected KibanError::Io, got {err:?}");
    };
    source.kind()
}

#[test]
fn maps_unixd_path_and_lock_errors() {
    let target = Path::new("/tmp/private.lock");
    assert_eq!(
        expect_io_error(&path_error_to_kiban(target, PathError::UnsafePath)),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        expect_io_error(&path_error_to_kiban(
            target,
            PathError::Io(Error::from(ErrorKind::NotFound))
        )),
        ErrorKind::NotFound
    );
    assert_eq!(
        expect_io_error(&lock_error_to_kiban(target, LockError::UnsafePath)),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        expect_io_error(&lock_error_to_kiban(target, LockError::AlreadyHeld)),
        ErrorKind::WouldBlock
    );
    assert_eq!(
        expect_io_error(&lock_error_to_kiban(
            target,
            LockError::Io(Error::from(ErrorKind::Interrupted))
        )),
        ErrorKind::Interrupted
    );
}
