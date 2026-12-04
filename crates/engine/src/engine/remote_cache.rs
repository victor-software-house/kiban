//! Remote BLAKE3 cache backends (`file://` and HTTP via platform `curl`).

use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::{fs, process};

use kiban_core::cache::{RemoteCache, RemoteCacheConfig};
use tempfile::NamedTempFile;

const MAX_REMOTE_CACHE_BYTES: &str = "67108864";

/// Builds a [`RemoteCache`] backend from `config`, or `None` for invalid URLs.
#[must_use]
pub(super) fn open_remote_cache(config: &RemoteCacheConfig) -> Option<Box<dyn RemoteCache>> {
    let endpoint = config.endpoint.trim();
    if endpoint.starts_with("file://") {
        let root = parse_file_url(endpoint)?;
        return Some(Box::new(FileRemoteCache { root }));
    }
    if endpoint.starts_with("https://") || endpoint.starts_with("http://") {
        return Some(Box::new(CurlRemoteCache {
            base_url: endpoint.trim_end_matches('/').to_owned(),
            token: config.token.clone(),
            timeout_ms: config.timeout_ms.max(100),
        }));
    }
    None
}

fn parse_file_url(endpoint: &str) -> Option<PathBuf> {
    let rest = endpoint.strip_prefix("file://")?;
    let path_part = rest
        .strip_prefix("localhost")
        .filter(|tail| tail.starts_with('/'))
        .or_else(|| rest.starts_with('/').then_some(rest))?;
    if path_part.len() <= 1 {
        return None;
    }
    let normalized = path_part
        .strip_prefix('/')
        .filter(|tail| {
            let bytes = tail.as_bytes();
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'/'
        })
        .unwrap_or(path_part);
    Some(PathBuf::from(normalized))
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
    fn get(&self, key: &str) -> Option<Vec<u8>> {
        let target = self.resolve_key(key)?;
        fs::read(target).ok()
    }

    fn put(&self, key: &str, bytes: &[u8]) {
        let Some(target) = self.resolve_key(key) else {
            return;
        };
        if let Some(parent) = target.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return;
        }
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
            use std::os::unix::fs::PermissionsExt;
            let _ = file
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o600));
        }
        let escaped = token.replace('\\', r"\\").replace('"', r#"\""#);
        writeln!(file, r#"header = "Authorization: Bearer {escaped}""#).ok()?;
        let _ = file.flush();
        Some(file)
    }
}

impl RemoteCache for CurlRemoteCache {
    fn get(&self, key: &str) -> Option<Vec<u8>> {
        let url = format!("{}/{key}", self.base_url);
        let auth_cfg = self.write_auth_config();
        let mut cmd = Command::new("curl");
        cmd.args([
            "-fsSL",
            "--max-filesize",
            MAX_REMOTE_CACHE_BYTES,
            "--max-time",
            &self.timeout_secs_str(),
            "--connect-timeout",
            "2",
        ]);
        if let Some(cfg) = &auth_cfg {
            cmd.arg("-K").arg(cfg.path());
        }
        let output = cmd.arg(&url).stdin(Stdio::null()).output().ok()?;
        output.status.success().then_some(output.stdout)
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
    fn parse_file_url_handles_posix_localhost_windows_and_rejects_remote_hosts() {
        assert_eq!(
            parse_file_url("file:///tmp/kiban-cache"),
            Some(PathBuf::from("/tmp/kiban-cache"))
        );
        assert_eq!(
            parse_file_url("file://localhost/tmp/kiban-cache"),
            Some(PathBuf::from("/tmp/kiban-cache"))
        );
        assert_eq!(
            parse_file_url("file:///C:/cache"),
            Some(PathBuf::from("C:/cache"))
        );
        assert_eq!(parse_file_url("file://remote-host/cache"), None);
        assert_eq!(parse_file_url("file://"), None);
        assert_eq!(parse_file_url("file:///"), None);
    }
}
