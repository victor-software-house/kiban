use std::fs;
use std::io::{self, IsTerminal as _, Read as _};
use std::path::{Path, PathBuf};

use anyhow::Result;
use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::pack::{CompositePackSource, PackSource};
use kiban_core::plan::Plan;
use kiban_engine::checks::commit_msg::{
    CommentHandling, CommitMsgConfig, validate_commit_message, validate_commit_message_with_mode,
};
use kiban_engine::hooks::{
    LockfileCaller, SecretScan, git_raw_stdout, run_hook_head, run_hook_lockfile, run_hook_pushed,
};
use kiban_luau::sandbox::evaluate_plan;

use super::args::{CommitMsgArgs, HookArgs, HookCommand};
use super::output::{CliOutput, DiagnosticsOutcome};
use super::{resolve_root, usage_error};

enum CommitMsgSource {
    File(PathBuf),
    Stdin,
    Rev(String),
}

pub(super) fn load_optional_plan(
    repo_root: &Path,
    pack_source: &dyn PackSource,
) -> Result<Plan, KibanError> {
    if repo_root.join("kiban.luau").is_file() || repo_root.join(".kiban").is_dir() {
        evaluate_plan(repo_root, pack_source)
    } else {
        Ok(Plan::default())
    }
}

pub(super) fn run_commit_msg_cmd(args: CommitMsgArgs) -> Result<CliOutput> {
    let source = if args.stdin {
        CommitMsgSource::Stdin
    } else if let Some(rev) = args.rev {
        CommitMsgSource::Rev(rev)
    } else if let Some(file) = args.file {
        CommitMsgSource::File(file)
    } else {
        return Err(usage_error("provide a message file, --stdin, or --rev"));
    };

    let repo_root = resolve_root(args.dir)?;
    let pack_source = CompositePackSource::for_repo(&repo_root);
    let plan = load_optional_plan(&repo_root, &pack_source)?;
    let config = CommitMsgConfig::from_plan(&plan)?;
    let diagnostics = evaluate_commit_source(&repo_root, &source, &config)?;

    Ok(CliOutput::Diagnostics(DiagnosticsOutcome { diagnostics }))
}

pub(super) fn run_hook_cmd(args: HookArgs) -> Result<CliOutput> {
    let diagnostics = match args.command {
        HookCommand::Head(common) => {
            let stdin_text = read_optional_stdin()?;
            let repo_root = resolve_root(common.dir)?;
            run_hook_head(&repo_root, &stdin_text)?
        }
        HookCommand::Pushed(pushed) => {
            let stdin_text = read_optional_stdin()?;
            let repo_root = resolve_root(pushed.dir)?;
            let pack_source = CompositePackSource::for_repo(&repo_root);
            let plan = load_optional_plan(&repo_root, &pack_source)?;
            let secret_scan =
                if pushed.no_gitleaks { SecretScan::Skip } else { SecretScan::Gitleaks };
            run_hook_pushed(&repo_root, &plan, &stdin_text, secret_scan)?
        }
        HookCommand::Lockfile(lockfile) => {
            let repo_root = resolve_root(lockfile.dir)?;
            let (caller, stdin_text) = if lockfile.pre_push {
                (LockfileCaller::PrePush, read_optional_stdin()?)
            } else {
                (LockfileCaller::Hand, String::new())
            };
            run_hook_lockfile(&repo_root, caller, &stdin_text)?
        }
    };

    Ok(CliOutput::Diagnostics(DiagnosticsOutcome { diagnostics }))
}

fn evaluate_commit_source(
    repo_root: &Path,
    source: &CommitMsgSource,
    config: &CommitMsgConfig,
) -> Result<Vec<Diagnostic>, KibanError> {
    match source {
        CommitMsgSource::File(path) => {
            let full = if path.is_absolute() { path.clone() } else { repo_root.join(path) };
            let raw = fs::read_to_string(&full).map_err(|err| KibanError::io(&full, err))?;
            let display = path.to_string_lossy().replace('\\', "/");
            Ok(validate_commit_message(&display, &raw, config))
        }
        CommitMsgSource::Stdin => {
            let mut raw = String::new();
            io::stdin()
                .read_to_string(&mut raw)
                .map_err(|err| KibanError::Eval(format!("failed to read stdin: {err}")))?;
            Ok(validate_commit_message("<stdin>", &raw, config))
        }
        CommitMsgSource::Rev(rev) => validate_git_revs(repo_root, rev, config),
    }
}

fn validate_git_revs(
    repo_root: &Path,
    rev: &str,
    config: &CommitMsgConfig,
) -> Result<Vec<Diagnostic>, KibanError> {
    let shas = if rev.contains("..") {
        let out = git_raw_stdout(repo_root, &["rev-list", "--topo-order", rev])?;
        out.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    } else {
        vec![
            git_raw_stdout(repo_root, &["rev-parse", rev])?
                .trim()
                .to_owned(),
        ]
    };

    let mut out = Vec::new();
    for sha in shas {
        let msg = git_raw_stdout(repo_root, &["log", "-1", "--format=%B", &sha])?;
        let short = &sha[..sha.len().min(7)];
        out.extend(validate_commit_message_with_mode(
            short,
            &msg,
            config,
            CommentHandling::Keep,
        ));
    }
    Ok(out)
}

fn read_optional_stdin() -> io::Result<String> {
    let mut stdin = io::stdin();
    if stdin.is_terminal() {
        return Ok(String::new());
    }
    let mut buf = String::new();
    stdin.read_to_string(&mut buf)?;
    Ok(buf)
}
