use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use crate::lsp::{LspOptions, run_stdio};

pub(super) fn run_lsp_cmd<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut root_override: Option<PathBuf> = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                if writeln!(out, "Usage: kiban lsp [--dir <path>]").is_err() {
                    return ExitCode::FAILURE;
                }
                return ExitCode::SUCCESS;
            }
            "--dir" => {
                if let Some(val) = iter.next() {
                    root_override = Some(PathBuf::from(val));
                } else {
                    let _ = writeln!(err, "kiban lsp: --dir requires a value");
                    return ExitCode::from(2);
                }
            }
            other => {
                let _ = writeln!(err, "kiban lsp: unknown option '{other}'");
                return ExitCode::from(2);
            }
        }
    }

    let options = LspOptions {
        root_override,
        trust_file: None,
        cfg_cache_dir: None,
    };
    match run_stdio(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(lsp_err) => {
            let _ = writeln!(err, "kiban lsp: {lsp_err}");
            ExitCode::FAILURE
        }
    }
}
