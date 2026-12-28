use std::{
    fs,
    path::{Path, PathBuf},
};

use tempfile::TempDir;

pub(super) struct TestDir {
    inner: TempDir,
}

impl TestDir {
    pub(super) fn new() -> Self {
        Self {
            inner: TempDir::new().expect("create temp test dir"),
        }
    }

    pub(super) fn path(&self) -> &Path {
        self.inner.path()
    }

    pub(super) fn write_bytes(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let full = self.inner.path().join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, bytes).expect("write test fixture file");
        full
    }

    pub(super) fn write_str(&self, rel: &str, text: &str) -> PathBuf {
        self.write_bytes(rel, text.as_bytes())
    }
}
