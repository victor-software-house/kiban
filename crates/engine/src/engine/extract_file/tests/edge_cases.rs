use std::collections::{BTreeMap, BTreeSet};

use indoc::{formatdoc, indoc};
use kiban_core::plan::ExtractToFileConfig;
use rstest::rstest;

use super::apply_plan_in_memory;
use crate::engine::extract_file::{
    ExtractFilePlanResult, ExtractFileRequest, plan_extract_to_file,
};

#[expect(clippy::expect_used, reason = "extract-to-file test helper")]
fn plan_move(
    sources: &BTreeMap<String, String>,
    source_path: &str,
    target_path: &str,
    symbol: &str,
) -> ExtractFilePlanResult {
    let symbols = vec![symbol.to_owned()];
    let empty_uses = BTreeSet::new();
    let req = ExtractFileRequest {
        source_path,
        target_path,
        symbols: &symbols,
        workspace_sources: sources,
        extra_kept_uses: &empty_uses,
    };
    plan_extract_to_file(&req, &ExtractToFileConfig::default()).expect("plan")
}

#[expect(clippy::expect_used, reason = "extract-to-file test helper")]
fn apply_move(
    sources: &BTreeMap<String, String>,
    source_path: &str,
    target_path: &str,
    symbol: &str,
) -> BTreeMap<String, String> {
    let res = plan_move(sources, source_path, target_path, symbol);
    assert!(res.applicable, "{symbol}: {:?}", res.blocked_reason);
    apply_plan_in_memory(sources, &res.edit_plan.expect("plan")).expect("apply")
}

#[test]
fn existing_target_inserts_imports_before_item_doc_comments() {
    let sources = BTreeMap::from([
        (
            "src/a.rs".to_owned(),
            indoc! {"
                use std::path::Path;

                pub fn path_len(p: &Path) -> usize { p.as_os_str().len() }
            "}
            .to_owned(),
        ),
        (
            "src/b.rs".to_owned(),
            indoc! {"
                //! Target module docs.
                #![warn(
                    missing_docs,
                )]

                /// Doc comment for existing function.
                pub fn existing() -> usize { 1 }
            "}
            .to_owned(),
        ),
    ]);
    let updated = apply_move(&sources, "src/a.rs", "src/b.rs", "path_len");
    assert_eq!(
        updated.get("src/b.rs").map(String::as_str),
        Some(indoc! {"
            //! Target module docs.
            #![warn(
                missing_docs,
            )]

            use std::path::Path;

            /// Doc comment for existing function.
            pub fn existing() -> usize { 1 }

            pub fn path_len(p: &Path) -> usize { p.as_os_str().len() }
        "})
    );
}

#[rstest]
#[case::ptr_method("Server.Close", "func (s *Server) Close() error { return nil }")]
#[case::generic_method("Client.Close", "func (c *Client[T]) Close() error { return nil }")]
#[case::free_func("Close", "func Close() error { return nil }")]
fn go_method_extraction_qualifies_receiver(#[case] symbol: &str, #[case] expected_decl: &str) {
    let sources = BTreeMap::from([(
        "pkg/svc/service.go".to_owned(),
        indoc! {"
            package svc

            type Server struct{}
            type Client[T any] struct{}

            func Close() error { return nil }
            func (s *Server) Close() error { return nil }
            func (c *Client[T]) Close() error { return nil }
        "}
        .to_owned(),
    )]);

    let updated = apply_move(&sources, "pkg/svc/service.go", "pkg/svc/close.go", symbol);
    let expected = formatdoc! {"
        package svc

        {expected_decl}
    "};
    assert_eq!(
        updated.get("pkg/svc/close.go").map(String::as_str),
        Some(expected.as_str())
    );
}

#[test]
fn go_versioned_and_dot_imports_split_accurately() {
    let sources = BTreeMap::from([(
        "pkg/cfg/cfg.go".to_owned(),
        indoc! {r#"
            package cfg

            import (
            	"github.com/x/y/v2"
            	"gopkg.in/yaml.v3"
            	. "github.com/x/assert"
            )

            func ParseY(raw string) string { Equal(raw, raw); return y.Clean(raw) }
            func ParseYaml(raw []byte) error { Equal(len(raw), len(raw)); return yaml.Unmarshal(raw, nil) }
        "#}
        .to_owned(),
    )]);

    let updated = apply_move(&sources, "pkg/cfg/cfg.go", "pkg/cfg/y.go", "ParseY");
    assert_eq!(
        updated.get("pkg/cfg/y.go").map(String::as_str),
        Some(indoc! {r#"
            package cfg

            import (
            	"github.com/x/y/v2"
            	. "github.com/x/assert"
            )

            func ParseY(raw string) string { Equal(raw, raw); return y.Clean(raw) }
        "#})
    );
    assert_eq!(
        updated.get("pkg/cfg/cfg.go").map(String::as_str),
        Some(indoc! {r#"
            package cfg

            import (
            	"gopkg.in/yaml.v3"
            	. "github.com/x/assert"
            )

            func ParseYaml(raw []byte) error { Equal(len(raw), len(raw)); return yaml.Unmarshal(raw, nil) }
        "#})
    );
}

#[test]
fn typescript_mixed_default_and_named_imports_split_and_dedup() {
    let mut sources = BTreeMap::from([(
        "src/ui.ts".to_owned(),
        indoc! {r#"
            import React, { useState, useEffect } from "react";

            export function Counter(): unknown {
              const [n] = useState(0);
              return React.createElement("span", null, n);
            }

            export function watch(): void { useEffect(() => {}); }
        "#}
        .to_owned(),
    )]);

    let updated = apply_move(&sources, "src/ui.ts", "src/counter.ts", "Counter");
    assert_eq!(
        updated.get("src/counter.ts").map(String::as_str),
        Some(indoc! {r#"
            import React, { useState } from "react";

            export function Counter(): unknown {
              const [n] = useState(0);
              return React.createElement("span", null, n);
            }
        "#})
    );
    assert_eq!(
        updated.get("src/ui.ts").map(String::as_str),
        Some(indoc! {r#"
            import { useEffect } from "react";

            export function watch(): void { useEffect(() => {}); }
        "#})
    );

    sources.insert(
        "src/existing.ts".to_owned(),
        indoc! {r#"
            import React from "react";
            export function existing(): unknown { return React.createElement("div", null); }
        "#}
        .to_owned(),
    );
    let existing_res = plan_move(&sources, "src/ui.ts", "src/existing.ts", "Counter");
    assert!(existing_res.applicable, "{:?}", existing_res.blocked_reason);
    assert_eq!(
        existing_res.import_split.adds,
        vec![r#"import { useState } from "react";"#],
        "existing default React import must be deduplicated"
    );
}

#[test]
fn rust_relative_imports_resolve_across_directories() {
    let sources = BTreeMap::from([
        (
            "src/a/b.rs".to_owned(),
            indoc! {"
                use super::foo::Bar;
                use self::local::Baz;
                use super::prelude::*;

                pub fn run(b: Bar, z: Baz) -> usize { b.len() + z.len() }
            "}
            .to_owned(),
        ),
        (
            "src/lib.rs".to_owned(),
            indoc! {"
                use self::helpers::make;

                pub fn build() -> usize { make() }
            "}
            .to_owned(),
        ),
    ]);

    let cross_updated = apply_move(&sources, "src/a/b.rs", "src/c/d.rs", "run");
    assert_eq!(
        cross_updated.get("src/c/d.rs").map(String::as_str),
        Some(indoc! {"
            use crate::a::foo::Bar;
            use crate::a::b::local::Baz;
            use crate::a::prelude::*;

            pub fn run(b: Bar, z: Baz) -> usize { b.len() + z.len() }
        "})
    );

    let lib_updated = apply_move(&sources, "src/lib.rs", "src/sub/x.rs", "build");
    assert_eq!(
        lib_updated.get("src/sub/x.rs").map(String::as_str),
        Some(indoc! {"
            use crate::helpers::make;

            pub fn build() -> usize { make() }
        "})
    );
}

#[test]
fn go_cross_package_blocks_cross_refs_and_allows_self_contained() {
    let sources = BTreeMap::from([(
        "pkg/a/a.go".to_owned(),
        indoc! {"
            package a

            func helper() int { return 1 }
            func UsesHelper() int { return helper() }
            func Standalone(x int) int { return x + 1 }
        "}
        .to_owned(),
    )]);

    let blocked_res = plan_move(&sources, "pkg/a/a.go", "pkg/b/b.go", "UsesHelper");
    assert!(!blocked_res.applicable, "cross-package Go ref must block");
    assert_eq!(
        blocked_res.blocked_reason.as_deref(),
        Some(
            "cross-package Go extraction from `pkg/a/a.go` to `pkg/b/b.go` requiring cross-package imports, re-exports, or identifier export renaming is not supported"
        )
    );

    let ok_res = plan_move(&sources, "pkg/a/a.go", "pkg/b/b.go", "Standalone");
    assert!(ok_res.applicable, "self-contained cross-package move");
}

#[test]
fn rust_multiline_inner_attribute_places_mod_after_attribute() {
    let sources = BTreeMap::from([
        (
            "src/lib.rs".to_owned(),
            indoc! {"
                #![warn(
                    missing_docs,
                )]

                pub fn run() -> usize { alpha::run() }
            "}
            .to_owned(),
        ),
        (
            "src/alpha.rs".to_owned(),
            indoc! {"
                fn helper() -> usize { 1 }

                pub fn run() -> usize { helper() }
            "}
            .to_owned(),
        ),
    ]);

    let updated = apply_move(&sources, "src/alpha.rs", "src/beta.rs", "helper");
    assert_eq!(
        updated.get("src/lib.rs").map(String::as_str),
        Some(indoc! {"
            #![warn(
                missing_docs,
            )]

            mod beta;
            pub fn run() -> usize { alpha::run() }
        "})
    );
}
