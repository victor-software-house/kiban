//! Full CLI surface snapshot suite (`--help`, `skill`, and `describe`) for
//! `kiban`.

use ctl_core::fixture::{SurfaceRunner, surface_snapshot_tests};
use kiban::cli::build_app;

surface_snapshot_tests! {
    app: build_app(),
    runner: SurfaceRunner::builder()
        .binary(env!("CARGO_BIN_EXE_kiban"))
        .redact_version(env!("CARGO_PKG_VERSION"))
        .build(),
}
