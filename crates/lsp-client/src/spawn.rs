//! Safe child process launch for external language servers and probes.
//!
//! Strips loader vars unless set, retries busy binaries, caps wait time, and
//! reaps timed-out children.

use std::{
    collections::BTreeMap,
    io::{self, ErrorKind, Read as _},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const ETXTBSY_ATTEMPTS: usize = 50;
const ETXTBSY_DELAY: Duration = Duration::from_millis(20);
const POLL_SLICE: Duration = Duration::from_millis(10);
const DRAIN_GRACE: Duration = Duration::from_millis(200);
const MAX_CAPTURE_BYTES: usize = 16 * 1024;
const STRIPPED_INJECTION_VARS: &[&str] = &["LD_PRELOAD", "DYLD_INSERT_LIBRARIES"];

/// Spawns a stdio JSON-RPC server with busy retries and safe env rules.
pub(crate) fn spawn_stdio_hardened(
    program: &Path,
    args: &[String],
    cwd: &Path,
    extra_env: &BTreeMap<String, String>,
) -> io::Result<Child> {
    spawn_with_retries(|| {
        let mut cmd = hardened_command(program, extra_env);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd
    })
}

/// Runs a short probe with a hard wait cap and guaranteed child reap.
pub(crate) fn run_bounded_probe(program: &Path, arg: &str, timeout: Duration) -> bool {
    let empty_env = BTreeMap::new();
    let Ok(mut child) = spawn_with_retries(|| {
        let mut cmd = hardened_command(program, &empty_env);
        cmd.arg(arg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }) else {
        return false;
    };

    wait_bounded(&mut child, timeout).is_some_and(|status| status.success())
}

/// Runs a short lookup tool (such as `rustup which`) and returns trimmed
/// stdout if it finishes before `timeout`.
pub(crate) fn run_bounded_stdout(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    let empty_env = BTreeMap::new();
    let mut child = spawn_with_retries(|| {
        let mut cmd = hardened_command(program, &empty_env);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd
    })
    .ok()?;

    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    let _reader = thread::spawn(move || {
        let mut captured = 0usize;
        let mut scratch = [0u8; 1024];
        loop {
            match stdout.read(&mut scratch) {
                Ok(0) => break,
                Ok(read) => {
                    let take = MAX_CAPTURE_BYTES.saturating_sub(captured).min(read);
                    if take > 0
                        && let Some(chunk) = scratch.get(..take)
                    {
                        captured += take;
                        let _ = tx.send(chunk.to_vec());
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });

    let status = wait_bounded(&mut child, timeout)?;
    if !status.success() {
        return None;
    }
    let deadline = Instant::now() + DRAIN_GRACE;
    let mut buf = Vec::new();
    while let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        buf.extend_from_slice(&chunk);
    }
    let text = String::from_utf8_lossy(&buf).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn hardened_command(program: &Path, extra_env: &BTreeMap<String, String>) -> Command {
    let mut cmd = Command::new(program);
    for key in STRIPPED_INJECTION_VARS {
        if !extra_env.contains_key(*key) {
            cmd.env_remove(key);
        }
    }
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    cmd
}

fn spawn_with_retries(mut build: impl FnMut() -> Command) -> io::Result<Child> {
    let mut attempts = 0usize;
    loop {
        match build().spawn() {
            Ok(child) => return Ok(child),
            Err(err)
                if err.kind() == ErrorKind::ExecutableFileBusy && attempts < ETXTBSY_ATTEMPTS =>
            {
                attempts += 1;
                thread::sleep(ETXTBSY_DELAY);
            }
            Err(err) => return Err(err),
        }
    }
}

fn wait_bounded(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL_SLICE),
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
