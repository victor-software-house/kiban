use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use kiban_core::diagnostic::{Diagnostic, OutputFormat, write_diagnostics};
use kiban_core::error::KibanError;
use kiban_core::pack::BuiltinPackSource;
use kiban_core::plan::{Plan, Severity};
use kiban_engine::checks::commit_msg::{
    CommentHandling, CommitMsgConfig, validate_commit_message, validate_commit_message_with_mode,
};
use kiban_engine::hooks::{
    LockfileCaller, SecretScan, run_hook_head, run_hook_lockfile, run_hook_pushed,
};
use kiban_luau::sandbox::evaluate_plan;

use super::{resolve_root, write_pretty_json};

enum CommitMsgSource {
    File(PathBuf),
    Stdin,
    Rev(String),
}

struct CommitMsgInvocation {
    root: Option<PathBuf>,
    format: OutputFormat,
    source: CommitMsgSource,
}

enum ParsedCommitMsg {
    Help,
    Run(CommitMsgInvocation),
    UsageError(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HookTarget {
    Head,
    Pushed,
    Lockfile,
}

struct HookInvocation {
    target: HookTarget,
    root: Option<PathBuf>,
    format: OutputFormat,
    caller: LockfileCaller,
    secret_scan: SecretScan,
}

enum ParsedHook {
    Help,
    Run(HookInvocation),
    UsageError(String),
}

pub(super) fn load_optional_plan(repo_root: &Path) -> Result<Plan, KibanError> {
    if repo_root.join("kiban.luau").is_file() || repo_root.join(".kiban").is_dir() {
        evaluate_plan(repo_root, &BuiltinPackSource)
    } else {
        Ok(Plan::default())
    }
}

pub(super) fn run_commit_msg_cmd<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let invocation = match parse_commit_msg_args(args) {
        ParsedCommitMsg::Help => {
            if writeln!(
                out,
                "Usage: kiban commit-msg [--dir <path>] [--format terminal|github|json] (<file> | --stdin | --rev <rev-or-range>)"
            )
            .is_err()
            {
                return ExitCode::FAILURE;
            }
            return ExitCode::SUCCESS;
        }
        ParsedCommitMsg::UsageError(message) => {
            let _ = writeln!(err, "kiban commit-msg: {message}");
            return ExitCode::from(2);
        }
        ParsedCommitMsg::Run(inv) => inv,
    };

    let Some(repo_root) = resolve_root(invocation.root, "commit-msg", err) else {
        return ExitCode::FAILURE;
    };
    let plan = match load_optional_plan(&repo_root) {
        Ok(plan) => plan,
        Err(plan_err) => {
            let _ = writeln!(err, "kiban commit-msg: {plan_err}");
            return ExitCode::FAILURE;
        }
    };
    let config = match CommitMsgConfig::from_plan(&plan) {
        Ok(cfg) => cfg,
        Err(cfg_err) => {
            let _ = writeln!(err, "kiban commit-msg: {cfg_err}");
            return ExitCode::FAILURE;
        }
    };

    let diagnostics = match evaluate_commit_source(&repo_root, &invocation.source, &config) {
        Ok(diags) => diags,
        Err(eval_err) => {
            let _ = writeln!(err, "kiban commit-msg: {eval_err}");
            return ExitCode::FAILURE;
        }
    };

    emit_diagnostics("commit-msg", &diagnostics, invocation.format, out, err)
}

pub(super) fn run_hook_cmd<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let invocation = match parse_hook_args(args) {
        ParsedHook::Help => {
            if writeln!(
                out,
                "Usage: kiban hook <head|pushed|lockfile> [--dir <path>] [--format terminal|github|json] [--pre-push] [--no-gitleaks]"
            )
            .is_err()
            {
                return ExitCode::FAILURE;
            }
            return ExitCode::SUCCESS;
        }
        ParsedHook::UsageError(message) => {
            let _ = writeln!(err, "kiban hook: {message}");
            return ExitCode::from(2);
        }
        ParsedHook::Run(inv) => inv,
    };

    let Some(repo_root) = resolve_root(invocation.root, "hook", err) else {
        return ExitCode::FAILURE;
    };

    let stdin_text = match read_optional_stdin() {
        Ok(text) => text,
        Err(io_err) => {
            let _ = writeln!(err, "kiban hook: failed to read stdin: {io_err}");
            return ExitCode::FAILURE;
        }
    };

    let result = match invocation.target {
        HookTarget::Head => run_hook_head(&repo_root, &stdin_text),
        HookTarget::Pushed => match load_optional_plan(&repo_root) {
            Ok(plan) => run_hook_pushed(&repo_root, &plan, &stdin_text, invocation.secret_scan),
            Err(plan_err) => Err(plan_err),
        },
        HookTarget::Lockfile => run_hook_lockfile(&repo_root, invocation.caller, &stdin_text),
    };

    let diagnostics = match result {
        Ok(diags) => diags,
        Err(hook_err) => {
            let _ = writeln!(err, "kiban hook: {hook_err}");
            return ExitCode::FAILURE;
        }
    };

    emit_diagnostics("hook", &diagnostics, invocation.format, out, err)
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
        let out = run_git(repo_root, &["rev-list", "--topo-order", rev])?;
        out.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    } else {
        vec![run_git(repo_root, &["rev-parse", rev])?.trim().to_owned()]
    };

    let mut out = Vec::new();
    for sha in shas {
        let msg = run_git(repo_root, &["log", "-1", "--format=%B", &sha])?;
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

fn run_git(repo_root: &Path, args: &[&str]) -> Result<String, KibanError> {
    let output = Command::new("git")
        .current_dir(repo_root)
        .stdin(Stdio::null())
        .args(args)
        .output()
        .map_err(|err| KibanError::Eval(format!("failed to run git {}: {err}", args.join(" "))))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KibanError::Eval(format!(
            "git {} failed: {}",
            args.join(" "),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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

fn emit_diagnostics(
    cmd: &str,
    diagnostics: &[Diagnostic],
    format: OutputFormat,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    let write_code = if format == OutputFormat::Json {
        write_pretty_json(&diagnostics, cmd, out, err)
    } else if write_diagnostics(diagnostics, format, out).is_err() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    };
    if write_code != ExitCode::SUCCESS {
        return write_code;
    }
    if diagnostics
        .iter()
        .any(|diag| diag.severity == Severity::Error)
    {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn parse_commit_msg_args<I>(args: I) -> ParsedCommitMsg
where
    I: IntoIterator<Item = String>,
{
    let mut root: Option<PathBuf> = None;
    let mut format = OutputFormat::Terminal;
    let mut source: Option<CommitMsgSource> = None;
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return ParsedCommitMsg::Help,
            "--stdin" => source = Some(CommitMsgSource::Stdin),
            "--dir" => match iter.next() {
                Some(val) => root = Some(PathBuf::from(val)),
                None => return ParsedCommitMsg::UsageError("--dir requires a value".to_owned()),
            },
            "--rev" => match iter.next() {
                Some(val) => source = Some(CommitMsgSource::Rev(val)),
                None => return ParsedCommitMsg::UsageError("--rev requires a value".to_owned()),
            },
            "--format" => match iter.next() {
                Some(val) => match OutputFormat::parse(&val) {
                    Ok(parsed) => format = parsed,
                    Err(err) => return ParsedCommitMsg::UsageError(err.to_string()),
                },
                None => return ParsedCommitMsg::UsageError("--format requires a value".to_owned()),
            },
            other if other.starts_with('-') => {
                return ParsedCommitMsg::UsageError(format!("unknown option '{other}'"));
            }
            path => {
                if source.is_some() {
                    return ParsedCommitMsg::UsageError(
                        "provide only one commit message source".to_owned(),
                    );
                }
                source = Some(CommitMsgSource::File(PathBuf::from(path)));
            }
        }
    }

    let Some(source) = source else {
        return ParsedCommitMsg::UsageError("provide a message file, --stdin, or --rev".to_owned());
    };

    ParsedCommitMsg::Run(CommitMsgInvocation {
        root,
        format,
        source,
    })
}

fn parse_hook_args<I>(args: I) -> ParsedHook
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let target = match iter.next().as_deref() {
        None | Some("-h" | "--help" | "help") => return ParsedHook::Help,
        Some("head") => HookTarget::Head,
        Some("pushed") => HookTarget::Pushed,
        Some("lockfile") => HookTarget::Lockfile,
        Some(other) => return ParsedHook::UsageError(format!("unknown hook '{other}'")),
    };

    let mut root: Option<PathBuf> = None;
    let mut format = OutputFormat::Terminal;
    let mut caller = LockfileCaller::Hand;
    let mut secret_scan = SecretScan::Gitleaks;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return ParsedHook::Help,
            "--pre-push" => caller = LockfileCaller::PrePush,
            "--no-gitleaks" => secret_scan = SecretScan::Skip,
            "--dir" => match iter.next() {
                Some(val) => root = Some(PathBuf::from(val)),
                None => return ParsedHook::UsageError("--dir requires a value".to_owned()),
            },
            "--format" => match iter.next() {
                Some(val) => match OutputFormat::parse(&val) {
                    Ok(parsed) => format = parsed,
                    Err(err) => return ParsedHook::UsageError(err.to_string()),
                },
                None => return ParsedHook::UsageError("--format requires a value".to_owned()),
            },
            other => return ParsedHook::UsageError(format!("unknown option '{other}'")),
        }
    }

    ParsedHook::Run(HookInvocation {
        target,
        root,
        format,
        caller,
        secret_scan,
    })
}
