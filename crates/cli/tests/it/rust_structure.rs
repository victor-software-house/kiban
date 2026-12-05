use std::fmt::Write as _;
use std::process::ExitCode;

use indoc::indoc;
use insta::assert_snapshot;
use kiban::cli;
use kiban::core::cache::CacheMode;
use kiban::core::error::KibanError;
use kiban::core::pack::BuiltinPackSource;
use kiban::engine::engine::{CheckOptions, CheckReport, run_check};
use kiban::engine::files::FileScope;
use kiban::luau::sandbox::evaluate_plan;

use crate::common::{Scenario, Suite, check_dir, render_diagnostics};

fn rust_fns(count: usize) -> String {
    let mut out = String::new();
    for idx in 1..=count {
        let _ = writeln!(out, "pub fn f{idx}() {{}}");
    }
    out
}

fn check_cached(repo: &Scenario) -> Result<CheckReport, KibanError> {
    let plan = evaluate_plan(repo.path(), &BuiltinPackSource)?;
    run_check(
        repo.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Enabled,
            cache_file: Some(repo.cache_file()),
            remote_cache: None,
            selectors: Vec::new(),
        },
    )
}

#[test]
fn subtracts_inline_cfg_test_skips_moved_tests_and_rejects_cfg_not_test() {
    let suite = Suite::new("rust-structure").expect("must create suite");
    let repo = suite.scenario("cfg-test").expect("must create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            disable { "rust/inline-test-module" }
        "#},
    )
    .expect("must write kiban.luau");

    let mut config_rs = rust_fns(600);
    config_rs.push_str(indoc! {"
        #[cfg(test)]
        mod tests {
    "});
    config_rs.push_str(&rust_fns(300));
    config_rs.push_str("}\n");
    repo.file("src/config.rs", config_rs)
        .expect("must write src/config.rs");
    repo.file(
        "src/git.rs",
        indoc! {"
            #[cfg(test)]
            mod tests;
        "},
    )
    .expect("must write src/git.rs");
    let mut git_tests = String::from("mod helpers;\n");
    git_tests.push_str(&rust_fns(1770));
    repo.file("src/git/tests.rs", git_tests)
        .expect("must write src/git/tests.rs");
    repo.file("src/git/tests/helpers.rs", rust_fns(900))
        .expect("must write src/git/tests/helpers.rs");

    let warn_only = check_dir(repo.path()).expect("check must succeed");
    assert!(!warn_only.has_errors(), "600-line warning must not fail");
    assert_snapshot!(
        "structure_warn_and_moved_tests",
        render_diagnostics(&warn_only.diagnostics)
    );

    let mut prod_rs = String::from(indoc! {"
        #[cfg(not(test))]
        mod real {
    "});
    prod_rs.push_str(&rust_fns(900));
    prod_rs.push_str("}\n");
    repo.file("src/prod.rs", prod_rs)
        .expect("must write src/prod.rs");

    let prod_fail = check_dir(repo.path()).expect("check must succeed");
    assert!(prod_fail.has_errors(), "cfg(not(test)) must fail");
    assert_snapshot!(
        "structure_cfg_not_test",
        render_diagnostics(&prod_fail.diagnostics)
    );
}

#[test]
fn strict_baseline_ratchet_never_mutates_and_enforces_exact_caps() {
    let suite = Suite::new("rust-structure").expect("must create suite");
    let repo = suite.scenario("baseline").expect("must create scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("must write kiban.luau");
    repo.file("src/big.rs", rust_fns(900))
        .expect("must write src/big.rs");

    let unlisted = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_unlisted_900",
        render_diagnostics(&unlisted.diagnostics)
    );

    let exact_baseline = indoc! {r#"
        [files]
        "src/big.rs" = 900
    "#};
    repo.file(".kiban/baseline.toml", exact_baseline)
        .expect("must write baseline");

    let cold = check_cached(&repo).expect("cold cached check must succeed");
    assert!(
        !cold.has_errors(),
        "exact baseline match must pass: {:?}",
        cold.diagnostics
    );

    let warm = check_cached(&repo).expect("warm cached check must succeed");
    assert!(
        warm.cache_hits > 0 && !warm.has_errors(),
        "warm cache must keep structure summaries: {:?}",
        warm.diagnostics
    );

    repo.file("src/big.rs", rust_fns(850))
        .expect("must shrink src/big.rs to 850");
    let loose = check_cached(&repo).expect("loose cached check must succeed");
    assert_snapshot!(
        "structure_loose_baseline",
        render_diagnostics(&loose.diagnostics)
    );
    assert_eq!(
        repo.read(".kiban/baseline.toml")
            .expect("baseline must remain readable"),
        exact_baseline,
        "kiban check must never mutate .kiban/baseline.toml"
    );

    repo.file("src/big.rs", rust_fns(920))
        .expect("must grow src/big.rs to 920");
    let grown = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_grown_past_baseline",
        render_diagnostics(&grown.diagnostics)
    );

    repo.file("src/big.rs", rust_fns(420))
        .expect("must shrink src/big.rs under fail limit");
    let under_limit = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_stale_under_limit",
        render_diagnostics(&under_limit.diagnostics)
    );

    repo.remove("src/big.rs").expect("must remove src/big.rs");
    let removed = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_stale_removed_file",
        render_diagnostics(&removed.diagnostics)
    );

    let empty_baseline = "[files]\n";
    repo.file(".kiban/baseline.toml", empty_baseline)
        .expect("must write empty baseline");
    let empty = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_empty_baseline",
        render_diagnostics(&empty.diagnostics)
    );
    assert_eq!(
        repo.read(".kiban/baseline.toml")
            .expect("empty baseline must remain untouched"),
        empty_baseline,
        "kiban check must never delete .kiban/baseline.toml"
    );
}

#[test]
fn inline_allow_requires_reason_and_permits_documented_exceptions() {
    let suite = Suite::new("rust-structure").expect("must create suite");
    let repo = suite.scenario("allow").expect("must create scenario");
    repo.file("src/big.rs", rust_fns(900))
        .expect("must write src/big.rs");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "rust/structure" {
                allow = {
                    ["src/big.rs"] = { max_lines = 1000, reason = "generated state table" },
                },
            }
        "#},
    )
    .expect("must write allow config");

    let allowed = check_dir(repo.path()).expect("check must succeed");
    assert!(
        !allowed.has_errors(),
        "permanent allow with reason must pass without baseline: {:?}",
        allowed.diagnostics
    );

    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "rust/structure" {
                allow = {
                    ["src/big.rs"] = { max_lines = 1000 },
                },
            }
        "#},
    )
    .expect("must write missing-reason config");

    let missing_reason = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_allow_missing_reason",
        render_diagnostics(&missing_reason.diagnostics)
    );
}

#[test]
fn enforces_directory_counts_and_dir_baseline() {
    let suite = Suite::new("rust-structure").expect("must create suite");
    let repo = suite.scenario("dirs").expect("must create scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("must write kiban.luau");
    for idx in 1..=13 {
        repo.file(format!("src/flat/m{idx}.rs"), "pub fn f() {}\n")
            .expect("must write flat module");
    }

    let flat_fail = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_dir_exceeds_limit",
        render_diagnostics(&flat_fail.diagnostics)
    );

    repo.file(
        ".kiban/baseline.toml",
        indoc! {r#"
            [directories]
            "src/flat" = 13
        "#},
    )
    .expect("must write dir baseline");
    let flat_ok = check_dir(repo.path()).expect("check must succeed");
    assert!(
        !flat_ok.has_errors(),
        "exact directory baseline must pass: {:?}",
        flat_ok.diagnostics
    );

    repo.remove("src/flat/m13.rs").expect("must remove m13.rs");
    let flat_stale = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_dir_stale_baseline",
        render_diagnostics(&flat_stale.diagnostics)
    );
}

#[test]
fn warns_on_flat_directory_threshold() {
    let suite = Suite::new("rust-structure").expect("must create suite");
    let repo = suite.scenario("warn-dirs").expect("must create scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("must write kiban.luau");
    for idx in 1..=9 {
        repo.file(format!("src/flat/m{idx}.rs"), "pub fn f() {}\n")
            .expect("must write flat module");
    }

    let warn_only = check_dir(repo.path()).expect("check must succeed");
    assert!(
        !warn_only.has_errors(),
        "9 files must only warn below max_dir_files=12: {:?}",
        warn_only.diagnostics
    );
    let warn_only_matched = warn_only
        .diagnostics
        .iter()
        .any(|diag| diag.message.contains("warns over 8, fails over 12"));
    assert!(
        warn_only_matched,
        "expected directory warn diagnostic: {:?}",
        warn_only.diagnostics
    );

    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "rust/structure" {
              warn_dir_files = 8,
              max_dir_files = 0,
            }
        "#},
    )
    .expect("must update kiban.luau");
    let warn_without_fail = check_dir(repo.path()).expect("check must succeed");
    assert!(!warn_without_fail.has_errors());
    let warn_no_fail_matched = warn_without_fail
        .diagnostics
        .iter()
        .any(|diag| diag.message.contains("warns over 8"));
    assert!(
        warn_no_fail_matched,
        "expected directory warning when max_dir_files=0: {:?}",
        warn_without_fail.diagnostics
    );
}

#[test]
fn rejects_unknown_baseline_keys() {
    let suite = Suite::new("rust-structure").expect("must create suite");
    let repo = suite
        .scenario("bad-baseline")
        .expect("must create scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("must write kiban.luau");
    repo.file(
        ".kiban/baseline.toml",
        indoc! {r#"
            [dirs]
            "src/flat" = 9
        "#},
    )
    .expect("must write unknown baseline key");
    let bad_baseline = check_dir(repo.path()).expect("check must succeed");
    assert!(
        bad_baseline
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains("invalid .kiban/baseline.toml")),
        "unknown [dirs] key must fail baseline parsing: {:?}",
        bad_baseline.diagnostics
    );
}

#[test]
fn enforces_single_integration_binary_and_generated_exclusions() {
    let suite = Suite::new("rust-structure").expect("must create suite");
    let repo = suite.scenario("single-it").expect("must create scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("must write kiban.luau");

    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
            edition = "2024"
        "#},
    )
    .expect("must write Cargo.toml without autotests");
    repo.file(
        "tests/a.rs",
        indoc! {"
            #[test]
            fn ok() {}
        "},
    )
    .expect("must write tests/a.rs");

    let missing_autotests = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "structure_missing_autotests",
        render_diagnostics(&missing_autotests.diagnostics)
    );

    repo.remove("tests/a.rs").expect("must remove tests/a.rs");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
            edition = "2024"
            autotests = false

            [[test]]
            name = "it"
            path = "tests/it/main.rs"
        "#},
    )
    .expect("must write single-it Cargo.toml");
    repo.file(
        "tests/it/main.rs",
        indoc! {"
            #[test]
            fn ok() {}
        "},
    )
    .expect("must write tests/it/main.rs");
    repo.file("testdata/broken/Cargo.toml", "not valid toml = [\n")
        .expect("must write broken fixture Cargo.toml");
    repo.file(
        "testdata/broken/tests/x.rs",
        indoc! {"
            #[test]
            fn fixture() {}
        "},
    )
    .expect("must write fixture test");

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(
        [
            "kiban".into(),
            "check".into(),
            "--dir".into(),
            repo.path().display().to_string(),
            "--no-cache".into(),
        ],
        &mut out,
        &mut err,
    );
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "single it binary with broken non-member fixture Cargo.toml must pass (stdout={}, stderr={})",
        String::from_utf8_lossy(&out),
        String::from_utf8_lossy(&err)
    );

    let generated = suite.scenario("generated").expect("must create scenario");
    generated
        .file(
            "kiban.luau",
            indoc! {r#"
                repo {
                    generated = { "tests/engine/*.rs", "src/gen/*.rs" },
                }
                use { "@std/rust" }
            "#},
        )
        .expect("must write generated kiban.luau");
    generated
        .file(
            "Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo"
                version = "0.0.0"
                edition = "2024"
            "#},
        )
        .expect("must write Cargo.toml");
    generated
        .file("src/gen/big.rs", rust_fns(900))
        .expect("must write generated big.rs");
    generated
        .file(
            "tests/engine/generated.rs",
            indoc! {"
                #[test]
                fn gen() {}
            "},
        )
        .expect("must write generated test");

    let generated_ok = check_dir(generated.path()).expect("check must succeed");
    assert!(
        !generated_ok.has_errors(),
        "generated paths must be excluded from rust/structure: {:?}",
        generated_ok.diagnostics
    );
}
