use kiban_core::plan::{ImportComparator, OrganizeImportsConfig};

use super::{count_inversions, detect_sort_comparator};

fn enabled_config() -> OrganizeImportsConfig {
    OrganizeImportsConfig {
        enabled: true,
        ..OrganizeImportsConfig::default()
    }
}

#[test]
fn statistical_sort_order_detects_case_sensitive_and_falls_back_when_unsorted() {
    let sensitive_keys = vec![vec!["Alpha", "Beta", "Delta", "Gamma", "alpha", "beta"]];
    let cfg = enabled_config();
    let sensitive = detect_sort_comparator(&sensitive_keys, &cfg);
    assert!(!sensitive.used_fallback, "score meets confidence floor");
    assert_eq!(
        sensitive.chosen,
        ImportComparator::LexSensitive,
        "case-sensitive order must beat lex_insensitive when uppercase precedes lowercase"
    );
    let score = sensitive
        .scores
        .get(&ImportComparator::LexSensitive)
        .copied()
        .unwrap_or(0.0);
    assert!(
        score >= 0.99,
        "perfect lex_sensitive score expected: {score}"
    );

    let reversed = vec![vec!["z", "y", "x", "w", "v"]];
    let fallback_cfg = OrganizeImportsConfig {
        default_sort_mode: ImportComparator::Natural,
        min_sort_confidence: 0.75,
        ..enabled_config()
    };
    let fallback = detect_sort_comparator(&reversed, &fallback_cfg);
    assert!(fallback.used_fallback, "reversed list falls below 0.75");
    assert_eq!(fallback.chosen, ImportComparator::Natural);
}

#[test]
fn count_inversions_computes_exact_normalized_pairs() {
    let (inv, pairs) = count_inversions(&["b", "a", "c"], ImportComparator::LexInsensitive)
        .expect("3 items have 3 pairs");
    assert_eq!((inv, pairs), (1, 3));
    assert!(count_inversions(&["only"], ImportComparator::LexInsensitive).is_none());
}

#[cfg(feature = "full")]
mod grammar_tests {
    use indoc::indoc;
    use kiban_core::plan::{
        ImportGroupRule, ImportGroupStrategy, ImportSortMode, OrganizeImportsConfig,
    };
    use rstest::rstest;

    use super::enabled_config;
    use crate::imports::organize_imports_for_buffer;

    #[test]
    fn preserves_blank_line_groups_and_sorts_independently() {
        let source = indoc! {r#"
            import z from "z-pkg";
            import a from "a-pkg";

            import { two } from "./two";
            import { one } from "./one";

            export const value = [a, z, one, two];
        "#};

        let outcome = organize_imports_for_buffer("src/app.ts", source, &enabled_config())
            .expect("organize")
            .expect("changes expected");
        let updated = outcome
            .file_plan
            .apply_to_str(source)
            .expect("apply edit plan");

        assert_eq!(
            updated,
            indoc! {r#"
                import a from "a-pkg";
                import z from "z-pkg";

                import { one } from "./one";
                import { two } from "./two";

                export const value = [a, z, one, two];
            "#}
        );
    }

    #[test]
    fn side_effect_import_acts_as_fixed_fence() {
        let source = indoc! {r#"
            import { z } from "./z";
            import { b } from "./b";
            import "./setup";
            import { c } from "./c";
            import { a } from "./a";

            export const used = [a, b, c, z];
        "#};

        let outcome = organize_imports_for_buffer("src/main.ts", source, &enabled_config())
            .expect("organize")
            .expect("changes expected");
        let updated = outcome
            .file_plan
            .apply_to_str(source)
            .expect("apply edit plan");

        assert_eq!(
            updated,
            indoc! {r#"
                import { b } from "./b";
                import { z } from "./z";
                import "./setup";
                import { a } from "./a";
                import { c } from "./c";

                export const used = [a, b, c, z];
            "#}
        );
    }

    #[test]
    fn keeps_attached_leading_and_trailing_comments_and_pins_banners() {
        let source = indoc! {r#"
            // Section banner

            // note for z
            import z from "z"; // keep z inline
            // note for a
            import a from "a"; // keep a inline

            export const x = [a, z];
        "#};

        let outcome = organize_imports_for_buffer("src/comments.ts", source, &enabled_config())
            .expect("organize")
            .expect("changes expected");
        let updated = outcome
            .file_plan
            .apply_to_str(source)
            .expect("apply edit plan");

        assert_eq!(
            updated,
            indoc! {r#"
                // Section banner

                // note for a
                import a from "a"; // keep a inline
                // note for z
                import z from "z"; // keep z inline

                export const x = [a, z];
            "#}
        );
    }

    #[test]
    fn merges_duplicate_ts_and_rust_imports() {
        let ts_source = indoc! {r#"
            import { b } from "./util";
            import { a } from "./util";

            export const out = [a, b];
        "#};
        let ts_out = organize_imports_for_buffer("src/util_user.ts", ts_source, &enabled_config())
            .expect("organize ts")
            .expect("merge expected")
            .file_plan
            .apply_to_str(ts_source)
            .expect("apply ts");
        assert_eq!(
            ts_out,
            indoc! {r#"
                import { a, b } from "./util";

                export const out = [a, b];
            "#}
        );

        let rs_source = indoc! {r"
            use std::io;
            use std::fs;

            pub fn demo() {
                let _ = (fs::metadata, io::stdin);
            }
        "};
        let rs_out = organize_imports_for_buffer("src/lib.rs", rs_source, &enabled_config())
            .expect("organize rust")
            .expect("merge expected")
            .file_plan
            .apply_to_str(rs_source)
            .expect("apply rust");
        assert_eq!(
            rs_out,
            indoc! {r"
                use std::{fs, io};

                pub fn demo() {
                    let _ = (fs::metadata, io::stdin);
                }
            "}
        );
    }

    #[test]
    fn rules_strategy_partitions_stdlib_external_and_relative_groups() {
        let source = indoc! {r#"
            import { helper } from "./helper";
            import axios from "axios";
            import path from "node:path";

            export const x = [helper, axios, path];
        "#};
        let cfg = OrganizeImportsConfig {
            group_strategy: ImportGroupStrategy::Rules,
            groups: ImportGroupRule::default_groups(),
            sort_mode: ImportSortMode::LexInsensitive,
            ..enabled_config()
        };
        let updated = organize_imports_for_buffer("src/rules.ts", source, &cfg)
            .expect("organize rules")
            .expect("reordered")
            .file_plan
            .apply_to_str(source)
            .expect("apply rules");

        assert_eq!(
            updated,
            indoc! {r#"
                import path from "node:path";

                import axios from "axios";

                import { helper } from "./helper";

                export const x = [helper, axios, path];
            "#}
        );
    }

    #[test]
    fn remove_unused_stays_opt_in_and_prunes_unreferenced_bindings() {
        let source = indoc! {r#"
            import { used, unused } from "./m";
            import { gone } from "./gone";
            import "./side-effect";

            export const out = used();
        "#};

        let default_cfg = OrganizeImportsConfig {
            sort_mode: ImportSortMode::None,
            ..enabled_config()
        };
        let untouched = organize_imports_for_buffer("src/unused.ts", source, &default_cfg)
            .expect("default keeps unused");
        assert!(untouched.is_none(), "remove_unused defaults to false");

        let prune_cfg = OrganizeImportsConfig {
            remove_unused: true,
            sort_mode: ImportSortMode::LexInsensitive,
            ..enabled_config()
        };
        let pruned = organize_imports_for_buffer("src/unused.ts", source, &prune_cfg)
            .expect("prune unused")
            .expect("edit expected")
            .file_plan
            .apply_to_str(source)
            .expect("apply prune");
        assert_eq!(
            pruned,
            indoc! {r#"
                import { used } from "./m";
                import "./side-effect";

                export const out = used();
            "#}
        );
    }

    #[rstest]
    #[case::ts_natural(
        "src/natural.ts",
        ImportSortMode::Natural,
        ImportGroupStrategy::PreserveBlankLines,
        indoc! {r#"
            import m10 from "./mod10";
            import m2 from "./mod2";
            import m1 from "./mod1";

            export const all = [m1, m2, m10];
        "#}
    )]
    #[case::ts_path_depth(
        "src/depth.ts",
        ImportSortMode::PathDepth,
        ImportGroupStrategy::PreserveBlankLines,
        indoc! {r#"
            import deep from "./a/b/c";
            import mid from "./a/b";
            import shallow from "./z";

            export const all = [deep, mid, shallow];
        "#}
    )]
    #[case::ts_rules_and_duplicates(
        "src/mixed.ts",
        ImportSortMode::Auto,
        ImportGroupStrategy::Rules,
        indoc! {r#"
            import { b } from "./local";
            import z from "zeta";
            import { a } from "./local";
            import "./init";
            import fs from "node:fs";
            import alpha from "alpha";

            export const all = [a, b, z, fs, alpha];
        "#}
    )]
    #[case::rust_imports(
        "src/mod.rs",
        ImportSortMode::LexInsensitive,
        ImportGroupStrategy::PreserveBlankLines,
        indoc! {r"
            use std::path::PathBuf;
            use std::fs;
            use std::path::Path;

            pub fn run(p: &Path) -> PathBuf {
                let _ = fs::metadata(p);
                p.to_path_buf()
            }
        "}
    )]
    #[case::go_imports(
        "pkg/main.go",
        ImportSortMode::LexInsensitive,
        ImportGroupStrategy::PreserveBlankLines,
        indoc! {r#"
            package main

            import (
            	"strings"
            	"fmt"
            	_ "net/http/pprof"
            	"os"
            	"bytes"
            )

            func main() {}
        "#}
    )]
    fn organizing_twice_is_idempotent(
        #[case] path: &str,
        #[case] sort_mode: ImportSortMode,
        #[case] group_strategy: ImportGroupStrategy,
        #[case] source: &str,
    ) {
        let cfg = OrganizeImportsConfig {
            sort_mode,
            group_strategy,
            ..enabled_config()
        };
        let once = match organize_imports_for_buffer(path, source, &cfg).expect("first pass") {
            Some(out) => out.file_plan.apply_to_str(source).expect("apply first"),
            None => source.to_owned(),
        };
        let second = organize_imports_for_buffer(path, &once, &cfg).expect("second pass");
        assert!(
            second.is_none(),
            "second pass must be a no-op for {path}; first pass produced: {once:?}"
        );
    }
}
