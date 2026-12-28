use std::{
    env, fs,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

static NONCE: AtomicU64 = AtomicU64::new(0);

pub(super) struct TestDir {
    root: PathBuf,
}

impl TestDir {
    pub(super) fn new(label: &str) -> Self {
        let id = NONCE.fetch_add(1, Ordering::Relaxed);
        let root = env::temp_dir().join(format!("kiban-luaurc-{label}-{}-{id}", process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create temp test dir");
        Self { root }
    }

    pub(super) fn path(&self) -> &Path {
        &self.root
    }

    pub(super) fn write(&self, rel: &str, content: &str) -> PathBuf {
        let file = self.root.join(rel);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&file, content).expect("write fixture file");
        file
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
