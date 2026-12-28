use std::{fs, path::Path};

use ctl_core::fixture::Suite as FixtureSuite;

pub(super) struct ExtractFixture {
    suite: FixtureSuite,
}

#[expect(clippy::expect_used, reason = "unit test fixture helper")]
impl ExtractFixture {
    pub(super) fn new(name: &str) -> Self {
        Self {
            suite: FixtureSuite::new(name),
        }
    }

    pub(super) fn root(&self) -> &Path {
        self.suite.root().path()
    }

    pub(super) fn write(&self, rel: &str, body: &str) {
        let full = self.root().join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(&full, body).expect("write fixture file");
    }
}
