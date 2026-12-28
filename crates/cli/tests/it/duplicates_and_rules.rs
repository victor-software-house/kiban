use indoc::{formatdoc, indoc};
use kiban::core::plan::Severity;
use rstest::rstest;

use crate::common::{Fixture, ReportExt};

const DUP_RULE: &str = "duplicates";
const REGEX_RULE: &str = "rust/regex-quality";
const COMMENT_RULE: &str = "comments/no-history";

const RUST_SMALL_FN_A: &str = indoc! {"
    pub fn score_alpha(values: &[u32], scale: u32) -> u32 {
        let mut total = 0u32;
        for &item in values {
            if item > 10 {
                total = total.saturating_add(item.saturating_mul(scale));
            }
        }
        total
    }
"};

const RUST_SMALL_FN_B: &str = indoc! {"
    pub fn score_beta(items: &[u32], factor: u32) -> u32 {
        let mut sum = 0u32;
        for &elem in items {
            if elem > 99 {
                sum = sum.saturating_add(elem.saturating_mul(factor));
            }
        }
        sum
    }
"};

const RUST_SMALL_FN_C: &str = indoc! {"
    pub fn score_gamma(nums: &[u32], mult: u32) -> u32 {
        let mut acc = 0u32;
        for &val in nums {
            if val > 5 {
                acc = acc.saturating_add(val.saturating_mul(mult));
            }
        }
        acc
    }
"};

const RUST_LARGE_FN_A: &str = indoc! {r#"
    pub fn normalize_record_a(name: &str, tags: &[&str], limit: usize) -> Vec<String> {
        let mut out = Vec::new();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return out;
        }
        for raw in tags {
            let clean = raw.trim().to_ascii_lowercase();
            if clean.is_empty() || clean == trimmed {
                continue;
            }
            out.push(format!("{trimmed}:{clean}"));
            if out.len() >= limit {
                break;
            }
        }
        out
    }
"#};

const RUST_LARGE_FN_B: &str = indoc! {r#"
    pub fn normalize_record_b(label: &str, entries: &[&str], cap: usize) -> Vec<String> {
        let mut items = Vec::new();
        let head = label.trim();
        if head.is_empty() {
            return items;
        }
        for entry in entries {
            let norm = entry.trim().to_ascii_lowercase();
            if norm.is_empty() || norm == head {
                continue;
            }
            items.push(format!("{head}:{norm}"));
            if items.len() >= cap {
                break;
            }
        }
        items
    }
"#};

#[test]
fn duplicates_tiered_severity_warns_on_small_pair_and_errors_on_triple_or_large_pair() {
    let pair = Fixture::rust("dup-rust-small-pair")
        .file("src/a.rs", RUST_SMALL_FN_A)
        .file("src/b.rs", RUST_SMALL_FN_B)
        .check();
    let pair_diags = pair.rule_diags(DUP_RULE);
    assert_eq!(
        pair_diags.len(),
        2,
        "expected 2 peer diagnostics: {pair_diags:?}"
    );
    assert!(
        pair_diags.iter().all(|d| d.severity == Severity::Warn),
        "small 2-copy clone must warn: {pair_diags:?}"
    );
    assert!(!pair.has_errors(), "small 2-copy clone must not fail");

    let triple = Fixture::rust("dup-rust-triple")
        .file("src/a.rs", RUST_SMALL_FN_A)
        .file("src/b.rs", RUST_SMALL_FN_B)
        .file("src/c.rs", RUST_SMALL_FN_C)
        .check();
    let triple_diags = triple.rule_diags(DUP_RULE);
    assert_eq!(
        triple_diags.len(),
        3,
        "expected 3 peer diagnostics: {triple_diags:?}"
    );
    assert!(
        triple_diags.iter().all(|d| d.severity == Severity::Error),
        "3-copy clone must hard error: {triple_diags:?}"
    );

    let large_pair = Fixture::rust("dup-rust-large-pair")
        .file("src/a.rs", RUST_LARGE_FN_A)
        .file("src/b.rs", RUST_LARGE_FN_B)
        .check();
    let large_diags = large_pair.rule_diags(DUP_RULE);
    assert_eq!(
        large_diags.len(),
        2,
        "expected 2 peer diagnostics: {large_diags:?}"
    );
    assert!(
        large_diags.iter().all(|d| d.severity == Severity::Error),
        "large 2-copy clone must hard error: {large_diags:?}"
    );
}

#[rstest]
#[case::typescript(
    r#"use { "@std/bun" }"#,
    "src/a.ts",
    indoc! {"
        export function formatAlpha(items: string[], maxLen: number): string[] {
          const out: string[] = [];
          for (const raw of items) {
            const clean = raw.trim().toLowerCase();
            if (clean.length === 0) continue;
            out.push(clean);
            if (out.length >= maxLen) break;
          }
          return out;
        }
    "},
    "src/b.ts",
    indoc! {"
        export function formatBeta(entries: string[], limit: number): string[] {
          const result: string[] = [];
          for (const item of entries) {
            const norm = item.trim().toLowerCase();
            if (norm.length === 0) continue;
            result.push(norm);
            if (result.length >= limit) break;
          }
          return result;
        }
    "},
)]
#[case::go(
    r#"use { "@std/go" }"#,
    "pkg/a.go",
    indoc! {"
        package demo

        func SumPositiveA(values []int, factor int) int {
        	total := 0
        	for _, item := range values {
        		if item > 0 {
        			total += item * factor
        		}
        	}
        	return total
        }
    "},
    "pkg/b.go",
    indoc! {"
        package demo

        func SumPositiveB(nums []int, scale int) int {
        	acc := 0
        	for _, val := range nums {
        		if val > 0 {
        			acc += val * scale
        		}
        	}
        	return acc
        }
    "},
)]
#[case::luau(
    r#"use { "@std/luau" }"#,
    "scripts/a.luau",
    indoc! {r#"
        local function collect_a(items, limit)
            local out = {}
            for _, item in ipairs(items) do
                if item ~= "" then
                    table.insert(out, item)
                end
                if #out >= limit then
                    break
                end
            end
            return out
        end
    "#},
    "scripts/b.luau",
    indoc! {r#"
        local function collect_b(entries, max_count)
            local res = {}
            for _, entry in ipairs(entries) do
                if entry ~= "" then
                    table.insert(res, entry)
                end
                if #res >= max_count then
                    break
                end
            end
            return res
        end
    "#},
)]
#[case::swift(
    r#"use { "@std/swift" }"#,
    "Sources/A.swift",
    indoc! {"
        func filterAlpha(_ items: [String], limit: Int) -> [String] {
            var out: [String] = []
            for raw in items {
                let clean = raw.lowercased()
                if clean.isEmpty {
                    continue
                }
                out.append(clean)
                if out.count >= limit {
                    break
                }
            }
            return out
        }
    "},
    "Sources/B.swift",
    indoc! {"
        func filterBeta(_ entries: [String], cap: Int) -> [String] {
            var res: [String] = []
            for entry in entries {
                let norm = entry.lowercased()
                if norm.isEmpty {
                    continue
                }
                res.append(norm)
                if res.count >= cap {
                    break
                }
            }
            return res
        }
    "},
)]
#[case::bash(
    r#"use { "@std/shell" }"#,
    "scripts/a.sh",
    indoc! {r#"
        collect_a() {
          local count=0
          for item in "$@"; do
            if [ -n "$item" ]; then
              printf '%s\n' "$item"
              count=$((count + 1))
            fi
            if [ "$count" -ge 10 ]; then
              break
            fi
          done
        }
    "#},
    "scripts/b.sh",
    indoc! {r#"
        collect_b() {
          local total=0
          for entry in "$@"; do
            if [ -n "$entry" ]; then
              printf '%s\n' "$entry"
              total=$((total + 1))
            fi
            if [ "$total" -ge 99 ]; then
              break
            fi
          done
        }
    "#},
)]
#[case::nix(
    r#"use { "@std/nix" }"#,
    "nix/a.nix",
    indoc! {r#"
        { pkgs }:
        let
          base = pkgs.lib.filter (x: x != "") [ "a" "b" "c" "d" ];
          mapped = builtins.map (x: "${x}-item") base;
          joined = builtins.concatStringsSep "," mapped;
        in {
          inherit base mapped joined;
          count = builtins.length base;
        }
    "#},
    "nix/b.nix",
    indoc! {r#"
        { libset }:
        let
          items = libset.lib.filter (y: y != "") [ "x" "y" "z" "w" ];
          names = builtins.map (y: "${y}-node") items;
          text = builtins.concatStringsSep ";" names;
        in {
          inherit items names text;
          count = builtins.length items;
        }
    "#},
)]
fn duplicates_detects_cross_file_clones_across_languages(
    #[case] luau: &str,
    #[case] path_a: &str,
    #[case] src_a: &str,
    #[case] path_b: &str,
    #[case] src_b: &str,
) {
    let report = Fixture::with_luau("dup-multi-lang", luau)
        .file(path_a, src_a)
        .file(path_b, src_b)
        .check();
    let diags = report.rule_diags(DUP_RULE);
    assert_eq!(
        diags.len(),
        2,
        "expected 2 cross-file clone diags: {diags:?}"
    );
}

#[test]
fn duplicates_honors_baseline_caps_and_flags_stale_or_grown_entries() {
    let initial = Fixture::rust("dup-baseline-seed")
        .file("src/a.rs", RUST_LARGE_FN_A)
        .file("src/b.rs", RUST_LARGE_FN_B)
        .check();
    let diags = initial.rule_diags(DUP_RULE);
    assert_eq!(diags.len(), 2);
    let note = diags[0].note.as_deref().expect("note with fingerprint");
    let fp = note
        .split("fingerprint ")
        .nth(1)
        .and_then(|rest| rest.strip_suffix(')'))
        .expect("extract clone fingerprint");

    let baseline = formatdoc! {r#"
        [duplicates]
        "{fp}" = 2
    "#};
    Fixture::rust("dup-baseline-pinned")
        .file("src/a.rs", RUST_LARGE_FN_A)
        .file("src/b.rs", RUST_LARGE_FN_B)
        .file(".kiban/baseline.toml", &baseline)
        .check()
        .assert_no_rule(DUP_RULE);

    let stale = Fixture::rust("dup-baseline-stale")
        .file("src/a.rs", RUST_LARGE_FN_A)
        .file(".kiban/baseline.toml", &baseline)
        .check();
    stale.assert_has_rule(DUP_RULE, Severity::Error, "stale duplicate baseline");

    let grown = Fixture::rust("dup-baseline-grown")
        .file("src/a.rs", RUST_LARGE_FN_A)
        .file("src/b.rs", RUST_LARGE_FN_B)
        .file(
            "src/c.rs",
            RUST_LARGE_FN_A.replace("normalize_record_a", "normalize_record_c"),
        )
        .file(".kiban/baseline.toml", &baseline)
        .check();
    grown.assert_has_rule(DUP_RULE, Severity::Error, "grew past baseline 2");
}

#[rstest]
#[case::unknown_field(
    indoc! {r#"
        use { "@std/core" }
        configure "duplicates" { bad_key = 1 }
    "#},
    "unknown duplicates option",
)]
#[case::inverted_tokens(
    indoc! {r#"
        use { "@std/core" }
        configure "duplicates" { warn_tokens = 80, error_tokens = 40 }
    "#},
    "error_tokens",
)]
#[case::occurrences_below_two(
    indoc! {r#"
        use { "@std/core" }
        configure "duplicates" { warn_occurrences = 1 }
    "#},
    "at least 2",
)]
fn duplicates_rejects_invalid_configuration(#[case] luau: &str, #[case] expected: &str) {
    let err = Fixture::with_luau("dup-invalid-cfg", luau).expect_plan_err();
    assert!(err.contains(expected), "expected {expected:?}, got: {err}");
}

#[test]
fn rust_regex_quality_flags_redundant_escapes_and_simplifiable_classes() {
    let src = indoc! {r#"
        pub fn bad_patterns() {
            let _ = Regex::new(r"foo[c]bar");
            let _ = Regex::new(r"[^\s]+");
            let _ = Regex::new(r"\[demo\]");
            let _ = Regex::new(r"[aba]");
            let _ = Regex::new(r"^[a-z0-9_]+\S+$");
        }
    "#};
    let report = Fixture::rust("regex-quality")
        .file("src/lib.rs", src)
        .check();
    let diags = report.rule_diags(REGEX_RULE);
    assert_eq!(
        diags.len(),
        4,
        "expected 4 regex quality warnings: {diags:?}"
    );
    report.assert_has_rule(REGEX_RULE, Severity::Warn, "single-char class '[c]'");
    report.assert_has_rule(REGEX_RULE, Severity::Warn, r"negated class '[^\s]'");
    report.assert_has_rule(REGEX_RULE, Severity::Warn, r"redundant regex escape '\]'");
    report.assert_has_rule(REGEX_RULE, Severity::Warn, "duplicate literal 'a'");
}

#[test]
fn comments_no_history_flags_phase_pr_and_history_comments_and_honors_allow_patterns() {
    let src = indoc! {"
        // Phase 2 rollout helper.
        // We used to retry twice before PR #42.
        // This key is used to look up the cache entry.
        // Invariant: values stay sorted in ascending order.
        pub fn ok() {}
    "};
    let manifest = indoc! {r#"
        # step 1
        [package]
        name = "demo"
    "#};
    let report = Fixture::rust("comments-history")
        .file("src/lib.rs", src)
        .file("Cargo.toml", manifest)
        .check();
    let diags = report.rule_diags(COMMENT_RULE);
    assert_eq!(
        diags.len(),
        2,
        "expected 2 comment history errors: {diags:?}"
    );

    let raised_warn = indoc! {r#"
        use { "@std/core" }
        configure "duplicates" { warn_tokens = 80 }
    "#};
    Fixture::with_luau("dup-raised-warn", raised_warn)
        .file("src/a.rs", RUST_SMALL_FN_A)
        .file("src/b.rs", RUST_SMALL_FN_B)
        .check()
        .assert_no_rule(DUP_RULE);

    let allowed_cfg = indoc! {r#"
        use { "@std/rust" }
        configure "comments/no-history" {
          allow_patterns = { "Phase 2" },
        }
    "#};
    let allowed = Fixture::with_luau("comments-allow", allowed_cfg)
        .file(
            "src/lib.rs",
            indoc! {"
                // Phase 2 worker boundary.
                pub fn ok() {}
            "},
        )
        .check();
    allowed.assert_no_rule(COMMENT_RULE);
}
