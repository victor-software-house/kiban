//! Full CLI surface snapshot suite (`--help`, `skill`, and `describe`) for
//! `kiban`.

use ctl_core::fixture::{SurfaceRunner, surface_snapshot_tests};
use kiban::cli::build_app;

use crate::common::KIBAN_BIN;

surface_snapshot_tests! {
    app: build_app(),
    runner: SurfaceRunner::builder()
        .binary(KIBAN_BIN)
        .redact_version(env!("CARGO_PKG_VERSION"))
        .build(),
}
