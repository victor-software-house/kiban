use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, io};

use indoc::indoc;

use crate::common::Suite;

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

fn repo_root() -> Option<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.parent()?.parent().map(Path::to_path_buf)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path)?;
            #[cfg(unix)]
            {
                let perms = fs::metadata(&src_path)?.permissions();
                fs::set_permissions(&dst_path, perms)?;
            }
        }
    }
    Ok(())
}

#[test]
fn consumers_gate_passes_on_candidate_binary() {
    let root = repo_root().expect("workspace root");
    let script = root.join("mise-tasks/consumers/check.sh");
    let output = Command::new("bash")
        .arg(&script)
        .current_dir(&root)
        .env("KIBAN_BIN", KIBAN_BIN)
        .env("KIBAN_SKIP_SIZE_CHECK", "1")
        .output()
        .expect("run consumers gate");
    assert!(
        output.status.success(),
        "consumers gate failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn consumers_gate_fails_on_seeded_consumer_regression() {
    let root = repo_root().expect("workspace root");
    let suite = Suite::new("consumers-regression").expect("suite");
    let sc = suite.scenario("seeded").expect("scenario");
    let copied_fixtures = sc.path().join("fixtures");
    copy_dir_recursive(
        &root.join("crates/kiban/tests/fixtures/consumers"),
        &copied_fixtures,
    )
    .expect("copy consumer fixtures");

    fs::write(
        copied_fixtures.join("rust-workspace/src/lib.rs"),
        indoc! {r#"
            //! Broken consumer source file.

            pub fn broken() -> &'static str {
                "escaped \"quote\""
            }
        "#},
    )
    .expect("seed rust regression");

    let script = root.join("mise-tasks/consumers/check.sh");
    let output = Command::new("bash")
        .arg(&script)
        .current_dir(&root)
        .env("KIBAN_BIN", KIBAN_BIN)
        .env("KIBAN_SKIP_SIZE_CHECK", "1")
        .env("CONSUMERS_FIXTURES_DIR", &copied_fixtures)
        .output()
        .expect("run consumers gate on seeded regression");

    assert!(
        !output.status.success(),
        "consumers gate must fail on seeded regression: stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("rust-workspace"),
        "expected failing fixture name in stderr: {stderr}"
    );
}

#[test]
fn consumers_gate_fails_when_candidate_binary_misses_regression() {
    let root = repo_root().expect("workspace root");
    let stub_bin = root.join("crates/kiban/tests/fixtures/consumers/fake-kiban.sh");

    let script = root.join("mise-tasks/consumers/check.sh");
    let output = Command::new("bash")
        .arg(&script)
        .current_dir(&root)
        .env("KIBAN_BIN", &stub_bin)
        .env("KIBAN_SKIP_SIZE_CHECK", "1")
        .output()
        .expect("run consumers gate with broken binary");

    assert!(
        !output.status.success(),
        "consumers gate must fail when candidate binary misses seeded regression"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("seeded-regression"),
        "expected seeded-regression failure in stderr: {stderr}"
    );
}
