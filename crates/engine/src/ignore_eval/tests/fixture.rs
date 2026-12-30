use std::{
    fs,
    path::{Path, PathBuf},
};

use tempfile::TempDir;

pub(super) struct TempRepo {
    inner: TempDir,
}

impl TempRepo {
    pub(super) fn new() -> Self {
        Self {
            inner: TempDir::new().expect("create temp repo"),
        }
    }

    pub(super) fn path(&self) -> &Path {
        self.inner.path()
    }

    pub(super) fn write(&self, rel: &str, body: &str) -> PathBuf {
        let path = self.inner.path().join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&path, body).expect("write file");
        path
    }
}
