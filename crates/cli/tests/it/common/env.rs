use std::{
    env, fs, io, iter,
    path::{Path, PathBuf},
    process::Command,
};

use indoc::indoc;

use super::lsp::LspTestClient;

pub(crate) struct EnvSandbox {
    pub(crate) cache: PathBuf,
    config: PathBuf,
    share: PathBuf,
    state: PathBuf,
    bin_dir: PathBuf,
}

impl EnvSandbox {
    pub(crate) fn create(root: &Path) -> io::Result<Self> {
        let env_root = create_xdg_sandbox(root)?;
        let bin_dir = env_root.join("bin");
        fs::create_dir_all(&bin_dir)?;
        Ok(Self {
            cache: env_root.join("cache"),
            config: env_root.join("config"),
            share: env_root.join("data"),
            state: env_root.join("state"),
            bin_dir,
        })
    }

    fn env_pairs(&self) -> Vec<(&'static str, String)> {
        let existing = env::var_os("PATH");
        let joined_path = env::join_paths(
            iter::once(self.bin_dir.clone())
                .chain(existing.as_deref().into_iter().flat_map(env::split_paths)),
        )
        .map_or_else(
            |_| self.bin_dir.display().to_string(),
            |val| val.to_string_lossy().into_owned(),
        );
        vec![
            ("XDG_CACHE_HOME", self.cache.display().to_string()),
            ("XDG_CONFIG_HOME", self.config.display().to_string()),
            ("XDG_DATA_HOME", self.share.display().to_string()),
            ("XDG_STATE_HOME", self.state.display().to_string()),
            ("PATH", joined_path),
        ]
    }

    pub(crate) fn apply(&self, cmd: &mut Command) {
        for (key, val) in self.env_pairs() {
            cmd.env(key, val);
        }
    }

    pub(crate) fn spawn_lsp(&self, repo_root: &Path) -> io::Result<LspTestClient> {
        let owned = self.env_pairs();
        let borrowed: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
        LspTestClient::spawn_with_env_pairs(repo_root, &borrowed)
    }

    pub(crate) fn install_executable(&self, name: &str, body: &str) -> io::Result<()> {
        let path = self.bin_dir.join(name);
        fs::write(&path, body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms = fs::metadata(&path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms)?;
        }
        Ok(())
    }

    pub(crate) fn write_config_file(&self, rel: &str, body: &str) -> io::Result<PathBuf> {
        let path = self.config.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, body)?;
        Ok(path)
    }
}

pub(crate) fn create_xdg_sandbox(root: &Path) -> io::Result<PathBuf> {
    let xdg = root.join(".test-xdg");
    for sub in ["cache", "config", "data", "state"] {
        fs::create_dir_all(xdg.join(sub))?;
    }
    Ok(xdg)
}

#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "shell parameter expansion uses braces"
)]
pub(crate) fn write_stub_mise(bin_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(bin_dir)?;
    let stub_mise = bin_dir.join("mise");
    fs::write(
        &stub_mise,
        indoc! {r#"
            #!/usr/bin/env sh
            set -eu
            if [ "${1:-}" = "settings" ] && [ "${2:-}" = "get" ]; then
              printf '["linux-x64"]\n'
              exit 0
            fi
            if [ "${1:-}" = "lock" ]; then
              if grep -q "drift = true" mise.toml 2>/dev/null; then
                printf 'drifted = true\n' > mise.lock
              fi
              exit 0
            fi
            exit 1
        "#},
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = fs::metadata(&stub_mise)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub_mise, perms)?;
    }
    Ok(())
}
