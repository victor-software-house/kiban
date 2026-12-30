//! Unit tests for custom LSP workspace views.

use std::{collections::BTreeMap, path::Path};

use ctl_core::fixture::Suite;
use indoc::{formatdoc, indoc};
use kiban_arch::{DsmOptions, ModuleGraph, StubEdgeCache};
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{GrammarsCliOverrides, Plan, Severity},
    trust::TrustLevel,
};
use kiban_duplicates::{CloneIdentity, ClusterSite, SiteMetrics};
use kiban_engine::duplicates::DuplicateRunner;
use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::{Parser, dynamic::DynamicGrammarRegistry, lang::Language};
use rstest::rstest;
use serde_json::json;

use super::{
    CloneClusterView, CloneSiteView, DuplicateGroupBy, SiteLines, ViewContext,
    WorkspaceDuplicatesParams,
    arch::{ArchFindingDto, build_dsm_with_edges},
    build_trust_status_response, build_workspace_duplicates_response,
    compare::compute_holes_and_gaps,
    enclosing_symbol_name, sort_cluster_views,
};
use crate::lsp::{
    proto::{Position, Range, Uri},
    workspace::{SyntaxErrorPolicy, WorkspacePool},
};

fn site_for_body(path: &str, src: &str, start_pat: &str, end_pat: &str) -> ClusterSite {
    let byte_start = src.find(start_pat).expect("start pat");
    let byte_end = src.find(end_pat).expect("end pat") + end_pat.len();
    let start_line = src[..byte_start].bytes().filter(|&b| b == b'\n').count() + 1;
    let end_line = (src[..byte_end].bytes().filter(|&b| b == b'\n').count() + 1).max(start_line);
    ClusterSite {
        path: path.to_owned(),
        span: Span {
            line: start_line,
            column: 1,
            end_line,
            end_column: 1,
            byte_start,
            byte_end,
        },
        metrics: SiteMetrics {
            tokens: 24,
            lines: end_line - start_line + 1,
        },
    }
}

#[test]
fn compute_holes_identifies_parameterized_literals_and_identifiers() {
    let left_src = indoc! {r#"
        pub fn bill(raw: &str) {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                log_error("billing");
            }
        }
    "#};
    let right_src = indoc! {r#"
        pub fn auth(raw: &str) {
            let cleaned = raw.trim();
            if cleaned.is_empty() {
                log_error("auth");
            }
        }
    "#};
    let left_site = site_for_body(
        "src/a.rs",
        left_src,
        "let trimmed",
        r#"log_error("billing");"#,
    );
    let right_site = site_for_body(
        "src/b.rs",
        right_src,
        "let cleaned",
        r#"log_error("auth");"#,
    );

    let (holes, gaps) = compute_holes_and_gaps(
        Some(Language::Rust),
        (left_src, &left_site, 1),
        (right_src, &right_site, 1),
    );
    assert!(gaps.is_empty(), "aligned Type-2 clones have no line gaps");
    assert_eq!(
        holes.len(),
        3,
        "two renamed local refs + one string literal"
    );
    assert_eq!(holes[0].param_name, "p0");
    assert_eq!(holes[1].param_name, "p0", "same pair reuses p0");
    assert_eq!(holes[2].param_name, "p1");
    assert_eq!(holes[2].left_text, r#""billing""#);
    assert_eq!(holes[2].right_text, r#""auth""#);
}

#[test]
fn compute_gaps_highlights_inserted_lines_for_gapped_clones() {
    let left_src = indoc! {"
        pub fn one(x: i32) -> i32 {
            let a = step_one(x);
            let b = step_two(a);
            finalize(b)
        }
    "};
    let right_src = indoc! {"
        pub fn two(x: i32) -> i32 {
            let a = step_one(x);
            audit_step(a);
            let b = step_two(a);
            finalize(b)
        }
    "};
    let left_site = site_for_body("src/a.rs", left_src, "let a", "finalize(b)");
    let right_site = site_for_body("src/b.rs", right_src, "let a", "finalize(b)");

    let (holes, gaps) = compute_holes_and_gaps(
        Some(Language::Rust),
        (left_src, &left_site, 1),
        (right_src, &right_site, 1),
    );
    assert!(
        holes.is_empty(),
        "mismatched lengths fall back to line gaps"
    );
    assert_eq!(gaps.len(), 1, "single inserted line flagged: {gaps:?}");
    assert_eq!(gaps[0].line, 2, "0-based line index of audit_step(a);");
}

#[rstest]
#[case::roi(DuplicateGroupBy::Roi, &["rust:big", "rust:mid", "rust:small"])]
#[case::tier(DuplicateGroupBy::Tier, &["rust:small", "rust:big", "rust:mid"])]
#[case::path(DuplicateGroupBy::Path, &["rust:mid", "rust:small", "rust:big"])]
fn sort_cluster_views_orders_by_requested_mode(
    #[case] mode: DuplicateGroupBy,
    #[case] expected: &[&str],
) {
    let make_cluster = |fp: &str, tier: u8, savings: usize, path: &str| CloneClusterView {
        identity: CloneIdentity::new(fp, tier),
        similarity_percent: 100,
        max_tokens: savings * 4,
        max_lines: savings,
        estimated_savings_lines: savings,
        sites: vec![CloneSiteView {
            path: path.to_owned(),
            uri: Uri::from_string(format!("file:///repo/{path}")),
            range: Range {
                start: Position {
                    line: 0,
                    character: 0,
                },
                end: Position {
                    line: 1,
                    character: 0,
                },
            },
            lines: SiteLines::new(1, 2),
            metrics: SiteMetrics::new(savings * 4, savings),
            symbol: None,
            preview: String::new(),
        }],
    };
    let mut clusters = vec![
        make_cluster("rust:big", 2, 30, "src/z.rs"),
        make_cluster("rust:mid", 3, 20, "src/a.rs"),
        make_cluster("rust:small", 1, 10, "src/m.rs"),
    ];
    sort_cluster_views(&mut clusters, mode);
    assert_eq!(
        [
            clusters[0].identity.fingerprint.as_str(),
            clusters[1].identity.fingerprint.as_str(),
            clusters[2].identity.fingerprint.as_str(),
        ],
        expected
    );
}

#[test]
fn trust_status_lists_pending_dynamic_grammars_only_when_untrusted() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "grammars".to_owned(),
        json!({
            "dynamic": {
                "zig": {
                    "library": "libtree_sitter_zig.so",
                    "extensions": ["zig"]
                }
            }
        }),
    );
    let untrusted = build_trust_status_response(
        &plan,
        &GrammarsCliOverrides::default(),
        TrustLevel::Untrusted,
    );
    assert!(!untrusted.trusted);
    assert_eq!(untrusted.pending_dynamic_grammars, vec!["zig"]);
    assert_eq!(untrusted.trust_command, "kiban trust");

    let trusted =
        build_trust_status_response(&plan, &GrammarsCliOverrides::default(), TrustLevel::Trusted);
    assert!(trusted.trusted);
    assert_eq!(trusted.pending_callbacks, Vec::<String>::new());
    assert_eq!(trusted.pending_dynamic_grammars, Vec::<String>::new());
}

#[test]
fn dsm_with_edges_populates_clickable_cycle_edges() {
    let sources = BTreeMap::from([
        (
            "src/a/one.ts".to_owned(),
            r#"import { two } from "../b/two"; export const one = () => two();"#.to_owned(),
        ),
        (
            "src/b/two.ts".to_owned(),
            r#"import { one } from "../a/one"; export const two = () => one();"#.to_owned(),
        ),
    ]);
    let mut parser = Parser::new();
    parser
        .set_language(&Language::TypeScript.grammar())
        .expect("ts grammar");
    let entries: Vec<_> = sources
        .iter()
        .map(|(path, src)| {
            let tree = parser.parse(src, None).expect("parse");
            extract_file_entry(
                path,
                Language::TypeScript,
                &tree,
                src.as_bytes(),
                &IndexConfig::default(),
            )
        })
        .collect();
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let fan_in_finding = ArchFindingDto {
        diagnostic: Diagnostic::builder()
            .rule_id("arch/fan-in")
            .severity(Severity::Warn)
            .path("src/a/one.ts")
            .span(Span {
                line: 1,
                column: 1,
                end_line: 1,
                end_column: 1,
                byte_start: 0,
                byte_end: 0,
            })
            .message("fan-in exceeds cap")
            .build(),
        uri: Uri::from_string("file:///repo/src/a/one.ts".to_owned()),
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 0,
            },
        },
        related_uris: Vec::new(),
    };
    let dsm = build_dsm_with_edges(
        Path::new("/repo"),
        &graph,
        &DsmOptions {
            depth: 2,
            focus: None,
            cycles_only: false,
        },
        &[fan_in_finding],
    );
    assert_eq!(dsm.matrix.labels.len(), 2);
    assert_eq!(dsm.cell_edges.len(), 2, "two directed cycle cells");
    assert!(
        dsm.cell_edges
            .iter()
            .all(|cell| cell.is_cycle && !cell.is_violation && !cell.edges.is_empty()),
        "cycle cells must not treat fan-in as boundary violation: {:?}",
        dsm.cell_edges
    );
    assert!(dsm.html.contains("<table>"));
}

#[test]
fn enclosing_symbol_ignores_preceding_finished_declaration() {
    let src = indoc! {"
        pub fn early() -> i32 { 1 }

        const AFTER: i32 = 2;
    "};
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Rust.grammar())
        .expect("rust grammar");
    let tree = parser.parse(src, None).expect("parse");
    let entry = extract_file_entry(
        "src/lib.rs",
        Language::Rust,
        &tree,
        src.as_bytes(),
        &IndexConfig::default(),
    );
    let mut index = WorkspaceIndex::new();
    index.upsert_entry(entry);

    let inside_early = src.find('1').expect("inside early");
    assert_eq!(
        enclosing_symbol_name(&index, "src/lib.rs", inside_early).as_deref(),
        Some("early")
    );
    let between_decls = src.find("const AFTER").expect("after") - 1;
    assert_eq!(
        enclosing_symbol_name(&index, "src/lib.rs", between_decls),
        None
    );
}

#[test]
fn workspace_duplicates_filters_baselined_clusters_until_overgrown() {
    let suite = Suite::new("lsp-duplicates-baseline");
    let repo = suite.scenario("repo");
    let clone_body = indoc! {r#"
        pub fn compute_total(raw: &str, tax_bps: u32, discount: u32) -> u64 {
            let trimmed = raw.trim();
            let base = trimmed.parse::<u64>().unwrap_or(0);
            let reduced = base.saturating_sub(u64::from(discount));
            let tax = reduced.saturating_mul(u64::from(tax_bps)) / 10_000;
            let subtotal = reduced.saturating_add(tax);
            if subtotal > 1_000 {
                subtotal.saturating_sub(25)
            } else {
                subtotal
            }
        }
    "#};
    let _ = repo.file("src/a.rs", clone_body);
    let _ = repo.file("src/b.rs", clone_body);

    let mut plan = Plan::default();
    plan.packs.push("@std/rust".to_owned());
    let runner = DuplicateRunner::from_plan(&plan, &[])
        .expect("runner")
        .expect("duplicates active");
    let empty_grammars = DynamicGrammarRegistry::empty();
    let mut pool = WorkspacePool::new();
    for path in ["src/a.rs", "src/b.rs"] {
        let _ = pool.update_buffer(
            &plan,
            Some(&runner),
            &empty_grammars,
            path,
            clone_body,
            SyntaxErrorPolicy::IncludePeers,
        );
    }

    let ctx = ViewContext {
        repo_root: repo.path(),
        plan: &plan,
        pool: &pool,
        duplicates_enabled: true,
    };
    let initial = build_workspace_duplicates_response(&ctx, &WorkspaceDuplicatesParams::default());
    assert_eq!(initial.clusters.len(), 1);
    let fp = initial.clusters[0].identity.fingerprint.clone();

    let _ = repo.file(
        ".kiban/baseline.toml",
        &formatdoc! {r#"
            [duplicates]
            "{fp}" = 2
        "#},
    );
    let baselined =
        build_workspace_duplicates_response(&ctx, &WorkspaceDuplicatesParams::default());
    assert!(
        baselined.clusters.is_empty(),
        "baselined cluster at cap must be hidden from workspace duplicates view"
    );

    let _ = repo.file("src/c.rs", clone_body);
    let _ = pool.update_buffer(
        &plan,
        Some(&runner),
        &empty_grammars,
        "src/c.rs",
        clone_body,
        SyntaxErrorPolicy::IncludePeers,
    );
    let grown_ctx = ViewContext {
        repo_root: repo.path(),
        plan: &plan,
        pool: &pool,
        duplicates_enabled: true,
    };
    let overgrown =
        build_workspace_duplicates_response(&grown_ctx, &WorkspaceDuplicatesParams::default());
    assert_eq!(overgrown.clusters.len(), 1);
    assert_eq!(overgrown.clusters[0].sites.len(), 3);
}
