//! Binary entrypoint for the `kiban` command-line tool.

use std::process::ExitCode;
use std::{env, io};

use kiban::cli;

fn main() -> ExitCode {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    cli::run(env::args(), &mut stdout, &mut stderr)
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use kiban::{VERSION, cli};

    #[test]
    fn prints_version() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = cli::run(["kiban".into(), "--version".into()], &mut out, &mut err);
        assert_eq!(code, ExitCode::SUCCESS, "--version must exit zero");
        assert!(err.is_empty(), "--version must write nothing to stderr");
        let text = String::from_utf8(out);
        let expected = format!("kiban {VERSION}\n");
        assert_eq!(
            text.as_deref(),
            Ok(expected.as_str()),
            "--version must print the crate version"
        );
    }
}
