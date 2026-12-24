use std::collections::BTreeSet;
use std::process::ExitCode;

use indoc::indoc;
use kiban::core::plan::Plan;
use kiban::engine::engine::CheckReport;
use rstest::rstest;
use serde_json::json;

use crate::common::{Suite, check_dir, run_kiban_bin};

fn hit_rules(report: &CheckReport) -> BTreeSet<String> {
    report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.clone())
        .collect()
}

fn has_rule_msg(report: &CheckReport, rule: &str, needle: &str) -> bool {
    report
        .diagnostics
        .iter()
        .any(|d| d.rule_id == rule && d.message.contains(needle))
}

#[rstest]
#[case::for_array_assert(
    indoc! {"
        #[test]
        fn table() {
            for x in [1, 2] {
                assert_eq!(x, x);
            }
        }
    "},
    true
)]
#[case::for_vec_iter_panic(
    indoc! {r#"
        #[test]
        fn vec_loop() {
            for (i, x) in vec![1, 2].iter().enumerate() {
                if *x == 0 { panic!("bad {i}"); }
            }
        }
    "#},
    true
)]
#[case::for_const_ref_unwrap_err(
    indoc! {"
        #[test]
        fn const_loop() {
            const CASES: &[i32] = &[1, 2];
            for c in &CASES {
                Err::<i32, i32>(*c).unwrap_err();
            }
        }
    "},
    true
)]
#[case::for_let_push_snapshot_join(
    indoc! {r#"
        #[test]
        fn push_join() {
            let cases = ["a", "b"];
            let mut out = Vec::new();
            for c in cases.iter().copied() {
                out.push(c);
            }
            insta::assert_snapshot!(out.join("\n"));
        }
    "#},
    true
)]
#[case::helper_tuple_slice_param(
    indoc! {"
        fn check_cases(cases: &[(&str, i32)]) {
            for (_, v) in cases.iter() {
                assert!(*v > 0);
            }
        }
    "},
    true
)]
#[case::helper_tuple_array_param(
    indoc! {"
        fn check_arr(cases: [(i32, i32); 2]) {
            for pair in cases {
                assert_eq!(pair.0, pair.1);
            }
        }
    "},
    true
)]
#[case::let_map_snapshot_join(
    indoc! {r#"
        #[test]
        fn mapped_join() {
            let lines: Vec<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
            assert_snapshot!(lines.join("\n"));
        }
    "#},
    true
)]
#[case::let_flat_map_assert_ident(
    indoc! {"
        #[test]
        fn mapped_assert() {
            let got: Vec<i32> = vec![1, 2].into_iter().flat_map(Some).collect();
            assert_eq!(got.len(), 2);
        }
    "},
    true
)]
#[case::inline_snapshot_macro_join(
    indoc! {r#"
        #[test]
        fn inline_snap() {
            insta::assert_snapshot!(["a", "b"].iter().map(|x| *x).collect::<Vec<_>>().join("\n"));
        }
    "#},
    true
)]
#[case::clean_non_case_loop(
    indoc! {"
        #[test]
        fn clean_loop(items: Vec<i32>) {
            for x in items {
                let _ = x + 1;
            }
        }
    "},
    false
)]
fn rust_test_case_loop_variants(#[case] src: &str, #[case] expected: bool) {
    let suite = Suite::new("s9-test-loops").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("kiban.luau");
    repo.file("tests/cases.rs", src).expect("cases.rs");
    let report = check_dir(repo.path()).expect("check");
    assert_eq!(
        hit_rules(&report).contains("rust/no-test-case-loop"),
        expected,
        "diags={:?}",
        report.diagnostics
    );
}

#[rstest]
#[case::let_underscore_expect_err(
    "src/lib.rs",
    indoc! {r#"
        #[cfg(test)]
        mod tests {
            #[test]
            fn bad() {
                let _ = Err::<(), &str>("boom").expect_err("err");
            }
        }
    "#},
    "rust/no-discarded-test-error",
    true
)]
#[case::vec_concat_join(
    "src/lib.rs",
    indoc! {r#"
        pub fn s() -> String {
            vec!["a", "b"].concat()
        }
    "#},
    "rust/no-literal-line-join",
    true
)]
#[case::const_binding_join(
    "src/lib.rs",
    indoc! {r#"
        pub fn s() -> String {
            const LINES: &[&str] = &["a", "b"];
            LINES.join("\n")
        }
    "#},
    "rust/no-literal-line-join",
    true
)]
#[case::let_binding_paren_join(
    "src/lib.rs",
    indoc! {r#"
        pub fn s() -> String {
            let lines = (["a", "b"]);
            lines.join("")
        }
    "#},
    "rust/no-literal-line-join",
    true
)]
#[case::binary_to_owned_plus(
    "src/lib.rs",
    indoc! {r#"
        pub fn s() -> String {
            "a".to_owned() + "b"
        }
    "#},
    "rust/no-literal-line-join",
    true
)]
#[case::binary_string_from_plus(
    "src/lib.rs",
    indoc! {r#"
        pub fn s() -> String {
            String::from("a") + "b"
        }
    "#},
    "rust/no-literal-line-join",
    true
)]
#[case::doctest_manifest_dir_allowed(
    "src/lib.rs",
    indoc! {r#"
        #[cfg(doctest)]
        mod doc_checks {
            #[test]
            fn ok() {
                let _ = env!("CARGO_MANIFEST_DIR");
            }
        }
    "#},
    "rust/no-raw-manifest-dir-in-tests",
    false
)]
#[case::raw_str_manifest_dir_flagged(
    "src/lib.rs",
    indoc! {r##"
        #[cfg(test)]
        mod tests {
            #[test]
            fn bad() {
                let _ = core::env!(r#"CARGO_MANIFEST_DIR"#);
            }
        }
    "##},
    "rust/no-raw-manifest-dir-in-tests",
    true
)]
#[case::stuttering_call_flagged(
    "src/lib.rs",
    "pub fn run() { foo::foo(1); }\n",
    "rust/no-stuttering-call",
    true
)]
#[case::type_ctor_not_stuttering(
    "src/lib.rs",
    "pub fn run() { let _ = Foo::Foo(1); }\n",
    "rust/no-stuttering-call",
    false
)]
#[case::tuple_clone_fanout_flagged(
    "src/lib.rs",
    "pub fn dup(x: String) -> (String, String, String) { (x.clone(), x.clone(), x.clone()) }\n",
    "rust/no-tuple-clone-fanout",
    true
)]
#[case::tuple_two_clones_ok(
    "src/lib.rs",
    "pub fn dup(x: String, y: String) -> (String, String, String) { (x.clone(), x.clone(), y.clone()) }\n",
    "rust/no-tuple-clone-fanout",
    false
)]
fn rust_parity_edge_cases(
    #[case] rel_path: &str,
    #[case] src: &str,
    #[case] rule_id: &str,
    #[case] expected: bool,
) {
    let suite = Suite::new("s9-rust-parity-edges").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("kiban.luau");
    repo.file(rel_path, src).expect("src");
    let report = check_dir(repo.path()).expect("check");
    assert_eq!(
        hit_rules(&report).contains(rule_id),
        expected,
        "rule={rule_id} diags={:?}",
        report.diagnostics
    );
}

#[rstest]
#[case::long_embedded_multiline(
    indoc! {r#"
        let doc = """
        1
        2
        3
        4
        5
        """
    "#},
    "swift/long-embedded-text",
    true
)]
#[case::escaped_quote_with_hash_run(
    r##"let s = "he said \"hi\"#""##,
    "swift/no-escaped-quote",
    true
)]
#[case::escaped_quote_and_newline_skips_raw_fix(
    r#"let s = "a\n\"b\"""#,
    "swift/no-escaped-quote",
    false
)]
#[case::non_trailing_escaped_newline(r#"let s = "a\nb""#, "swift/no-escaped-newline", true)]
#[case::crlf_literal_allowed(r#"let s = "a\r\nb""#, "swift/no-escaped-newline", false)]
#[case::repeating_newline_ctor(
    r#"let s = String(repeating: "\n", count: 3)"#,
    "swift/no-escaped-newline",
    true
)]
#[case::consecutive_literal_appends(
    indoc! {r#"
        func build() {
            var out = ""
            out.append("a\n")
            out.append("b\n")
        }
    "#},
    "swift/no-escaped-newline",
    true
)]
#[case::bare_newline_appends(
    indoc! {r#"
        func build() {
            var out = ""
            out.append("\n")
            out.append("\n")
        }
    "#},
    "swift/no-escaped-newline",
    true
)]
#[case::inline_array_joined_newline(
    r#"let s = ["a", "b"].joined(separator: "\n")"#,
    "swift/no-literal-line-join",
    true
)]
#[case::inline_array_joined_empty(
    r#"let s = ["a", "b"].joined()"#,
    "swift/no-literal-line-join",
    true
)]
#[case::let_array_joined_empty_sep(
    indoc! {r#"
        func build() -> String {
            let lines = ["a", "b"]
            return lines.joined(separator: "")
        }
    "#},
    "swift/no-literal-line-join",
    true
)]
#[case::non_literal_array_joined_ok(
    r#"let s = ["a", dynamicVal].joined(separator: "\n")"#,
    "swift/no-literal-line-join",
    false
)]
fn swift_string_parity_cases(#[case] src: &str, #[case] rule_id: &str, #[case] expected: bool) {
    let suite = Suite::new("s9-swift-strings").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/swift" }
            configure "swift/long-embedded-text" { max_lines = 4 }
        "#},
    )
    .expect("kiban.luau");
    repo.file("Sources/App/Text.swift", src)
        .expect("Text.swift");
    let report = check_dir(repo.path()).expect("check");
    assert_eq!(
        hit_rules(&report).contains(rule_id),
        expected,
        "rule={rule_id} diags={:?}",
        report.diagnostics
    );
}

#[test]
fn cargo_guards_check_parent_paths_fixture_suffixes_and_musl_allocator() {
    let suite = Suite::new("s9-cargo-guards").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "rust/structure" {
                cargo_parent_paths = { allow_paths = { "crates/allowed/**" } },
                fixture_suffixes = { allowed_asset_suffixes = { ".json" } },
            }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/a", "crates/allowed"]
            exclude = ["tools/standalone"]
        "#},
    )
    .expect("root Cargo.toml");
    repo.file(
        "crates/a/Cargo.toml",
        indoc! {r#"
            [package]
            name = "a"
            version = "0.1.0"
            edition = "2021"

            [dependencies]
            other = { path = "../b" }

            [target.'cfg(unix)'.dev-dependencies]
            dev_other = { path = "../dev_b" }

            [patch.crates-io]
            patched = { path = "../patched" }
        "#},
    )
    .expect("crates/a/Cargo.toml");
    repo.file("crates/a/src/lib.rs", "pub fn a() {}\n")
        .expect("a/lib.rs");
    repo.file(
        "crates/allowed/Cargo.toml",
        indoc! {r#"
            [package]
            name = "allowed"
            version = "0.1.0"
            edition = "2021"

            [dependencies]
            ok = { path = "../b" }
        "#},
    )
    .expect("allowed Cargo.toml");
    repo.file("crates/allowed/src/lib.rs", "pub fn ok() {}\n")
        .expect("allowed/lib.rs");
    repo.file(
        "tools/standalone/Cargo.toml",
        indoc! {r#"
            [workspace]
            [package]
            name = "standalone"
            version = "0.1.0"
            edition = "2021"

            [dependencies]
            ok = { path = "../../crates/a" }
        "#},
    )
    .expect("standalone Cargo.toml");
    repo.file("tests/fixtures/bad.rs.fixture", "fn x() {}\n")
        .expect("fixture suffix");
    repo.file("tests/fixtures/bad.rs.txt", "fn x() {}\n")
        .expect("double ext txt");
    repo.file("crates/a/src/assets/notes.txt", "plain\n")
        .expect("asset txt");
    repo.file("tests/fixtures/LICENSE.txt", "MIT\n")
        .expect("license txt");
    repo.file("tests/fixtures/wrong.yaml", "a: 1\n")
        .expect("disallowed suffix");
    repo.file("tests/fixtures/good.json", "{}\n")
        .expect("allowed suffix");
    repo.file(
        ".config/ver.toml",
        indoc! {r#"
            [assets.linux]
            triple = "x86_64-unknown-linux-musl"
        "#},
    )
    .expect("ver.toml");

    let report = check_dir(repo.path()).expect("check");
    assert!(has_rule_msg(&report, "rust/structure", "climbs with '..'"));
    assert!(has_rule_msg(&report, "rust/structure", ".fixture suffix"));
    assert!(has_rule_msg(&report, "rust/structure", ".txt suffix"));
    assert!(has_rule_msg(
        &report,
        "rust/structure",
        "allowed_asset_suffixes"
    ));
    assert!(has_rule_msg(
        &report,
        "rust/structure",
        "musl allocator dependency"
    ));
    assert!(has_rule_msg(
        &report,
        "rust/structure",
        "#[global_allocator]"
    ));
}

#[rstest]
#[case::opt_out_missing_reason(
    indoc! {r#"
        [package]
        name = "app"
        version = "0.1.0"
        edition = "2021"

        [package.metadata.musl-allocator]
        allow_default = true
        reason = "   "
    "#},
    "pub fn main() {}\n",
    true
)]
#[case::opt_out_with_reason(
    indoc! {r#"
        [package]
        name = "app"
        version = "0.1.0"
        edition = "2021"

        [package.metadata.musl-allocator]
        allow_default = true
        reason = "short-lived cli"
    "#},
    "pub fn main() {}\n",
    false
)]
#[case::mimalloc_and_global_allocator_present(
    indoc! {r#"
        [package]
        name = "app"
        version = "0.1.0"
        edition = "2021"

        [target.'cfg(target_env = "musl")'.dependencies]
        alloc = { package = "mimalloc", version = "0.1" }
    "#},
    indoc! {"
        #[global_allocator]
        static ALLOC: () = ();
    "},
    false
)]
fn musl_allocator_yaml_and_opt_out_cases(
    #[case] manifest: &str,
    #[case] main_rs: &str,
    #[case] expect_error: bool,
) {
    let suite = Suite::new("s9-musl-cases").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("kiban.luau");
    repo.file(".config/ver.yaml", "target: x86_64-unknown-linux-musl\n")
        .expect("ver.yaml");
    repo.file("Cargo.toml", manifest).expect("Cargo.toml");
    repo.file("src/main.rs", main_rs).expect("src/main.rs");

    let report = check_dir(repo.path()).expect("check");
    assert_eq!(
        has_rule_msg(&report, "rust/structure", "musl"),
        expect_error,
        "diags={:?}",
        report.diagnostics
    );
}

#[test]
fn no_lsp_flag_bypasses_malformed_lsp_clients_config() {
    let suite = Suite::new("s9-no-lsp-bypass").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "lsp_clients" { unknown_key = true }
        "#},
    )
    .expect("kiban.luau");
    repo.file("src/lib.rs", "pub fn ok() -> i32 { 1 }\n")
        .expect("lib.rs");

    let dir_str = repo.path().display().to_string();
    let (code, _, stderr) = run_kiban_bin(&["check", "--dir", &dir_str, "--no-lsp"]);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
}

#[test]
fn review_regressions_preserve_partial_plan_nix_inherit_from_prod_loops_and_ts_dir_caps() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "lsp".to_owned(),
        json!({ "debounce_ms": 500, "skip_peers_on_syntax_error": "yes" }),
    );
    let lsp = plan.resolve_lsp_policy();
    assert_eq!(lsp.debounce_ms, 500);
    assert!(lsp.skip_peers_on_syntax_error);

    let suite = Suite::new("s9-kody-regressions").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust", "@std/nix" }
            configure "code/structure" {
                overrides = {
                    { glob = "web/**/*.ts", max_dir_files = 1 },
                },
            }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "src/lib.rs",
        indoc! {"
            pub fn validate(pairs: &[(&str, u32)]) {
                for p in pairs {
                    debug_assert!(p.1 > 0);
                }
            }
        "},
    )
    .expect("src/lib.rs");
    repo.file(
        "nix/ok.nix",
        "args: import nixpkgs { inherit (args) config overlays; }\n",
    )
    .expect("ok.nix");
    repo.file(
        "nix/bad.nix",
        "config: import nixpkgs { inherit (config) foo; }\n",
    )
    .expect("bad.nix");
    repo.file("web/a.ts", "export const a = 1;\n")
        .expect("a.ts");
    repo.file("web/b.ts", "export const b = 2;\n")
        .expect("b.ts");

    let report = check_dir(repo.path()).expect("check");
    assert!(!hit_rules(&report).contains("rust/no-test-case-loop"));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.rule_id == "nix/no-impure-nixpkgs-import" && d.path == "nix/bad.nix")
    );
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.rule_id == "nix/no-impure-nixpkgs-import" && d.path == "nix/ok.nix")
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.rule_id == "code/structure" && d.path == "web")
    );
}
