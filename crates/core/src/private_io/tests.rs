use std::io::{Error, ErrorKind};
use std::path::Path;

use unixd_os::lock::LockError;
use unixd_os::private::PathError;

use super::{lock_error_to_kiban, path_error_to_kiban};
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
