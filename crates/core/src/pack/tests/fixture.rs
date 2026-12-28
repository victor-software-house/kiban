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
        let root = env::temp_dir().join(format!("kiban-{label}-{}-{id}", process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create temp test dir");
        Self { root }
    }

    pub(super) fn path(&self) -> &Path {
        &self.root
    }

    pub(super) fn mkdir(&self, rel: &str) -> PathBuf {
        let dir = self.root.join(rel);
        fs::create_dir_all(&dir).expect("create fixture dir");
        dir
    }

    pub(super) fn mkdir_abs(&self, abs: &Path) {
        fs::create_dir_all(abs).expect("create absolute fixture dir");
    }

    pub(super) fn write(&self, rel: &str, content: &str) -> PathBuf {
        let file = self.root.join(rel);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&file, content).expect("write fixture file");
        file
    }

    pub(super) fn remove_file(&self, rel: &str) {
        fs::remove_file(self.root.join(rel)).expect("remove fixture file");
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
