use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::atomic::{AtomicU64, Ordering},
};

use kiban_index::{FileIndexEntry, IndexConfig, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub(super) struct TempGitRepo {
    path: PathBuf,
}

impl TempGitRepo {
    pub(super) fn init(label: &str) -> Self {
        let dir = alloc_temp_dir(label);
        let repo = Self { path: dir };
        repo.git(&["init", "-b", "main"]);
        repo
    }

    pub(super) fn shallow_clone_of(origin: &Self, label: &str) -> Self {
        let dir = alloc_temp_dir(label);
        let url = format!("file://{}", origin.path().display());
        let out = Command::new("git")
            .args(["clone", "--depth", "1", &url])
            .arg(&dir)
            .output()
            .expect("spawn git clone --depth 1");
        assert!(
            out.status.success(),
            "git clone --depth 1 failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Self { path: dir }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn write(&self, rel: &str, body: &str) {
        let target = self.path.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&target, body).expect("write repo file");
    }

    pub(super) fn remove(&self, rel: &str) {
        fs::remove_file(self.path.join(rel)).expect("remove repo file");
    }

    pub(super) fn commit_all(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-m", message]);
    }

    pub(super) fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(&self.path)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub(super) fn index_rust_files(&self, rel_paths: &[&str]) -> Vec<FileIndexEntry> {
        let mut parser = Parser::new();
        parser
            .set_language(&Language::Rust.grammar())
            .expect("set rust grammar");
        let cfg = IndexConfig::default();
        rel_paths
            .iter()
            .map(|&rel| {
                let bytes = fs::read(self.path.join(rel)).expect("read indexed file");
                let tree = parser.parse(&bytes, None).expect("parse rust file");
                extract_file_entry(rel, Language::Rust, &tree, &bytes, &cfg)
            })
            .collect()
    }
}

impl Drop for TempGitRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn alloc_temp_dir(label: &str) -> PathBuf {
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!(
        "kiban-arch-history-{label}-{}-{seq}",
        process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp git repo dir");
    dir
}
