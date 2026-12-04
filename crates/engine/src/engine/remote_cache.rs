//! Remote BLAKE3 cache backends (`file://` and HTTP via platform `curl`).

use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::{fs, process};

use kiban_core::cache::{RemoteCache, RemoteCacheConfig};
use tempfile::NamedTempFile;

/// Builds a [`RemoteCache`] backend from `config`, or `None` for invalid URLs.
#[must_use]
pub(super) fn open_remote_cache(config: &RemoteCacheConfig) -> Option<Box<dyn RemoteCache>> {
    let endpoint = config.endpoint.trim();
    if let Some(raw_dir) = endpoint.strip_prefix("file://") {
        let root = PathBuf::from(raw_dir);
        if raw_dir.is_empty() {
            return None;
        }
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
