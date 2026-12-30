//! Private temp staging and SHA-256 verification for native grammars.

use std::{
    collections::hash_map::RandomState,
    env,
    fs::{self, DirBuilder, File, Metadata, OpenOptions},
    hash::BuildHasher as _,
    io::{Error as IoError, ErrorKind, Result as IoResult},
    path::{Path, PathBuf},
    process,
    sync::{
        Once,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use kiban_core::{diagnostic::Diagnostic, plan::Severity};

use super::{
    CONFIG_DIAG_PATH, CONFIG_DIAG_SPAN, DYNAMIC_GRAMMAR_HASH_RULE, sha256::copy_and_hash_hex,
};

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);
static STAGE_SWEEP_ONCE: Once = Once::new();
const STAGE_DIR_PREFIX: &str = "kiban-grammars-";
const STALE_STAGE_MAX_AGE: Duration = Duration::from_secs(3600);
const STALE_STAGE_SWEEP_LIMIT: usize = 64;

/// Private temp folder and staged shared library removed on drop.
pub(super) struct StagedLibrary {
    pub(super) dir: PathBuf,
    pub(super) file: PathBuf,
    #[cfg(not(unix))]
    keep_loaded: bool,
}

impl StagedLibrary {
    #[cfg(unix)]
    pub(super) fn finish_after_load(self) {
        drop(self);
    }

    #[cfg(not(unix))]
    pub(super) fn finish_after_load(mut self) {
        self.keep_loaded = true;
        drop(self);
    }
}

impl Drop for StagedLibrary {
    fn drop(&mut self) {
        #[cfg(not(unix))]
        if self.keep_loaded {
            return;
        }
        let _ = fs::remove_file(&self.file);
        let _ = fs::remove_dir(&self.dir);
    }
}

/// Copies `source_path` into a private `0700` folder and checks its hash.
pub(super) fn stage_verified_library(
    lang_id: &str,
    source_path: &Path,
    expected: &str,
) -> Result<StagedLibrary, Option<Box<Diagnostic>>> {
    let stage_dir = create_private_stage_dir()
        .map_err(|err| Some(hash_io_diagnostic(lang_id, source_path, &err)))?;
    let ext = source_path
        .extension()
        .and_then(|val| val.to_str())
        .unwrap_or("bin");
    let staged = StagedLibrary {
        file: stage_dir.join(format!("{lang_id}.{ext}")),
        dir: stage_dir,
        #[cfg(not(unix))]
        keep_loaded: false,
    };

    let actual = copy_source_to_stage(source_path, &staged.file)
        .map_err(|err| Some(hash_io_diagnostic(lang_id, source_path, &err)))?;

    if !actual.eq_ignore_ascii_case(expected) {
        return Err(Some(Box::new(
            Diagnostic::builder()
                .rule_id(DYNAMIC_GRAMMAR_HASH_RULE)
                .path(CONFIG_DIAG_PATH)
                .span(CONFIG_DIAG_SPAN)
                .severity(Severity::Error)
                .message(format!(
                    "dynamic grammar `{lang_id}` sha256 mismatch for `{}`: expected {expected}, got {actual}",
                    source_path.display()
                ))
                .note("Update `sha256` in `.kiban/init.luau` or verify the library binary before loading.")
                .build(),
        )));
    }
    Ok(staged)
}

fn copy_source_to_stage(source_path: &Path, staged_path: &Path) -> IoResult<String> {
    let mut src = File::open(source_path)?;
    let mut dst = create_private_stage_file(staged_path)?;
    copy_and_hash_hex(&mut src, &mut dst)
}

fn create_private_stage_dir() -> IoResult<PathBuf> {
    let base = env::temp_dir();
    let pid = process::id();
    STAGE_SWEEP_ONCE.call_once(|| {
        sweep_stale_stage_dirs_in(&base, pid, STALE_STAGE_MAX_AGE, STALE_STAGE_SWEEP_LIMIT);
    });
    for _ in 0..32 {
        let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let nonce = RandomState::new().hash_one((pid, seq, SystemTime::now()));
        let dir = base.join(format!("{STAGE_DIR_PREFIX}{pid}-{seq}-{nonce:016x}"));
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(IoError::new(
        ErrorKind::AlreadyExists,
        "failed to allocate unique private grammar staging directory",
    ))
}

pub(super) fn sweep_stale_stage_dirs_in(
    base: &Path,
    current_pid: u32,
    max_age: Duration,
    limit: usize,
) -> usize {
    let Ok(entries) = fs::read_dir(base) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        if removed >= limit {
            break;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(owner_pid) = parse_stage_dir_pid(name_str) else {
            continue;
        };
        if owner_pid == current_pid {
            continue;
        }
        let is_stale = entry
            .metadata()
            .ok()
            .filter(Metadata::is_dir)
            .and_then(|meta| meta.modified().ok())
            .and_then(|mtime| now.duration_since(mtime).ok())
            .is_some_and(|age| age >= max_age);
        if is_stale && fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn parse_stage_dir_pid(dir_name: &str) -> Option<u32> {
    let rest = dir_name.strip_prefix(STAGE_DIR_PREFIX)?;
    let (pid_str, _) = rest.split_once('-')?;
    pid_str.parse::<u32>().ok()
}

fn create_private_stage_file(path: &Path) -> IoResult<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o700);
    }
    opts.open(path)
}

fn hash_io_diagnostic(lang_id: &str, path: &Path, err: &IoError) -> Box<Diagnostic> {
    Box::new(
        Diagnostic::builder()
            .rule_id(DYNAMIC_GRAMMAR_HASH_RULE)
            .path(CONFIG_DIAG_PATH)
            .span(CONFIG_DIAG_SPAN)
            .severity(Severity::Error)
            .message(format!(
                "dynamic grammar `{lang_id}` failed to read `{}` for sha256 verification: {err}",
                path.display()
            ))
            .build(),
    )
}
