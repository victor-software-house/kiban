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

        insta::assert_snapshot!(
            updated,
            @r#"
            import a from "a-pkg";
            import z from "z-pkg";

            import { one } from "./one";
            import { two } from "./two";

            export const value = [a, z, one, two];
            "#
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

        insta::assert_snapshot!(
            updated,
            @r#"
            import { b } from "./b";
            import { z } from "./z";
            import "./setup";
            import { a } from "./a";
            import { c } from "./c";

            export const used = [a, b, c, z];
            "#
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

        insta::assert_snapshot!(
            updated,
            @r#"
            // Section banner

            // note for a
            import a from "a"; // keep a inline
            // note for z
            import z from "z"; // keep z inline

            export const x = [a, z];
            "#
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
        insta::assert_snapshot!(
            ts_out,
            @r#"
            import { a, b } from "./util";

            export const out = [a, b];
            "#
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
        insta::assert_snapshot!(
            rs_out,
            @"
            use std::{fs, io};

            pub fn demo() {
                let _ = (fs::metadata, io::stdin);
            }
            "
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

        insta::assert_snapshot!(
            updated,
            @r#"
            import path from "node:path";

            import axios from "axios";

            import { helper } from "./helper";

            export const x = [helper, axios, path];
            "#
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
        insta::assert_snapshot!(
            pruned,
            @r#"
            import { used } from "./m";
            import "./side-effect";

            export const out = used();
            "#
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

    #[test]
    fn dynamic_luau_requires_act_as_fixed_barriers() {
        let source = indoc! {r#"
            local z = require("./z")
            local a = require("./a")
            local Shared = require(script.Shared)
            local Assets = require(Shared.Assets)

            return { a, z, Assets }
        "#};
        let cfg = OrganizeImportsConfig {
            sort_mode: ImportSortMode::LexInsensitive,
            ..enabled_config()
        };
        let updated = organize_imports_for_buffer("src/init.luau", source, &cfg)
            .expect("organize luau")
            .expect("literal requires reordered")
            .file_plan
            .apply_to_str(source)
            .expect("apply luau");
        insta::assert_snapshot!(
            updated,
            @r#"
            local a = require("./a")
            local z = require("./z")
            local Shared = require(script.Shared)
            local Assets = require(Shared.Assets)

            return { a, z, Assets }
            "#
        );
    }

    #[test]
    fn ts_import_attributes_are_preserved_verbatim() {
        let source = indoc! {r#"
            import z from "./z";
            import data from "./data.json" with { type: "json" };
            import { b, a } from "./data.json" with { type: "json" };
            import cfg from "./cfg.json" assert { type: "json" };
            import plain from "./cfg.json";

            export const out = [a, b, cfg, data, plain, z];
        "#};
        let cfg = OrganizeImportsConfig {
            sort_mode: ImportSortMode::LexInsensitive,
            merge_duplicates: true,
            ..enabled_config()
        };
        let updated = organize_imports_for_buffer("src/attrs.ts", source, &cfg)
            .expect("organize ts attrs")
            .expect("reordered")
            .file_plan
            .apply_to_str(source)
            .expect("apply attrs");
        let expected = indoc! {r#"
            import cfg from "./cfg.json" assert { type: "json" };
            import plain from "./cfg.json";
            import data from "./data.json" with { type: "json" };
            import { b, a } from "./data.json" with { type: "json" };
            import z from "./z";

            export const out = [a, b, cfg, data, plain, z];
        "#};
        assert_eq!(
            updated, expected,
            "import attributes must be preserved verbatim and not merged with plain imports"
        );
    }

    #[test]
    fn rust_use_visibility_is_preserved_and_not_merged_across_visibilities() {
        use kiban_syntax::{Parser, lang::Language};

        use crate::engine::imports::{
            lang_parse::build_import_entry,
            merge::organize_region,
            model::{ImportGroup, ImportRegion, ImportSpan},
        };

        let source = indoc! {"
            pub use crate::a::B;
            use crate::a::C;
            pub(crate) use crate::a::E;
            pub(crate) use crate::a::D;
        "};
        let mut parser = Parser::new();
        parser
            .set_language(&Language::Rust.try_grammar().expect("rust grammar"))
            .expect("set rust grammar");
        let tree = parser.parse(source.as_bytes(), None).expect("parse rust");
        let root = tree.root_node();
        let mut cursor = root.walk();
        let entries = root
            .children(&mut cursor)
            .filter(|n| n.kind() == "use_declaration")
            .map(|node| {
                let span = ImportSpan {
                    byte_start: node.start_byte(),
                    byte_end: node.end_byte(),
                    leading_trivia: Vec::new(),
                    trailing_comment: None,
                };
                build_import_entry(Language::Rust, node, source, span)
            })
            .collect();
        let region = ImportRegion {
            lang: Language::Rust,
            byte_start: 0,
            byte_end: source.len(),
            groups: vec![ImportGroup {
                banner_comments: Vec::new(),
                entries,
            }],
            line_ending: "\n",
            indent: String::new(),
        };
        let cfg = OrganizeImportsConfig {
            sort_mode: ImportSortMode::LexInsensitive,
            merge_duplicates: true,
            ..enabled_config()
        };
        let (rendered, _) = organize_region(&region, &cfg, None);
        insta::assert_snapshot!(
            rendered,
            @"
            pub use crate::a::B;
            use crate::a::C;
            pub(crate) use crate::a::{D, E};
            "
        );
    }

    #[test]
    fn remove_unused_preserves_rust_trait_imports() {
        let source = indoc! {r#"
            use std::io::Write;
            use std::fs;

            pub fn run(buf: &mut Vec<u8>) {
                let _ = buf.write_all(b"ok");
                let _ = fs::metadata(".");
            }
        "#};
        let cfg = OrganizeImportsConfig {
            remove_unused: true,
            sort_mode: ImportSortMode::LexInsensitive,
            ..enabled_config()
        };
        let updated = organize_imports_for_buffer("src/traits.rs", source, &cfg)
            .expect("organize rust with remove_unused")
            .expect("sorted")
            .file_plan
            .apply_to_str(source)
            .expect("apply rust");
        insta::assert_snapshot!(
            updated,
            @r#"
            use std::fs;
            use std::io::Write;

            pub fn run(buf: &mut Vec<u8>) {
                let _ = buf.write_all(b"ok");
                let _ = fs::metadata(".");
            }
            "#
        );
    }

    #[test]
    fn ts_type_only_default_and_named_imports_do_not_merge() {
        let source = indoc! {r#"
            import type { B } from "./x";
            import type A from "./x";

            export type Out = [A, B];
        "#};
        let cfg = OrganizeImportsConfig {
            sort_mode: ImportSortMode::LexInsensitive,
            merge_duplicates: true,
            ..enabled_config()
        };
        let updated = organize_imports_for_buffer("src/types.ts", source, &cfg)
            .expect("organize ts type imports")
            .expect("reordered")
            .file_plan
            .apply_to_str(source)
            .expect("apply ts type imports");
        insta::assert_snapshot!(
            updated,
            @r#"
            import type A from "./x";
            import type { B } from "./x";

            export type Out = [A, B];
            "#
        );
    }

    #[test]
    fn ts_inline_comment_in_specifiers_is_preserved() {
        let source = indoc! {r#"
            import { z, /* keep */ a } from "./x";
            import { c } from "./x";

            export const out = [a, c];
        "#};
        let cfg = OrganizeImportsConfig {
            sort_mode: ImportSortMode::LexInsensitive,
            merge_duplicates: true,
            remove_unused: true,
            ..enabled_config()
        };
        let updated = organize_imports_for_buffer("src/comments.ts", source, &cfg)
            .expect("organize ts inline comments")
            .expect("reordered")
            .file_plan
            .apply_to_str(source)
            .expect("apply ts inline comments");
        insta::assert_snapshot!(
            updated,
            @r#"
            import { c } from "./x";
            import { z, /* keep */ a } from "./x";

            export const out = [a, c];
            "#
        );
    }

    #[test]
    fn ts_merge_preserves_differing_trailing_comments() {
        let source = indoc! {r#"
            import { a } from "./x"; // first
            import { b } from "./x"; // second

            export const out = [a, b];
        "#};
        let cfg = OrganizeImportsConfig {
            sort_mode: ImportSortMode::LexInsensitive,
            merge_duplicates: true,
            ..enabled_config()
        };
        let updated = organize_imports_for_buffer("src/trailing.ts", source, &cfg)
            .expect("organize ts trailing comments")
            .expect("merged")
            .file_plan
            .apply_to_str(source)
            .expect("apply ts trailing comments");
        insta::assert_snapshot!(
            updated,
            @r#"
            // second
            import { a, b } from "./x"; // first

            export const out = [a, b];
            "#
        );
    }

    #[test]
    fn rust_self_use_keeps_braces_and_cfg_attrs_stay_separate() {
        let source = indoc! {"
            #[cfg(windows)]
            use a::*;
            #[cfg(unix)]
            use a::*;
            use std::io::{self};
            use std::io::{self};

            pub fn run() {}
        "};
        let cfg = OrganizeImportsConfig {
            sort_mode: ImportSortMode::LexInsensitive,
            merge_duplicates: true,
            ..enabled_config()
        };
        let updated = organize_imports_for_buffer("src/self_cfg.rs", source, &cfg)
            .expect("organize rust self and cfg")
            .expect("merged self")
            .file_plan
            .apply_to_str(source)
            .expect("apply rust self and cfg");
        insta::assert_snapshot!(
            updated,
            @"
            #[cfg(windows)]
            use a::*;
            #[cfg(unix)]
            use a::*;
            use std::io::{self};

            pub fn run() {}
            "
        );
    }
}
