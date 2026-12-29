//! Remote BLAKE3 cache backends (`file://` and HTTP via platform `curl`).

use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{self, Command, Stdio},
};

use kiban_core::{
    cache::{
        CacheMode, CacheSource, EvalCache, RemoteCache, RemoteCacheConfig, RemoteCacheWrite,
        default_cache_file,
    },
    error::KibanError,
    fs_path::percent_decode,
    plan::Plan,
    private_io::ParentDirPolicy,
};
use tempfile::NamedTempFile;

use super::{CacheState, CheckOptions};
use crate::files::FileScope;

const MAX_REMOTE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_REMOTE_CACHE_BYTES_STR: &str = "67108864";

pub(super) struct CacheTarget {
    pub path: PathBuf,
    pub policy: ParentDirPolicy,
}

pub(super) struct CheckCacheHandles {
    pub target: Option<CacheTarget>,
    pub remote: Option<Box<dyn RemoteCache>>,
    pub cache: EvalCache,
    pub source: CacheSource,
}

pub(super) fn open_check_cache(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
) -> CheckCacheHandles {
    let target = resolve_cache_target(repo_root, options);
    let remote = (options.cache_mode == CacheMode::Enabled)
        .then(|| options.remote_cache.as_ref().and_then(open_remote_cache))
        .flatten();
    let signing_key = options
        .remote_cache
        .as_ref()
        .map(|cfg| cfg.signing_key.as_str())
        .filter(|key| !key.trim().is_empty());
    let (cache, source) = load_eval_cache(
        target.as_ref().map(|entry| entry.path.as_path()),
        remote.as_deref(),
        &plan.config_digest,
        signing_key,
    );
    CheckCacheHandles {
        target,
        remote,
        cache,
        source,
    }
}

fn resolve_cache_target(repo_root: &Path, options: &CheckOptions) -> Option<CacheTarget> {
    match options.cache_mode {
        CacheMode::Enabled => options
            .cache_file
            .clone()
            .map(|path| CacheTarget {
                path,
                policy: ParentDirPolicy::PreserveExisting,
            })
            .or_else(|| {
                default_cache_file(repo_root).map(|path| CacheTarget {
                    path,
                    policy: ParentDirPolicy::EnforcePrivate,
                })
            }),
        CacheMode::Disabled => None,
    }
}

pub(super) fn load_eval_cache(
    cache_path: Option<&Path>,
    remote: Option<&dyn RemoteCache>,
    config_digest: &str,
    signing_key: Option<&str>,
) -> (EvalCache, CacheSource) {
    let local = cache_path.map_or_else(
        || EvalCache::new(config_digest),
        |path| EvalCache::load(path, config_digest),
    );
    if !local.is_empty() {
        (local, CacheSource::Local)
    } else if let Some(backend) = remote
        && let Some(secret) = signing_key
        && let Some(bytes) = backend.get(&local.remote_key())
        && let Some(hydrated) = EvalCache::decode_authenticated(&bytes, config_digest, secret)
        && !hydrated.is_empty()
    {
        (hydrated, CacheSource::Remote)
    } else {
        (local, CacheSource::Cold)
    }
}

pub(super) fn save_cache_if_needed(
    cache_target: Option<&CacheTarget>,
    remote: Option<&dyn RemoteCache>,
    cache: &mut EvalCache,
    options: &CheckOptions,
    live_paths: &BTreeSet<String>,
    cache_state: CacheState,
    cache_source: CacheSource,
) -> Result<(), KibanError> {
    if !matches!(options.scope, FileScope::All) {
        return Ok(());
    }
    let pruned = if options.selectors.is_empty() { cache.retain_paths(live_paths) } else { 0 };
    let local_dirty =
        cache_state == CacheState::Dirty || pruned > 0 || cache_source == CacheSource::Remote;
    if let Some(target) = cache_target
        && local_dirty
    {
        cache.save_with_policy(&target.path, target.policy)?;
    }

    let remote_write = options
        .remote_cache
        .as_ref()
        .is_some_and(|cfg| cfg.write == RemoteCacheWrite::ReadWrite);
    let signing_key = options
        .remote_cache
        .as_ref()
        .map(|cfg| cfg.signing_key.as_str())
        .filter(|key| !key.trim().is_empty());
    let should_upload = remote_write
        && options.selectors.is_empty()
        && !cache.is_empty()
        && (cache_state == CacheState::Dirty
            || pruned > 0
            || cache_source == CacheSource::Cold
            || (cache_source == CacheSource::Local
                && remote.is_some_and(|backend| !backend.exists(&cache.remote_key()))));
    if should_upload
        && let Some(backend) = remote
        && let Some(secret) = signing_key
        && let Ok(encoded) = cache.encode_authenticated(secret)
    {
        backend.put(&cache.remote_key(), &encoded);
    }
    Ok(())
}

/// Builds a [`RemoteCache`] backend from `config`, or `None` when the URL is
/// invalid or the signing key is missing.
#[must_use]
pub(super) fn open_remote_cache(config: &RemoteCacheConfig) -> Option<Box<dyn RemoteCache>> {
    if config.signing_key.trim().is_empty() {
        return None;
    }
    match config.endpoint.trim() {
        endpoint if endpoint.starts_with("file://") => {
            let root = parse_file_url(endpoint)?;
            Some(Box::new(FileRemoteCache { root }))
        }
        endpoint if endpoint.starts_with("https://") || endpoint.starts_with("http://") => {
            Some(Box::new(CurlRemoteCache {
                base_url: endpoint.trim_end_matches('/').to_owned(),
                token: config.token.clone(),
                timeout_ms: config.timeout_ms.max(100),
            }))
        }
        _ => None,
    }
}

fn parse_file_url(endpoint: &str) -> Option<PathBuf> {
    let rest = endpoint.strip_prefix("file://")?;
    let raw = if let Some(local) = rest.strip_prefix("localhost")
        && local.starts_with('/')
    {
        local
    } else if rest.starts_with('/') || is_windows_drive_prefix(rest) {
        rest
    } else {
        return None;
    };
    if raw.len() <= 1 {
        return None;
    }
    let decoded = percent_decode(raw)?;
    let normalized = decoded
        .strip_prefix('/')
        .filter(|tail| is_windows_drive_prefix(tail))
        .unwrap_or(decoded.as_str());
    Some(PathBuf::from(normalized))
}

fn is_windows_drive_prefix(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()
    )
}

#[derive(Debug)]
struct FileRemoteCache {
    root: PathBuf,
}

impl FileRemoteCache {
    fn resolve_key(&self, key: &str) -> Option<PathBuf> {
        let rel = Path::new(key);
        if !rel
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return None;
        }
        Some(self.root.join(rel))
    }
}

impl RemoteCache for FileRemoteCache {
    fn exists(&self, key: &str) -> bool {
        self.resolve_key(key).is_some_and(|target| target.is_file())
    }

    fn get(&self, key: &str) -> Option<Vec<u8>> {
        let target = self.resolve_key(key)?;
        let meta = fs::metadata(&target).ok()?;
        let max_u64 = u64::try_from(MAX_REMOTE_CACHE_BYTES).ok()?;
        if meta.len() > max_u64 {
            return None;
        }
        fs::read(target).ok()
    }

    fn put(&self, key: &str, bytes: &[u8]) {
        let Some(target) = self.resolve_key(key).filter(|target| {
            target
                .parent()
                .is_none_or(|parent| fs::create_dir_all(parent).is_ok())
        }) else {
            return;
        };
        let tmp_name = format!(
            ".{}.tmp.{}",
            target
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("cache"),
            process::id()
        );
        let tmp_path = target.with_file_name(tmp_name);
        if fs::write(&tmp_path, bytes).is_ok() && fs::rename(&tmp_path, &target).is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
    }
}

#[derive(Debug)]
struct CurlRemoteCache {
    base_url: String,
    token: Option<String>,
    timeout_ms: u64,
}

impl CurlRemoteCache {
    fn timeout_secs_str(&self) -> String {
        let secs = self.timeout_ms / 1_000;
        let millis = self.timeout_ms % 1_000;
        format!("{secs}.{millis:03}")
    }

    fn write_auth_config(&self) -> Option<NamedTempFile> {
        let token = self
            .token
            .as_deref()
            .filter(|t| !t.is_empty() && !t.contains(['\r', '\n']))?;
        let mut file = NamedTempFile::new().ok()?;
        #[cfg(unix)]
        {
            use std::{fs::Permissions, os::unix::fs::PermissionsExt};
            let _ = file
                .as_file()
                .set_permissions(Permissions::from_mode(0o600));
        }
        let escaped = token.replace('\\', r"\\").replace('"', r#"\""#);
        writeln!(file, r#"header = "Authorization: Bearer {escaped}""#).ok()?;
        let _ = file.flush();
        Some(file)
    }
}

impl RemoteCache for CurlRemoteCache {
    fn exists(&self, key: &str) -> bool {
        let url = format!("{}/{key}", self.base_url);
        let auth_cfg = self.write_auth_config();
        let mut cmd = Command::new("curl");
        cmd.args([
            "-fsSI",
            "--max-time",
            &self.timeout_secs_str(),
            "--connect-timeout",
            "2",
        ]);
        if let Some(cfg) = &auth_cfg {
            cmd.arg("-K").arg(cfg.path());
        }
        cmd.arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    fn get(&self, key: &str) -> Option<Vec<u8>> {
        let url = format!("{}/{key}", self.base_url);
        let auth_cfg = self.write_auth_config();
        let mut cmd = Command::new("curl");
        cmd.args([
            "-fsSL",
            "--max-filesize",
            MAX_REMOTE_CACHE_BYTES_STR,
            "--max-time",
            &self.timeout_secs_str(),
            "--connect-timeout",
            "2",
        ]);
        if let Some(cfg) = &auth_cfg {
            cmd.arg("-K").arg(cfg.path());
        }
        let mut child = cmd
            .arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let max_u64 = u64::try_from(MAX_REMOTE_CACHE_BYTES).ok()?;
        let mut buf = Vec::new();
        let read_ok = child
            .stdout
            .take()?
            .take(max_u64.saturating_add(1))
            .read_to_end(&mut buf)
            .is_ok();
        if !read_ok || buf.len() > MAX_REMOTE_CACHE_BYTES {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let status = child.wait().ok()?;
        status.success().then_some(buf)
    }

    fn put(&self, key: &str, bytes: &[u8]) {
        let url = format!("{}/{key}", self.base_url);
        let auth_cfg = self.write_auth_config();
        let mut cmd = Command::new("curl");
        cmd.args([
            "-fsS",
            "-X",
            "PUT",
            "--max-time",
            &self.timeout_secs_str(),
            "--connect-timeout",
            "2",
            "--data-binary",
            "@-",
            "-H",
            "Content-Type: application/json",
        ]);
        if let Some(cfg) = &auth_cfg {
            cmd.arg("-K").arg(cfg.path());
        }
        let Ok(mut child) = cmd
            .arg(&url)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(bytes);
        }
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_file_url_handles_posix_localhost_windows_percent_and_rejects_remote_hosts() {
        assert_eq!(
            parse_file_url("file:///tmp/kiban-cache"),
            Some(PathBuf::from("/tmp/kiban-cache"))
        );
        assert_eq!(
            parse_file_url("file://localhost/tmp/kiban-cache"),
            Some(PathBuf::from("/tmp/kiban-cache"))
        );
        assert_eq!(
            parse_file_url("file:///tmp/my%20cache"),
            Some(PathBuf::from("/tmp/my cache"))
        );
        assert_eq!(
            parse_file_url("file:///C:/cache"),
            Some(PathBuf::from("C:/cache"))
        );
        assert_eq!(
            parse_file_url("file://C:/cache"),
            Some(PathBuf::from("C:/cache"))
        );
        assert_eq!(
            parse_file_url(r"file://C:\cache"),
            Some(PathBuf::from(r"C:\cache"))
        );
        assert_eq!(parse_file_url("file:///tmp/bad%ZZ"), None);
        assert_eq!(parse_file_url("file://remote-host/cache"), None);
        assert_eq!(parse_file_url("file://"), None);
        assert_eq!(parse_file_url("file:///"), None);
    }
}
