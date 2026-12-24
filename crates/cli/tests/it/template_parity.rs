use std::collections::BTreeSet;
use std::process::ExitCode;

use indoc::indoc;
use insta::assert_snapshot;
use kiban::core::plan::Severity;
use kiban::engine::engine::CheckReport;
use rstest::rstest;

use crate::common::{Suite, check_dir, render_diagnostics, run_kiban_bin};

fn rule_ids(report: &CheckReport) -> BTreeSet<String> {
    report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.clone())
        .collect()
}

#[rstest]
#[case::no_chained_unwrap(
    "src/lib.rs",
    indoc! {"
        pub fn f(x: Option<Option<i32>>) -> i32 {
            x.unwrap().unwrap()
        }
    "},
    "rust/no-chained-unwrap",
    true
)]
#[case::no_chained_unwrap_clean(
    "src/lib.rs",
    indoc! {"
        pub fn f(x: Option<Option<i32>>) -> Option<i32> {
            x?
        }
    "},
    "rust/no-chained-unwrap",
    false
)]
#[case::no_discarded_test_error(
    "tests/a.rs",
    indoc! {r#"
        #[test]
        fn bad() {
            let _: Result<(), &str> = Err("boom");
            Err::<(), &str>("boom").unwrap_err();
        }
    "#},
    "rust/no-discarded-test-error",
    true
)]
#[case::no_literal_line_join(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg() -> String {
            ["a", "b"].join("\n")
        }
    "#},
    "rust/no-literal-line-join",
    true
)]
#[case::no_raw_manifest_dir_in_it(
    "tests/it/foo.rs",
    indoc! {r#"
        #[test]
        fn bad() {
            let _p = env!("CARGO_MANIFEST_DIR");
        }
    "#},
    "rust/no-raw-manifest-dir-in-it",
    true
)]
#[case::no_raw_manifest_dir_in_tests(
    "src/lib.rs",
    indoc! {r#"
        #[cfg(test)]
        mod tests {
            #[test]
            fn bad() {
                let _p = env!("CARGO_MANIFEST_DIR");
            }
        }
    "#},
    "rust/no-raw-manifest-dir-in-tests",
    true
)]
#[case::no_stuttering_call(
    "src/lib.rs",
    indoc! {"
        pub fn f(s: &str) -> String {
            unindent::unindent(s)
        }
    "},
    "rust/no-stuttering-call",
    true
)]
#[case::no_tuple_clone_fanout(
    "src/lib.rs",
    indoc! {"
        pub fn f(v: String) -> (String, String, String) {
            (v.clone(), v.clone(), v.clone())
        }
    "},
    "rust/no-tuple-clone-fanout",
    true
)]
#[case::no_test_case_loop(
    "tests/a.rs",
    indoc! {"
        #[test]
        fn bad() {
            for input in [1, 2, 3] {
                assert!(input > 0);
            }
        }
    "},
    "rust/no-test-case-loop",
    true
)]
fn rust_parity_rules_match_positive_and_negative_cases(
    #[case] rel_path: &str,
    #[case] src: &str,
    #[case] expected_rule: &str,
    #[case] should_hit: bool,
) {
    let suite = Suite::new("s9-rust-parity").expect("create suite");
    let repo = suite.scenario("case").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            disable { "duplicates", "rust/structure" }
        "#},
    )
    .expect("write kiban.luau");
    repo.file(rel_path, src).expect("write source");

    let report = check_dir(repo.path()).expect("check must succeed");
    let hits = rule_ids(&report);
    assert_eq!(
        hits.contains(expected_rule),
        should_hit,
        "rule {expected_rule} expectation mismatch; actual hits: {hits:?}"
    );
}

#[rstest]
#[case::adhoc_codesign(
    indoc! {"
        #!/usr/bin/env bash
        codesign --force --sign - target/app
    "},
    true
)]
#[case::real_identity_codesign(
    indoc! {"
        #!/usr/bin/env bash
        codesign --force --sign 'Developer ID Application: Example' target/app
    "},
    false
)]
fn shell_no_adhoc_codesign_matches_cases(#[case] src: &str, #[case] should_hit: bool) {
    let suite = Suite::new("s9-shell-parity").expect("create suite");
    let repo = suite.scenario("case").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/shell" }
            disable { "duplicates" }
        "#},
    )
    .expect("write kiban.luau");
    repo.file("scripts/sign.sh", src).expect("write script");

    let report = check_dir(repo.path()).expect("check must succeed");
    assert_eq!(
        rule_ids(&report).contains("shell/no-adhoc-codesign"),
        should_hit,
        "shell/no-adhoc-codesign mismatch: {:?}",
        report.diagnostics
    );
}

#[rstest]
#[case::no_bare_dot_src("{ src = ./.; }", "nix/no-bare-dot-src", true)]
#[case::no_bare_dot_src_clean(
    "{ src = lib.fileset.toSource { root = ./.; }; }",
    "nix/no-bare-dot-src",
    false
)]
#[case::no_impure_nixpkgs_import(
    r#"{ nixpkgs }: import nixpkgs { system = "x86_64-linux"; }"#,
    "nix/no-impure-nixpkgs-import",
    true
)]
#[case::no_impure_nixpkgs_import_clean(
    r#"{ nixpkgs }: import nixpkgs { system = "x86_64-linux"; config = { }; overlays = [ ]; }"#,
    "nix/no-impure-nixpkgs-import",
    false
)]
#[case::no_inline_derivation_in_list(
    r#"{ pkgs }: [ (pkgs.writeShellScriptBin "hi" "echo hi") ]"#,
    "nix/no-inline-derivation-in-list",
    true
)]
#[case::no_lookup_path(
    "import <nixpkgs> { config = { }; overlays = [ ]; }",
    "nix/no-lookup-path",
    true
)]
#[case::no_nested_shallow_update(
    "{ a }: a // { nested = { x = 1; }; }",
    "nix/no-nested-shallow-update",
    true
)]
#[case::no_rec("rec { a = 1; b = a; }", "nix/no-rec", true)]
#[case::no_substitute_all(
    "{ pkgs }: pkgs.substituteAll { src = ./a; }",
    "nix/no-substitute-all",
    true
)]
#[case::no_unquoted_url("{ url = https://example.com/a.tar.gz; }", "nix/no-unquoted-url", true)]
#[case::no_with("{ pkgs }: with pkgs; [ git ]", "nix/no-with", true)]
#[case::use_import_toml_json(
    "{ lib }: builtins.fromTOML (builtins.readFile ./Cargo.toml)",
    "nix/use-import-toml-json",
    true
)]
fn nix_parity_rules_match_positive_and_negative_cases(
    #[case] src: &str,
    #[case] expected_rule: &str,
    #[case] should_hit: bool,
) {
    let suite = Suite::new("s9-nix-parity").expect("create suite");
    let repo = suite.scenario("case").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/nix" }
            disable { "duplicates" }
        "#},
    )
    .expect("write kiban.luau");
    repo.file("default.nix", src).expect("write nix file");

    let report = check_dir(repo.path()).expect("check must succeed");
    let hits = rule_ids(&report);
    assert_eq!(
        hits.contains(expected_rule),
        should_hit,
        "rule {expected_rule} mismatch; actual hits: {hits:?}"
    );
}

#[rstest]
#[case::if_else_enum_chain(
    "Sources/App/Main.swift",
    indoc! {r#"
        func label(_ s: State) -> String {
            if s == .ready {
                return "ok"
            } else if s == .failed {
                return "err"
            } else {
                return "other"
            }
        }
    "#},
    "swift/if-else-enum-chain",
    true
)]
#[case::no_escaped_newline(
    "Sources/App/Main.swift",
    indoc! {r#"
        let msg = "line1\nline2"
    "#},
    "swift/no-escaped-newline",
    true
)]
#[case::no_escaped_quote(
    "Sources/App/Main.swift",
    indoc! {r#"
        let msg = "say \"hello\""
    "#},
    "swift/no-escaped-quote",
    true
)]
#[case::no_fatal_error(
    "Sources/App/Main.swift",
    "func boom() { fatalError(\"unreachable\") }\n",
    "swift/no-fatal-error",
    true
)]
#[case::no_fatal_error_ignored_in_tests(
    "Tests/AppTests/MainTests.swift",
    "func boom() { fatalError(\"unreachable\") }\n",
    "swift/no-fatal-error",
    false
)]
#[case::no_force_cast(
    "Sources/App/Main.swift",
    "let n = anyVal as! Int\n",
    "swift/no-force-cast",
    true
)]
#[case::no_legacy_lock(
    "Sources/App/Main.swift",
    "let lock = NSLock()\n",
    "swift/no-legacy-lock",
    true
)]
#[case::no_literal_line_join(
    "Sources/App/Main.swift",
    "let out = [\"a\", \"b\"].joined(separator: \"\\n\")\n",
    "swift/no-literal-line-join",
    true
)]
#[case::placeholder_name(
    "Sources/App/Main.swift",
    "struct SessionHelper {}\n",
    "swift/placeholder-name",
    true
)]
#[case::placeholder_name_exempt(
    "Sources/App/Main.swift",
    "struct Metadata {}\n",
    "swift/placeholder-name",
    false
)]
#[case::switch_case_if_else(
    "Sources/App/Main.swift",
    indoc! {"
        func pick(_ s: State, _ ok: Bool) -> Int {
            switch s {
            case .ready:
                if ok {
                    return 1
                } else {
                    return 2
                }
            default:
                return 0
            }
        }
    "},
    "swift/switch-case-if-else",
    true
)]
fn swift_parity_rules_match_positive_and_negative_cases(
    #[case] rel_path: &str,
    #[case] src: &str,
    #[case] expected_rule: &str,
    #[case] should_hit: bool,
) {
    let suite = Suite::new("s9-swift-parity").expect("create suite");
    let repo = suite.scenario("case").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/swift" }
            disable { "duplicates" }
        "#},
    )
    .expect("write kiban.luau");
    repo.file(rel_path, src).expect("write swift file");

    let report = check_dir(repo.path()).expect("check must succeed");
    let hits = rule_ids(&report);
    assert_eq!(
        hits.contains(expected_rule),
        should_hit,
        "rule {expected_rule} mismatch; actual hits: {hits:?}"
    );
}

#[test]
fn swift_escaped_quote_autofix_rewrites_to_extended_delimiter() {
    let suite = Suite::new("s9-swift-fix").expect("create suite");
    let repo = suite.scenario("quote").expect("create scenario");
    repo.file("kiban.luau", "use { \"@std/swift\" }\n")
        .expect("write kiban.luau");
    repo.file(
        "Sources/App/Msg.swift",
        indoc! {r#"
            let msg = "say \"hello\""
        "#},
    )
    .expect("write swift file");

    let dir_str = repo.path().display().to_string();
    let (code, _stdout, stderr) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--fix", "--no-cache"]);
    assert_eq!(code, ExitCode::SUCCESS, "autofix failed: {stderr}");
    assert_snapshot!(
        "s9_swift_autofix_quote",
        repo.read("Sources/App/Msg.swift").expect("read fixed file")
    );
}

#[test]
fn structure_parity_checks_test_files_cargo_paths_fixture_suffixes_musl_and_polyglot() {
    let suite = Suite::new("s9-structure-parity").expect("create suite");
    let repo = suite.scenario("all").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            disable { "duplicates" }
            configure "rust/structure" {
                test_warn_lines = 5,
                test_max_lines = 10,
            }
            configure "code/structure" {
                warn_lines = 3,
                max_lines = 5,
                languages = {
                    swift = { warn_lines = 2, max_lines = 4 },
                },
                overrides = {
                    { glob = "web/exempt/**", max_lines = 0 },
                },
            }
        "#},
    )
    .expect("write kiban.luau");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/app"]
        "#},
    )
    .expect("write root Cargo.toml");
    repo.file(
        "crates/app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "0.1.0"
            [dependencies]
            sibling = { path = "../sibling" }
            [[test]]
            name = "it"
            path = "tests/it/main.rs"
            [[test]]
            name = "alloc"
            path = "tests/alloc.rs"
            harness = false
        "#},
    )
    .expect("write member Cargo.toml");
    repo.file("crates/app/src/lib.rs", "pub fn ok() {}\n")
        .expect("write lib.rs");
    repo.file("crates/app/src/main.rs", "fn main() {}\n")
        .expect("write main.rs");
    repo.file("crates/app/tests/alloc.rs", "fn main() {}\n")
        .expect("write alloc.rs");
    repo.file(
        "crates/app/tests/it/main.rs",
        indoc! {"
            fn t1() {}
            fn t2() {}
            fn t3() {}
            fn t4() {}
            fn t5() {}
            fn t6() {}
            fn t7() {}
            fn t8() {}
            fn t9() {}
            fn t10() {}
            fn t11() {}
        "},
    )
    .expect("write oversized test file");
    repo.file("crates/app/tests/fixtures/bad.rs.fixture", "fn a() {}\n")
        .expect("write .fixture");
    repo.file("crates/app/tests/fixtures/notes.txt", "plain\n")
        .expect("write .txt");
    repo.file(
        ".config/ver.toml",
        indoc! {r#"
            [release]
            targets = ["x86_64-unknown-linux-musl"]
        "#},
    )
    .expect("write ver.toml");
    repo.file(
        "Sources/App/Big.swift",
        indoc! {"
            let a = 1
            let b = 2
            let c = 3
            let d = 4
            let e = 5
        "},
    )
    .expect("write swift file");
    repo.file(
        "web/exempt/gen.ts",
        indoc! {"
            export const a = 1;
            export const b = 2;
            export const c = 3;
            export const d = 4;
            export const e = 5;
            export const f = 6;
        "},
    )
    .expect("write exempt ts file");

    let report = check_dir(repo.path()).expect("check must succeed");
    assert_snapshot!(
        "s9_structure_and_polyglot_parity",
        render_diagnostics(&report.diagnostics)
    );
}

#[rstest]
#[case::base_stays_warn(
    indoc! {r#"
        repo { default_branch = "main" }
        use { "@std/rust" }
        ignore { { paths = { "never-matches/**" }, reason = "unused" } }
    "#},
    Severity::Warn
)]
#[case::strict_repo_promotes_to_error(
    indoc! {r#"
        repo { default_branch = "main", strict = true }
        use { "@std/rust" }
        ignore { { paths = { "never-matches/**" }, reason = "unused" } }
    "#},
    Severity::Error
)]
#[case::strict_pack_promotes_to_error(
    indoc! {r#"
        use { "@std/rust", "@std/strict-gates" }
        ignore { { paths = { "never-matches/**" }, reason = "unused" } }
    "#},
    Severity::Error
)]
#[case::explicit_override_wins_under_strict(
    indoc! {r#"
        repo { default_branch = "main", strict = true }
        use { "@std/rust" }
        ignore { { paths = { "never-matches/**" }, reason = "unused", on_unused = "warn" } }
    "#},
    Severity::Warn
)]
fn strict_profile_promotes_audits_while_respecting_explicit_overrides(
    #[case] config: &str,
    #[case] expected_severity: Severity,
) {
    let suite = Suite::new("s9-strict-profile").expect("create suite");
    let repo = suite.scenario("case").expect("create scenario");
    repo.file("kiban.luau", config).expect("write kiban.luau");
    repo.file("src/lib.rs", "pub fn ok() {}\n")
        .expect("write lib.rs");

    let report = check_dir(repo.path()).expect("check must succeed");
    let ignore_diags: Vec<Severity> = report
        .diagnostics
        .iter()
        .filter(|d| d.rule_id == "kiban/unused-ignore")
        .map(|d| d.severity)
        .collect();
    assert_eq!(
        ignore_diags,
        vec![expected_severity],
        "expected kiban/unused-ignore severity {expected_severity:?}, got {:?}",
        report.diagnostics
    );
}
