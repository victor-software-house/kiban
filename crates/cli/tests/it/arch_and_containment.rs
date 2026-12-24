//! Tests for `kiban arch`, matrix output, containment, and `#L` links.

use std::io::{self, Error as IoError};
use std::path::Path;
use std::process::{Command, ExitCode};

use indoc::indoc;
use rstest::rstest;
use serde_json::Value;

use crate::common::{Suite, run_kiban_bin};

fn run_git(repo: &Path, args: &[&str]) -> io::Result<()> {
    let out = Command::new("git")
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(IoError::other(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

#[rstest]
#[case::ascii("ascii")]
#[case::html("html")]
#[case::json("json")]
fn arch_dsm_renders_all_formats_with_cycle_blocks(#[case] format: &str) {
    let suite = Suite::new("s5-arch-dsm").expect("create suite");
    let repo = suite.scenario("cyclic").expect("create scenario");
    repo.file(
        "src/alpha/a.ts",
        indoc! {"
            import { b } from '../beta/b';
            export const a = b;
        "},
    )
    .expect("write a.ts");
    repo.file(
        "src/beta/b.ts",
        indoc! {"
            import { a } from '../alpha/a';
            export const b = a;
        "},
    )
    .expect("write b.ts");
    repo.file("src/leaf/c.ts", "export const leaf = 1;\n")
        .expect("write c.ts");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) =
        run_kiban_bin(&["arch", "dsm", "--dir", &dir_str, "--render", format]);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
    insta::assert_snapshot!(format!("cli_arch_dsm_{format}"), stdout);
}

#[test]
fn arch_catches_layers_containment_cargo_features_and_line_anchors() {
    let suite = Suite::new("s5-arch-full").expect("create suite");
    let repo = suite.scenario("workspace").expect("create scenario");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "architecture" {
              layers = {
                { name = "app-layers", layers = { "crates/api", "crates/core" }, because = "Core stays independent of API." },
              },
            }
            configure "containment" {
              on_idle = "warn",
              rules = {
                {
                  name = "auth-token-verifier",
                  code = "crates/core/src/lib.rs#verify_token",
                  not_in = { "crates/public/**" },
                  allow = { "crates/public/src/allowed.rs" },
                  tiers = { 1, 2, 3 }, min_similarity = 0.75, on_idle = "error",
                  because = "Keep token verification inside crates/core.",
                },
                { name = "stale-target", code = "crates/core/src/lib.rs#deleted_fn", not_in = { "crates/public/**" }, on_idle = "error" },
              },
            }
        "#},
    )
    .expect("write config");

    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/core", "crates/api", "crates/public"]
            resolver = "3"
        "#},
    )
    .expect("root Cargo.toml");

    repo.file(
        "crates/core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-core"
            version = "0.1.0"
            edition = "2024"

            [dependencies]
            demo-api = { path = "../api", features = ["test-utils"] }

            [features]
            alpha = ["demo-api/beta"]
        "#},
    )
    .expect("core Cargo.toml");

    repo.file(
        "crates/api/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-api"
            version = "0.1.0"
            edition = "2024"

            [dependencies]
            demo-core = { path = "../core" }

            [features]
            beta = ["demo-core/alpha"]
            test-utils = []
        "#},
    )
    .expect("api Cargo.toml");

    repo.file(
        "crates/public/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-public"
            version = "0.1.0"
            edition = "2024"
        "#},
    )
    .expect("public Cargo.toml");

    repo.file(
        "crates/core/src/lib.rs",
        indoc! {r"
            use demo_api::serve;

            pub fn verify_token(token: &str, expected: &str) -> bool {
                if token.is_empty() || expected.is_empty() {
                    return false;
                }
                let trimmed = token.trim();
                trimmed.len() == expected.len() && trimmed == expected
            }
        "},
    )
    .expect("core lib.rs");

    repo.file("crates/api/src/lib.rs", "pub fn serve() {}\n")
        .expect("api lib.rs");

    // Zero-import copy of verify_token with renamed locals inside forbidden
    // not_in.
    repo.file(
        "crates/public/src/dup.rs",
        indoc! {r"
            pub fn check_secret(raw: &str, secret: &str) -> bool {
                if raw.is_empty() || secret.is_empty() {
                    return false;
                }
                let clean = raw.trim();
                clean.len() == secret.len() && clean == secret
            }
        "},
    )
    .expect("public dup.rs");

    // Same copy inside explicit allow path must be skipped.
    repo.file(
        "crates/public/src/allowed.rs",
        indoc! {r"
            pub fn check_allowed(raw: &str, secret: &str) -> bool {
                if raw.is_empty() || secret.is_empty() {
                    return false;
                }
                let clean = raw.trim();
                clean.len() == secret.len() && clean == secret
            }
        "},
    )
    .expect("public allowed.rs");

    // Broken #L anchor past end of file + valid #L1-L2 anchor.
    repo.file(
        "docs/spec.md",
        indoc! {r"
            Valid link: [api](../crates/api/src/lib.rs#L1)
            Broken range: [too-far](../crates/api/src/lib.rs#L999)
        "},
    )
    .expect("docs/spec.md");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&["arch", "--dir", &dir_str, "--json"]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "arch errors must fail; stderr={stderr}"
    );

    let parsed: Value = serde_json::from_str(&stdout).expect("valid arch JSON");
    let mut rule_paths: Vec<String> = parsed["report"]["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .map(|d| {
            format!(
                "{}:{}",
                d["rule_id"].as_str().unwrap_or(""),
                d["path"].as_str().unwrap_or("")
            )
        })
        .collect();
    rule_paths.sort();
    rule_paths.dedup();
    insta::assert_snapshot!("arch_full_rule_paths", rule_paths.join("\n"));
}

#[test]
fn arch_require_evidence_fails_on_parse_error_and_observed_boundaries_trigger_on_ref() {
    let suite = Suite::new("s5-arch-evidence-and-diff").expect("create suite");
    let repo = suite.scenario("git-repo").expect("create scenario");
    let dir_str = repo.path().display().to_string();

    repo.file("src/api/mod.rs", "pub fn handle() {}\n")
        .expect("api");
    repo.file("src/db/mod.rs", "pub fn query() {}\n")
        .expect("db");

    run_git(repo.path(), &["init", "-b", "main"]).expect("git init");
    run_git(repo.path(), &["add", "."]).expect("git add");
    run_git(repo.path(), &["commit", "-m", "init"]).expect("git commit");

    // Add first-ever crossing src/api -> src/db and a syntax-error file.
    repo.file(
        "src/api/mod.rs",
        indoc! {r"
            use crate::db::query;
            #[allow(dead_code)]
            pub fn handle() { query(); }
        "},
    )
    .expect("update api");
    repo.file("src/broken.rs", "pub fn broken( { {\n")
        .expect("write broken.rs");

    let (code, stdout, stderr) = run_kiban_bin(&[
        "arch",
        "--dir",
        &dir_str,
        "--baseline-from-ref",
        "main",
        "--require-evidence",
        "--json",
    ]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "--require-evidence must fail when parse errors exist; stderr={stderr}"
    );
    let parsed: Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(
        parsed["report"]["evidence_failed"].as_bool(),
        Some(true),
        "evidence_failed is true on syntax error"
    );
    let mut rule_ids: Vec<&str> = parsed["report"]["diagnostics"]
        .as_array()
        .expect("diags")
        .iter()
        .filter_map(|d| d["rule_id"].as_str())
        .collect();
    rule_ids.sort_unstable();
    rule_ids.dedup();
    insta::assert_snapshot!("arch_evidence_and_diff_rule_ids", rule_ids.join("\n"));
}
