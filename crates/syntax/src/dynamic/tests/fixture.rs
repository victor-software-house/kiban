use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::atomic::{AtomicU64, Ordering},
};

use tree_sitter::{LANGUAGE_VERSION, PARSER_HEADER};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) struct GrammarSandbox {
    root: PathBuf,
}

impl GrammarSandbox {
    pub(super) fn new(label: &str) -> Self {
        let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = env::temp_dir().join(format!("kiban-dyn-syntax-{label}-{}-{id}", process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create grammar sandbox");
        Self { root }
    }

    pub(super) fn path(&self) -> &Path {
        &self.root
    }

    pub(super) fn subdir(&self, rel: &str) -> PathBuf {
        let dir = self.root.join(rel);
        fs::create_dir_all(&dir).expect("create sandbox subdir");
        dir
    }

    pub(super) fn compile_fixture(
        &self,
        out_dir: &Path,
        fixture_name: &str,
        stem: &str,
        ctor_marker: Option<&Path>,
    ) -> PathBuf {
        let header_dir = self.root.join("include/tree_sitter");
        fs::create_dir_all(&header_dir).expect("create header dir");
        fs::write(header_dir.join("parser.h"), PARSER_HEADER).expect("write parser.h");

        let src_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/dynamic")
            .join(fixture_name);
        let out_path = out_dir.join(lib_filename(stem));

        let mut cmd = Command::new("cc");
        cmd.arg("-shared")
            .arg("-fPIC")
            .arg("-O1")
            .arg(format!("-DKIBAN_ABI_VERSION={LANGUAGE_VERSION}"))
            .arg("-I")
            .arg(self.root.join("include"));
        if let Some(marker) = ctor_marker {
            let escaped = marker.display().to_string().replace('\\', "\\\\");
            cmd.arg(format!(r#"-DKIBAN_CTOR_MARKER="{escaped}""#));
        }
        let status = cmd
            .arg(&src_path)
            .arg("-o")
            .arg(&out_path)
            .status()
            .expect("invoke system C compiler `cc`");
        assert!(
            status.success(),
            "cc failed compiling dynamic grammar fixture `{fixture_name}`"
        );
        out_path
    }
}

impl Drop for GrammarSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub(super) fn lib_filename(stem: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("lib{stem}.dylib")
    } else if cfg!(target_os = "windows") {
        format!("{stem}.dll")
    } else {
        format!("lib{stem}.so")
    }
}
