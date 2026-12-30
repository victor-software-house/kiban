use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use indoc::indoc;

use crate::common::{KIBAN_BIN, Suite, copy_tree, repo_root};

fn run_consumers_gate(
    root: &Path,
    kiban_bin: &Path,
    fixtures_dir: Option<&Path>,
) -> io::Result<Output> {
    let script = root.join("mise-tasks/consumers/check.nu");
    let mut cmd = Command::new("nu");
    cmd.arg(&script)
        .current_dir(root)
        .env("KIBAN_BIN", kiban_bin)
        .env("KIBAN_SKIP_SIZE_CHECK", "1");
    if let Some(dir) = fixtures_dir {
        cmd.env("CONSUMERS_FIXTURES_DIR", dir);
    }
    cmd.output()
}

#[test]
fn consumers_gate_passes_on_candidate_binary() {
    let root = repo_root().expect("workspace root");
    let output = run_consumers_gate(&root, Path::new(KIBAN_BIN), None).expect("run consumers gate");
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
    copy_tree(
        &root.join("crates/cli/tests/fixtures/consumers"),
        &copied_fixtures,
    )
    .expect("copy consumer fixtures");

    sc.file(
        "fixtures/rust-workspace/src/lib.rs",
        indoc! {r#"
            //! Broken consumer source file.

            pub fn broken() -> &'static str {
                "escaped \"quote\""
            }
        "#},
    )
    .expect("seed rust regression");

    let output = run_consumers_gate(&root, Path::new(KIBAN_BIN), Some(&copied_fixtures))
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
    let stub_bin = root.join("crates/cli/tests/stubs/silent-kiban.nu");

    let output = run_consumers_gate(&root, &stub_bin, None)
        .expect("run consumers gate with silent stub binary");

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
