//! End-to-end tests for `kiban map` and `kiban preflight`.

use std::io;
use std::process::Command;

use indoc::indoc;
use serde_json::Value;

use crate::common::{Scenario, Suite};

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

fn seed_multi_crate_repo(repo: &Scenario) -> io::Result<()> {
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            configure "collisions" {
              min_score = 0.70,
            }
            configure "preflight" {
              declared_boundaries = {
                { from = "crates/core", deny = { "crates/cli" }, reason = "core stays leaf" },
              },
            }
        "#},
    )?;
    repo.file(
        "crates/core/src/fs.rs",
        indoc! {r"
            pub fn atomic_write(path: &str, bytes: &[u8]) -> usize {
                let mut total = path.len();
                for byte in bytes {
                    total = total.wrapping_add(usize::from(*byte));
                    if total % 7 == 0 {
                        total = total.wrapping_mul(3);
                    }
                }
                total
            }

            pub fn parent_dir(path: &str) -> &str {
                path
            }

            fn private_only_helper() -> usize {
                1
            }
        "},
    )?;
    repo.file(
        "crates/engine/src/writer.rs",
        indoc! {r"
            pub fn save_report(path: &str, bytes: &[u8]) -> usize {
                atomic_write(path, bytes)
            }

            pub fn parent_dir(path: &str) -> &str {
                path
            }
        "},
    )?;
    repo.file(
        "crates/cli/src/cmd.rs",
        indoc! {r"
            pub fn execute_cli(path: &str, bytes: &[u8]) -> usize {
                let a = atomic_write(path, bytes);
                let b = save_report(path, bytes);
                a + b
            }
        "},
    )?;
    repo.file(
        "crates/cli/tests/writer_test.rs",
        indoc! {r#"
            fn tests_save_report() {
                let _ = save_report("a", b"b");
            }
        "#},
    )?;
    repo.file(
        "crates/isolated/src/alone.rs",
        indoc! {r"
            pub fn standalone_work() -> usize {
                42
            }
        "},
    )?;
    Ok(())
}

#[test]
fn map_renders_skeleton_hotspots_and_clashes() {
    let suite = Suite::new("s3-map-skeleton").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    seed_multi_crate_repo(&repo).expect("seed repo");
    let root_str = repo.path().to_str().expect("utf8 path");
    let cache_dir = suite.scenario("cache").expect("cache dir");
    let cache_home = cache_dir.path().to_str().expect("utf8 cache path");

    let out = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "map",
            "--dir",
            root_str,
            "--focus",
            "crates/engine/src/writer.rs",
            "--tokens",
            "512",
            "--json",
        ])
        .output()
        .expect("run kiban map");
    assert!(
        out.status.success(),
        "kiban map failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert!(
        report["estimated_tokens"].as_u64().unwrap_or(9999) <= 512,
        "token cap must hold: {report}"
    );
    let hotspots = report["hotspots"].as_array().expect("hotspots array");
    assert!(
        hotspots
            .iter()
            .any(|h| h["name"].as_str() == Some("atomic_write")),
        "hotspots must list shared atomic_write helper: {report}"
    );
    let clashes = report["clashes"].as_array().expect("clashes array");
    assert!(
        clashes
            .iter()
            .any(|c| c["left_name"].as_str() == Some("parent_dir")),
        "clashes must detect duplicate parent_dir across crates: {report}"
    );
}

#[test]
fn map_file_context_and_module_api_filter_views() {
    let suite = Suite::new("s3-map-views").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    seed_multi_crate_repo(&repo).expect("seed repo");
    let root_str = repo.path().to_str().expect("utf8 path");
    let cache_dir = suite.scenario("cache").expect("cache dir");
    let cache_home = cache_dir.path().to_str().expect("utf8 cache path");

    let ctx_out = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "map",
            "--dir",
            root_str,
            "--file-context",
            "crates/engine/src/writer.rs",
            "--json",
        ])
        .output()
        .expect("run file-context map");
    assert!(ctx_out.status.success(), "file-context map succeeds");
    let ctx_json: Value = serde_json::from_slice(&ctx_out.stdout).expect("valid json");
    let ctx_files = ctx_json["files"].as_array().expect("files array");
    assert!(
        ctx_files
            .iter()
            .any(|f| f["path"].as_str() == Some("crates/core/src/fs.rs")),
        "file context includes referenced core file: {ctx_json}"
    );
    assert!(
        !ctx_files
            .iter()
            .any(|f| f["path"].as_str() == Some("crates/isolated/src/alone.rs")),
        "file context skips unreferenced isolated file: {ctx_json}"
    );

    let api_out = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "map",
            "--dir",
            root_str,
            "--module-api",
            "crates/core",
            "--json",
        ])
        .output()
        .expect("run module-api map");
    assert!(api_out.status.success(), "module-api map succeeds");
    let api_json: Value = serde_json::from_slice(&api_out.stdout).expect("valid json");
    let syms = api_json["files"][0]["symbols"]
        .as_array()
        .expect("symbols array");
    assert!(
        syms.iter()
            .any(|s| s["name"].as_str() == Some("atomic_write")),
        "public atomic_write shown"
    );
    assert!(
        !syms
            .iter()
            .any(|s| s["name"].as_str() == Some("private_only_helper")),
        "private symbol omitted from module API"
    );
}

#[test]
fn preflight_cold_detects_clashes_snippet_clones_and_observed_boundaries() {
    let suite = Suite::new("s3-preflight-cold").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    seed_multi_crate_repo(&repo).expect("seed repo");
    let cache_dir = suite.scenario("cache").expect("cache dir");
    let cache_home = cache_dir.path().to_str().expect("utf8 cache dir");
    let root_str = repo.path().to_str().expect("utf8 path");

    let snippet = indoc! {r"
        pub fn atomic_write_file(dest: &str, payload: &[u8]) -> usize {
            let mut sum = dest.len();
            for item in payload {
                sum = sum.wrapping_add(usize::from(*item));
                if sum % 7 == 0 {
                    sum = sum.wrapping_mul(3);
                }
            }
            sum
        }
    "};
    let cold_out = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "preflight",
            "--dir",
            root_str,
            "--target",
            "crates/isolated/src/new_io.rs",
            "--name",
            "atomic_write_file",
            "--signature",
            "pub fn atomic_write_file(dest: &str, payload: &[u8]) -> usize",
            "--snippet",
            snippet,
            "--json",
        ])
        .output()
        .expect("run cold preflight");
    assert!(
        cold_out.status.success(),
        "cold preflight failed: {}",
        String::from_utf8_lossy(&cold_out.stderr)
    );
    let cold: Value = serde_json::from_slice(&cold_out.stdout).expect("valid json");
    assert_eq!(
        cold["cache_status"].as_str(),
        Some("cold"),
        "first run is cold"
    );
    assert!(
        cold["collisions"]
            .as_array()
            .expect("collisions")
            .iter()
            .any(|c| c["name"].as_str() == Some("atomic_write")),
        "clash detected for atomic_write_file: {cold}"
    );
    assert!(
        !cold["snippet_clones"]
            .as_array()
            .expect("snippet clones")
            .is_empty(),
        "snippet clone detected against atomic_write: {cold}"
    );
    assert!(
        cold["boundary_warnings"]
            .as_array()
            .expect("boundary warnings")
            .iter()
            .any(|w| w["source"].as_str() == Some("observed")),
        "observed boundary warning emitted for unseen edge: {cold}"
    );
}

#[test]
fn preflight_warm_reports_blast_radius_declared_boundaries_and_sub_30_ms() {
    let suite = Suite::new("s3-preflight-warm").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    seed_multi_crate_repo(&repo).expect("seed repo");
    let cache_dir = suite.scenario("cache").expect("cache dir");
    let cache_home = cache_dir.path().to_str().expect("utf8 cache dir");
    let root_str = repo.path().to_str().expect("utf8 path");

    // Warm the persisted workspace index first.
    let warmup = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args(["map", "--dir", root_str, "--tokens", "128"])
        .output()
        .expect("warmup index");
    assert!(warmup.status.success(), "warmup map succeeds");

    let warm_out = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "preflight",
            "--dir",
            root_str,
            "--target",
            "crates/core/src/fs.rs",
            "--name",
            "atomic_write",
            "--snippet",
            "use kiban_cli::cmd;",
            "--no-observed-boundaries",
            "--json",
        ])
        .output()
        .expect("run warm preflight");
    assert!(warm_out.status.success(), "warm preflight succeeds");
    let warm: Value = serde_json::from_slice(&warm_out.stdout).expect("valid json");
    assert_eq!(
        warm["cache_status"].as_str(),
        Some("warm"),
        "second run is warm"
    );
    assert!(
        warm["elapsed_micros"].as_u64().unwrap_or(999_999) < 30_000,
        "warm preflight must run under 30 ms, got {}",
        warm["elapsed_micros"]
    );
    assert!(
        warm["blast_radius"]["direct_callers"]
            .as_array()
            .expect("direct callers")
            .iter()
            .any(|c| c.as_str() == Some("crates/engine/src/writer.rs")),
        "direct caller listed: {warm}"
    );
    assert!(
        warm["blast_radius"]["test_files"]
            .as_array()
            .expect("test files")
            .iter()
            .any(|t| t.as_str() == Some("crates/cli/tests/writer_test.rs")),
        "affected test file listed: {warm}"
    );
    assert!(
        warm["boundary_warnings"]
            .as_array()
            .expect("boundary warnings")
            .iter()
            .any(|w| w["source"].as_str() == Some("declared")),
        "declared boundary warning fires: {warm}"
    );
}
