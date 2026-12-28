use std::collections::{BTreeMap, BTreeSet};

use indoc::{formatdoc, indoc};
use insta::{Settings, assert_snapshot};
use kiban_core::{
    error::KibanError,
    plan::{EditPlan, ExtractToFileConfig, ReexportPolicy, VisibilityPromotion},
};
use rstest::{Context, rstest};

use super::{ExtractFileRequest, plan_extract_to_file};

fn apply_plan_in_memory(
    baseline: &BTreeMap<String, String>,
    plan: &EditPlan,
) -> Result<BTreeMap<String, String>, KibanError> {
    let mut out = baseline.clone();
    for fp in &plan.files {
        let key = fp.file_path.to_string_lossy().replace('\\', "/");
        let orig = if fp.is_new_file { "" } else { baseline.get(&key).map_or("", String::as_str) };
        let next = fp.apply_to_str(orig)?;
        out.insert(key, next);
    }
    Ok(out)
}

#[test]
fn typescript_three_way_import_split_and_existing_target_dedup() {
    let mut sources = BTreeMap::new();
    sources.insert(
        "src/http.ts".to_owned(),
        indoc! {r#"
            import { Buffer } from "node:buffer";
            import { URL } from "node:url";
            import { readFileSync } from "node:fs";

            export function parseHeader(raw: string): string {
              const u = new URL(raw);
              return Buffer.from(u.hostname).toString("hex");
            }

            export function loadEndpoint(path: string): URL {
              const raw = readFileSync(path, "utf8");
              return new URL(raw.trim());
            }
        "#}
        .to_owned(),
    );

    let symbols = vec!["parseHeader".to_owned()];
    let empty_uses = BTreeSet::new();
    let req = ExtractFileRequest {
        source_path: "src/http.ts",
        target_path: "src/header.ts",
        symbols: &symbols,
        workspace_sources: &sources,
        extra_kept_uses: &empty_uses,
    };

    let res = plan_extract_to_file(&req, &ExtractToFileConfig::default()).expect("plan");
    assert!(res.applicable, "plan must apply: {:?}", res.blocked_reason);
    assert_eq!(
        res.import_split.deletes,
        vec![r#"import { Buffer } from "node:buffer";"#]
    );
    assert_eq!(
        res.import_split.adds,
        vec![
            r#"import { Buffer } from "node:buffer";"#,
            r#"import { URL } from "node:url";"#,
        ]
    );
    assert_eq!(
        res.import_split.retained,
        vec![
            r#"import { URL } from "node:url";"#,
            r#"import { readFileSync } from "node:fs";"#,
        ]
    );

    let plan = res.edit_plan.expect("edit plan");
    let updated = apply_plan_in_memory(&sources, &plan).expect("apply plan");
    assert_eq!(
        updated.get("src/http.ts").map(String::as_str),
        Some(indoc! {r#"
            import { URL } from "node:url";
            import { readFileSync } from "node:fs";

            export function loadEndpoint(path: string): URL {
              const raw = readFileSync(path, "utf8");
              return new URL(raw.trim());
            }
        "#})
    );
    assert_eq!(
        updated.get("src/header.ts").map(String::as_str),
        Some(indoc! {r#"
            import { Buffer } from "node:buffer";
            import { URL } from "node:url";

            export function parseHeader(raw: string): string {
              const u = new URL(raw);
              return Buffer.from(u.hostname).toString("hex");
            }
        "#})
    );
}

#[test]
fn typescript_existing_target_deduplicates_shared_imports() {
    let mut sources = BTreeMap::new();
    sources.insert(
        "src/http.ts".to_owned(),
        indoc! {r#"
            import { Buffer } from "node:buffer";
            import { URL } from "node:url";

            export function parseHeader(raw: string): string {
              const u = new URL(raw);
              return Buffer.from(u.hostname).toString("hex");
            }
        "#}
        .to_owned(),
    );
    sources.insert(
        "src/header.ts".to_owned(),
        indoc! {r#"
            import { URL } from "node:url";

            export function existing(u: URL): string {
              return u.href;
            }
        "#}
        .to_owned(),
    );
    let symbols = vec!["parseHeader".to_owned()];
    let empty_uses = BTreeSet::new();
    let request = ExtractFileRequest {
        source_path: "src/http.ts",
        target_path: "src/header.ts",
        symbols: &symbols,
        workspace_sources: &sources,
        extra_kept_uses: &empty_uses,
    };
    let outcome =
        plan_extract_to_file(&request, &ExtractToFileConfig::default()).expect("existing");
    assert!(outcome.applicable);
    assert_eq!(
        outcome.import_split.adds,
        vec![r#"import { Buffer } from "node:buffer";"#],
        "existing target URL import must be deduplicated"
    );
    let existing_updated =
        apply_plan_in_memory(&sources, &outcome.edit_plan.expect("plan")).expect("apply");
    assert_eq!(
        existing_updated.get("src/header.ts").map(String::as_str),
        Some(indoc! {r#"
            import { URL } from "node:url";
            import { Buffer } from "node:buffer";

            export function existing(u: URL): string {
              return u.href;
            }

            export function parseHeader(raw: string): string {
              const u = new URL(raw);
              return Buffer.from(u.hostname).toString("hex");
            }
        "#})
    );
}

#[test]
fn go_copies_license_and_build_tag_headers_and_splits_imports() {
    let mut sources = BTreeMap::new();
    sources.insert(
        "pkg/net/reader.go".to_owned(),
        indoc! {r#"
            // SPDX-License-Identifier: MIT
            // Copyright 2026 Example Contributors

            //go:build linux

            package net

            import (
            	"fmt"
            	"os"
            	"strings"
            )

            func ReadTag(path string) string {
            	raw, _ := os.ReadFile(path)
            	return strings.TrimSpace(string(raw))
            }

            func FormatName(name string) string { return fmt.Sprintf("[%s]", strings.ToUpper(name)) }
        "#}
        .to_owned(),
    );

    let symbols = vec!["ReadTag".to_owned()];
    let empty_uses = BTreeSet::new();
    let req = ExtractFileRequest {
        source_path: "pkg/net/reader.go",
        target_path: "pkg/net/tag.go",
        symbols: &symbols,
        workspace_sources: &sources,
        extra_kept_uses: &empty_uses,
    };

    let with_hdr = plan_extract_to_file(&req, &ExtractToFileConfig::default()).expect("with hdr");
    assert!(with_hdr.applicable);
    let updated =
        apply_plan_in_memory(&sources, &with_hdr.edit_plan.expect("plan")).expect("apply");
    assert_eq!(
        updated.get("pkg/net/tag.go").map(String::as_str),
        Some(indoc! {r#"
            // SPDX-License-Identifier: MIT
            // Copyright 2026 Example Contributors

            //go:build linux

            package net

            import (
            	"os"
            	"strings"
            )

            func ReadTag(path string) string {
            	raw, _ := os.ReadFile(path)
            	return strings.TrimSpace(string(raw))
            }
        "#})
    );
    assert_eq!(
        updated.get("pkg/net/reader.go").map(String::as_str),
        Some(indoc! {r#"
            // SPDX-License-Identifier: MIT
            // Copyright 2026 Example Contributors

            //go:build linux

            package net

            import (
            	"fmt"
            	"strings"
            )

            func FormatName(name string) string { return fmt.Sprintf("[%s]", strings.ToUpper(name)) }
        "#})
    );

    let no_hdr_cfg = ExtractToFileConfig {
        preserve_headers: false,
        ..ExtractToFileConfig::default()
    };
    let no_hdr = plan_extract_to_file(&req, &no_hdr_cfg).expect("without hdr");
    let no_hdr_updated =
        apply_plan_in_memory(&sources, &no_hdr.edit_plan.expect("plan")).expect("apply");
    assert_eq!(
        no_hdr_updated.get("pkg/net/tag.go").map(String::as_str),
        Some(indoc! {r#"
            package net

            import (
            	"os"
            	"strings"
            )

            func ReadTag(path string) string {
            	raw, _ := os.ReadFile(path)
            	return strings.TrimSpace(string(raw))
            }
        "#})
    );
}

#[test]
fn rust_widens_private_item_wires_parent_mod_and_splits_imports() {
    let mut sources = BTreeMap::new();
    sources.insert(
        "src/lib.rs".to_owned(),
        indoc! {"
            mod alpha;
            pub use alpha::run;
        "}
        .to_owned(),
    );
    sources.insert(
        "src/alpha.rs".to_owned(),
        indoc! {"
            use std::collections::BTreeSet;
            use std::path::Path;

            fn helper(p: &Path) -> usize {
                let mut set = BTreeSet::new();
                set.insert(p.to_string_lossy().len());
                set.len()
            }

            pub fn run(p: &Path) -> usize {
                helper(p) + p.as_os_str().len()
            }
        "}
        .to_owned(),
    );

    let symbols = vec!["helper".to_owned()];
    let empty_uses = BTreeSet::new();
    let req = ExtractFileRequest {
        source_path: "src/alpha.rs",
        target_path: "src/beta.rs",
        symbols: &symbols,
        workspace_sources: &sources,
        extra_kept_uses: &empty_uses,
    };

    let strict_vis = ExtractToFileConfig {
        visibility_promotion: VisibilityPromotion::None,
        ..ExtractToFileConfig::default()
    };
    let blocked_res = plan_extract_to_file(&req, &strict_vis).expect("strict vis");
    assert!(!blocked_res.applicable, "private moved helper must block");
    assert_eq!(
        blocked_res.blocked_reason.as_deref(),
        Some(r#"cannot widen private moved item `helper` while visibility_promotion is "none""#)
    );

    let res = plan_extract_to_file(&req, &ExtractToFileConfig::default()).expect("minimal vis");
    assert!(res.applicable, "reason={:?}", res.blocked_reason);
    let updated = apply_plan_in_memory(&sources, &res.edit_plan.expect("plan")).expect("apply");

    assert_eq!(
        updated.get("src/lib.rs").map(String::as_str),
        Some(indoc! {"
            mod alpha;
            mod beta;
            pub use alpha::run;
        "})
    );
    assert_eq!(
        updated.get("src/beta.rs").map(String::as_str),
        Some(indoc! {"
            use std::collections::BTreeSet;
            use std::path::Path;

            pub(super) fn helper(p: &Path) -> usize {
                let mut set = BTreeSet::new();
                set.insert(p.to_string_lossy().len());
                set.len()
            }
        "})
    );
    assert_eq!(
        updated.get("src/alpha.rs").map(String::as_str),
        Some(indoc! {"
            use std::path::Path;
            use super::beta::helper;

            pub fn run(p: &Path) -> usize {
                helper(p) + p.as_os_str().len()
            }
        "})
    );
}

#[rstest]
#[case::reexport_public_only(ReexportPolicy::PublicOnly)]
#[case::update_callers_directly(ReexportPolicy::Never)]
fn origin_reexport_and_caller_updates_follow_config(
    #[context] ctx: Context,
    #[case] reexport_policy: ReexportPolicy,
) {
    let mut sources = BTreeMap::new();
    sources.insert(
        "src/math.ts".to_owned(),
        indoc! {"
            export function add(a: number, b: number): number {
              return a + b;
            }

            export function sub(a: number, b: number): number {
              return a - b;
            }
        "}
        .to_owned(),
    );
    sources.insert(
        "src/app.ts".to_owned(),
        indoc! {r#"
            import { add, sub } from "./math";

            export function run(): number {
              return add(2, sub(5, 1));
            }
        "#}
        .to_owned(),
    );

    let cfg = ExtractToFileConfig {
        reexport_at_origin: reexport_policy,
        update_callers: true,
        ..ExtractToFileConfig::default()
    };
    let symbols = vec!["add".to_owned()];
    let empty_uses = BTreeSet::new();
    let req = ExtractFileRequest {
        source_path: "src/math.ts",
        target_path: "src/add.ts",
        symbols: &symbols,
        workspace_sources: &sources,
        extra_kept_uses: &empty_uses,
    };

    let res = plan_extract_to_file(&req, &cfg).expect("plan");
    assert!(res.applicable);
    let updated = apply_plan_in_memory(&sources, &res.edit_plan.expect("plan")).expect("apply");

    let math_after = updated.get("src/math.ts").expect("math.ts");
    let app_after = updated.get("src/app.ts").expect("app.ts");
    let rendered = formatdoc! {"
        === src/math.ts ===
        {math_after}=== src/app.ts ===
        {app_after}"
    };
    let mut settings = Settings::clone_current();
    if let Some(desc) = ctx.description {
        settings.set_snapshot_suffix(desc);
    }
    settings.set_omit_expression(true);
    settings.bind(|| assert_snapshot!(rendered));
}

#[test]
fn rejects_existing_target_when_allow_existing_target_is_false() {
    let mut sources = BTreeMap::new();
    sources.insert(
        "src/a.ts".to_owned(),
        "export function one(): number { return 1; }\n".to_owned(),
    );
    sources.insert(
        "src/b.ts".to_owned(),
        "export function two(): number { return 2; }\n".to_owned(),
    );
    let symbols = vec!["one".to_owned()];
    let empty_uses = BTreeSet::new();
    let cfg = ExtractToFileConfig {
        allow_existing_target: false,
        ..ExtractToFileConfig::default()
    };
    let req = ExtractFileRequest {
        source_path: "src/a.ts",
        target_path: "src/b.ts",
        symbols: &symbols,
        workspace_sources: &sources,
        extra_kept_uses: &empty_uses,
    };
    let res = plan_extract_to_file(&req, &cfg).expect("plan");
    assert!(!res.applicable);
    assert_eq!(
        res.blocked_reason.as_deref(),
        Some("target file `src/b.ts` already exists and allow_existing_target is false")
    );
}

#[expect(clippy::expect_used, reason = "extract-to-file test helper")]
fn plan_move(
    sources: &BTreeMap<String, String>,
    source_path: &str,
    target_path: &str,
    symbol: &str,
) -> super::ExtractFilePlanResult {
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
