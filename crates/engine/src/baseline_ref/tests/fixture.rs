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

    pub(super) fn mkdir(&self, rel: &str) -> PathBuf {
        let dir = self.inner.path().join(rel);
        fs::create_dir_all(&dir).expect("create fixture dir");
        dir
    }
}
