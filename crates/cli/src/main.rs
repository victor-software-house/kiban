//! Binary entrypoint for the `kiban` command-line tool.

use std::process::ExitCode;

use kiban::cli::{build_app, execute};

fn main() -> ExitCode {
    build_app().run(execute)
}
