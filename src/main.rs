//! CLI entrypoint for `kiban`.

use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

fn run<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _program = iter.next();
    match iter.next().as_deref() {
        None | Some("-h" | "--help" | "help") => {
            if writeln!(out, "Usage: kiban [--version | --help]").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Some("-V" | "--version" | "version") => {
            if writeln!(out, "{}", kiban::version_line()).is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Some(other) => {
            let _ = writeln!(err, "kiban: unknown command '{other}'");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    run(env::args(), &mut stdout, &mut stderr)
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use super::run;

    #[test]
    fn prints_version() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(["kiban".into(), "--version".into()], &mut out, &mut err);
        assert_eq!(code, ExitCode::SUCCESS, "--version must exit zero");
        assert!(err.is_empty(), "--version must write nothing to stderr");
        let text = String::from_utf8(out);
        let expected = format!("kiban {}\n", kiban::VERSION);
        assert_eq!(
            text.as_deref(),
            Ok(expected.as_str()),
            "--version must print the crate version"
        );
    }
}
