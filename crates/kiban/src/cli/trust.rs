use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use kiban_core::trust::{TrustStore, default_trust_file};

use super::resolve_root;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrustAction {
    Grant,
    Revoke,
    Status,
    List,
}

pub(super) fn run_trust_cmd<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut root: Option<PathBuf> = None;
    let mut action = TrustAction::Grant;
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                if writeln!(
                    out,
                    "Usage: kiban trust [--dir <path>] [--revoke | --status | --list]"
                )
                .is_err()
                {
                    return ExitCode::FAILURE;
                }
                return ExitCode::SUCCESS;
            }
            "--revoke" => action = TrustAction::Revoke,
            "--status" => action = TrustAction::Status,
            "--list" => action = TrustAction::List,
            "--dir" => {
                if let Some(val) = iter.next() {
                    root = Some(PathBuf::from(val));
                } else {
                    let _ = writeln!(err, "kiban trust: --dir requires a value");
                    return ExitCode::from(2);
                }
            }
            other => {
                let _ = writeln!(err, "kiban trust: unknown option '{other}'");
                return ExitCode::from(2);
            }
        }
    }

    let Some(state_file) = default_trust_file() else {
        let _ = writeln!(err, "kiban trust: cannot resolve XDG_STATE_HOME or HOME");
        return ExitCode::FAILURE;
    };
    let mut store = TrustStore::load(&state_file);

    if action == TrustAction::List {
        for entry in store.roots() {
            if writeln!(out, "{entry}").is_err() {
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    let Some(repo_root) = resolve_root(root, "trust", err) else {
        return ExitCode::FAILURE;
    };

    match action {
        TrustAction::Status => {
            let label = if store.is_trusted(&repo_root) {
                "trusted"
            } else {
                "untrusted"
            };
            if writeln!(out, "{label}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        TrustAction::Grant => {
            let key = store.trust(&repo_root);
            if let Err(save_err) = store.save(&state_file) {
                let _ = writeln!(err, "kiban trust: {save_err}");
                return ExitCode::FAILURE;
            }
            if writeln!(out, "trusted {key}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        TrustAction::Revoke => {
            let removed = store.revoke(&repo_root);
            if let Err(save_err) = store.save(&state_file) {
                let _ = writeln!(err, "kiban trust: {save_err}");
                return ExitCode::FAILURE;
            }
            let status = if removed { "revoked" } else { "not trusted" };
            if writeln!(out, "{status} {}", repo_root.display()).is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        TrustAction::List => ExitCode::SUCCESS,
    }
}
