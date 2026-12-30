#[cfg(feature = "rust-bok")]
pub mod bok;
mod cargo_comments;
mod control_flow;
mod declarative_tests;
mod hygiene;
mod includes;
mod ladders;
mod parity;
mod projection;
mod regex_quality;
mod serde_buffering;
mod test_loops;

use globset::GlobSet;
use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    pack::RUST_PACKS,
    plan::{Plan, Severity},
};
use kiban_syntax::{
    Node, node_line_count, node_span,
    rust_scope::{
        has_test_attribute, is_in_rust_test_code, is_inside_dedent_macro, is_insta_inline_snapshot,
    },
    rust_string::RustString,
};
use serde::Deserialize;

#[cfg(feature = "rust-bok")]
use self::bok::BokRules;
pub(super) use self::cargo_comments::CargoCommentRules;
pub use self::cargo_comments::RUST_CARGO_COMMENTS_RULE;
use self::{
    control_flow::{check_if_else_enum_chain, check_match_arm_if_else},
    declarative_tests::{
        ContainsChainConfig, ImperativeTestFsConfig, IndocAssertEqConfig,
        check_no_contains_chain_assert, check_no_imperative_test_fs, check_no_indoc_assert_eq,
        compile_contains_chain_assert, compile_imperative_test_fs, compile_indoc_assert_eq,
    },
    hygiene::HygieneRules,
    includes::{check_concat_manifest_dir, check_include_parent_path, check_include_placement},
    ladders::LadderRules,
    parity::{
        check_no_chained_unwrap, check_no_discarded_test_error, check_no_literal_line_join_binary,
        check_no_literal_line_join_call, check_no_raw_manifest_dir_in_it,
        check_no_raw_manifest_dir_in_tests, check_no_stuttering_call, check_no_tuple_clone_fanout,
        compile_fixture_support_rule,
    },
    projection::ProjectionRules,
    regex_quality::check_regex_quality,
    serde_buffering::check_serde_buffered_input,
    test_loops::{
        check_no_test_case_loop_for, check_no_test_case_loop_let, check_no_test_case_loop_macro,
    },
};
use super::{RuleSwitch, pack_enabled, rule_enabled, switch_for};
#[cfg(feature = "rust-bok")]
use crate::rules::context::RuleContext;
use crate::{
    checks::{parse_rule_config, text_edit_for_span},
    files::compile_glob_set,
};

const PLACEHOLDER_SUFFIXES: &[&str] = &[
    "Kind", "Type", "Info", "Data", "Item", "Value", "Thing", "Helper", "Util", "Manager", "Misc",
];

const DEFAULT_MAX_EMBEDDED_LINES: usize = 20;
const DEFAULT_MAX_INLINE_TEST_LINES: usize = 40;
const DEFAULT_MAX_INLINE_SNAPSHOT_LINES: usize = 10;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MaxLinesOptions {
    max_lines: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct IncludePlacementOptions {
    #[serde(default)]
    asset_modules: Vec<String>,
}

#[derive(Debug)]
pub(super) struct RustRules {
    no_escaped_quote: RuleSwitch,
    no_escaped_newline: RuleSwitch,
    no_bare_multiline_string: RuleSwitch,
    long_embedded_text: Option<usize>,
    long_inline_snapshot: Option<usize>,
    placeholder_name: RuleSwitch,
    inline_test_module: Option<usize>,
    concat_macro: RuleSwitch,
    serde_buffered_input: RuleSwitch,
    include_placement: Option<GlobSet>,
    include_parent_path: RuleSwitch,
    concat_manifest_dir: RuleSwitch,
    if_else_enum_chain: RuleSwitch,
    match_arm_if_else: RuleSwitch,
    regex_quality: RuleSwitch,
    no_imperative_test_fs: Option<ImperativeTestFsConfig>,
    no_contains_chain_assert: Option<ContainsChainConfig>,
    no_indoc_assert_eq: Option<IndocAssertEqConfig>,
    no_chained_unwrap: RuleSwitch,
    no_discarded_test_error: Option<GlobSet>,
    no_literal_line_join: RuleSwitch,
    no_raw_manifest_dir_in_it: Option<GlobSet>,
    no_raw_manifest_dir_in_tests: Option<GlobSet>,
    no_stuttering_call: RuleSwitch,
    no_test_case_loop: Option<GlobSet>,
    no_tuple_clone_fanout: RuleSwitch,
    #[cfg(feature = "rust-bok")]
    bok: BokRules,
    hygiene: HygieneRules,
    ladders: LadderRules,
    projection: ProjectionRules,
}

impl RustRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        if !pack_enabled(&plan.packs, RUST_PACKS) {
            return Ok(Self::disabled());
        }
        let max_embedded = parse_rule_config::<MaxLinesOptions>(plan, "rust/long-embedded-text")?
            .max_lines
            .unwrap_or(DEFAULT_MAX_EMBEDDED_LINES);
        let max_inline_tests =
            parse_rule_config::<MaxLinesOptions>(plan, "rust/inline-test-module")?
                .max_lines
                .unwrap_or(DEFAULT_MAX_INLINE_TEST_LINES);
        let max_inline_snapshot =
            parse_rule_config::<MaxLinesOptions>(plan, "rust/long-inline-snapshot")?
                .max_lines
                .unwrap_or(DEFAULT_MAX_INLINE_SNAPSHOT_LINES);
        let include_placement = if rule_enabled(&plan.disabled, "rust/include-placement") {
            let opts: IncludePlacementOptions = parse_rule_config(plan, "rust/include-placement")?;
            let patterns = if opts.asset_modules.is_empty() {
                vec!["**/src/assets.rs".to_owned()]
            } else {
                opts.asset_modules
            };
            Some(compile_glob_set(&patterns)?)
        } else {
            None
        };

        let no_imperative_test_fs = compile_imperative_test_fs(plan)?;
        let no_contains_chain_assert = compile_contains_chain_assert(plan)?;
        let no_indoc_assert_eq = compile_indoc_assert_eq(plan)?;
        let no_discarded_test_error =
            compile_fixture_support_rule(plan, "rust/no-discarded-test-error")?;
        let no_raw_manifest_dir_in_it =
            compile_fixture_support_rule(plan, "rust/no-raw-manifest-dir-in-it")?;
        let no_raw_manifest_dir_in_tests =
            compile_fixture_support_rule(plan, "rust/no-raw-manifest-dir-in-tests")?;
        let no_test_case_loop = compile_fixture_support_rule(plan, "rust/no-test-case-loop")?;
        #[cfg(feature = "rust-bok")]
        let bok = BokRules::from_plan(plan)?;
        let hygiene = HygieneRules::from_plan(plan)?;
        let ladders = LadderRules::from_plan(plan)?;
        let projection = ProjectionRules::from_plan(plan)?;

        Ok(Self {
            no_escaped_quote: switch_for(plan, "rust/no-escaped-quote"),
            no_escaped_newline: switch_for(plan, "rust/no-escaped-newline"),
            no_bare_multiline_string: switch_for(plan, "rust/no-bare-multiline-string"),
            long_embedded_text: rule_enabled(&plan.disabled, "rust/long-embedded-text")
                .then_some(max_embedded),
            long_inline_snapshot: rule_enabled(&plan.disabled, "rust/long-inline-snapshot")
                .then_some(max_inline_snapshot),
            placeholder_name: switch_for(plan, "rust/placeholder-name"),
            inline_test_module: rule_enabled(&plan.disabled, "rust/inline-test-module")
                .then_some(max_inline_tests),
            concat_macro: switch_for(plan, "rust/concat-macro"),
            serde_buffered_input: switch_for(plan, "rust/serde-buffered-input"),
            include_placement,
            include_parent_path: switch_for(plan, "rust/include-parent-path"),
            concat_manifest_dir: switch_for(plan, "rust/concat-manifest-dir"),
            if_else_enum_chain: switch_for(plan, "rust/if-else-enum-chain"),
            match_arm_if_else: switch_for(plan, "rust/match-arm-if-else"),
            regex_quality: switch_for(plan, "rust/regex-quality"),
            no_imperative_test_fs,
            no_contains_chain_assert,
            no_indoc_assert_eq,
            no_chained_unwrap: switch_for(plan, "rust/no-chained-unwrap"),
            no_discarded_test_error,
            no_literal_line_join: switch_for(plan, "rust/no-literal-line-join"),
            no_raw_manifest_dir_in_it,
            no_raw_manifest_dir_in_tests,
            no_stuttering_call: switch_for(plan, "rust/no-stuttering-call"),
            no_test_case_loop,
            no_tuple_clone_fanout: switch_for(plan, "rust/no-tuple-clone-fanout"),
            #[cfg(feature = "rust-bok")]
            bok,
            hygiene,
            ladders,
            projection,
        })
    }

    pub(super) const fn is_active(&self) -> bool {
        matches!(self.no_escaped_quote, RuleSwitch::On)
            || matches!(self.no_escaped_newline, RuleSwitch::On)
            || matches!(self.no_bare_multiline_string, RuleSwitch::On)
            || self.long_embedded_text.is_some()
            || self.long_inline_snapshot.is_some()
            || matches!(self.placeholder_name, RuleSwitch::On)
            || self.inline_test_module.is_some()
            || matches!(self.concat_macro, RuleSwitch::On)
            || matches!(self.serde_buffered_input, RuleSwitch::On)
            || self.include_placement.is_some()
            || matches!(self.include_parent_path, RuleSwitch::On)
            || matches!(self.concat_manifest_dir, RuleSwitch::On)
            || matches!(self.if_else_enum_chain, RuleSwitch::On)
            || matches!(self.match_arm_if_else, RuleSwitch::On)
            || matches!(self.regex_quality, RuleSwitch::On)
            || self.no_imperative_test_fs.is_some()
            || self.no_contains_chain_assert.is_some()
            || self.no_indoc_assert_eq.is_some()
            || matches!(self.no_chained_unwrap, RuleSwitch::On)
            || self.no_discarded_test_error.is_some()
            || matches!(self.no_literal_line_join, RuleSwitch::On)
            || self.no_raw_manifest_dir_in_it.is_some()
            || self.no_raw_manifest_dir_in_tests.is_some()
            || matches!(self.no_stuttering_call, RuleSwitch::On)
            || self.no_test_case_loop.is_some()
            || matches!(self.no_tuple_clone_fanout, RuleSwitch::On)
            || self.hygiene.is_active()
            || self.ladders.is_active()
            || self.projection.is_active()
            || self.bok_is_active()
    }

    #[cfg(feature = "rust-bok")]
    const fn bok_is_active(&self) -> bool {
        self.bok.is_active()
    }

    #[cfg(not(feature = "rust-bok"))]
    const fn bok_is_active(&self) -> bool {
        false
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        #[cfg(feature = "rust-bok")]
        {
            let mut ctx = RuleContext::new(path, source, out);
            self.bok.check_node(node, &mut ctx);
        }
        self.hygiene.check_node(path, node, source, out);
        self.ladders.check_node(path, node, source, out);
        self.projection.check_node(path, node, source, out);
        match node.kind() {
            "string_literal" | "raw_string_literal" => {
                self.check_string_literal(path, node, source, out);
            }
            "struct_item" | "enum_item" => {
                if matches!(self.placeholder_name, RuleSwitch::On) {
                    check_placeholder_name(path, node, source, out);
                }
                if matches!(self.serde_buffered_input, RuleSwitch::On) {
                    check_serde_buffered_input(path, node, source, out);
                }
            }
            "type_item" => {
                if matches!(self.placeholder_name, RuleSwitch::On) {
                    check_placeholder_name(path, node, source, out);
                }
            }
            "mod_item" => {
                if let Some(limit) = self.inline_test_module {
                    check_inline_test_module(path, node, source, limit, out);
                }
            }
            "macro_invocation" => self.check_macro_node(path, node, source, out),
            "if_expression" => {
                if matches!(self.if_else_enum_chain, RuleSwitch::On) {
                    check_if_else_enum_chain(path, node, source, out);
                }
            }
            "match_arm" => {
                if matches!(self.match_arm_if_else, RuleSwitch::On) {
                    check_match_arm_if_else(path, node, out);
                }
            }
            "call_expression" => self.check_call_node(path, node, source, out),
            "binary_expression" => {
                if matches!(self.no_literal_line_join, RuleSwitch::On) {
                    check_no_literal_line_join_binary(path, node, source, out);
                }
            }
            "tuple_expression" => {
                if matches!(self.no_tuple_clone_fanout, RuleSwitch::On) {
                    check_no_tuple_clone_fanout(path, node, source, out);
                }
            }
            "let_declaration" => {
                if let Some(excluded) = &self.no_discarded_test_error {
                    check_no_discarded_test_error(excluded, path, node, source, out);
                }
                if let Some(excluded) = &self.no_test_case_loop {
                    check_no_test_case_loop_let(excluded, path, node, source, out);
                }
            }
            "expression_statement" => {
                if let Some(excluded) = &self.no_discarded_test_error {
                    check_no_discarded_test_error(excluded, path, node, source, out);
                }
            }
            "for_expression" => {
                if let Some(excluded) = &self.no_test_case_loop {
                    check_no_test_case_loop_for(excluded, path, node, source, out);
                }
            }
            "function_item" => {
                if let Some(config) = &self.no_contains_chain_assert {
                    check_no_contains_chain_assert(config, path, node, source, out);
                }
            }
            _ => {}
        }
    }

    fn check_macro_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        if matches!(self.concat_macro, RuleSwitch::On) {
            check_concat_macro(path, node, source, out);
        }
        if let Some(asset_modules) = &self.include_placement {
            check_include_placement(path, node, source, asset_modules, out);
        }
        if matches!(self.include_parent_path, RuleSwitch::On) {
            check_include_parent_path(path, node, source, out);
        }
        if matches!(self.concat_manifest_dir, RuleSwitch::On) {
            check_concat_manifest_dir(path, node, source, out);
        }
        if let Some(excluded) = &self.no_raw_manifest_dir_in_it {
            check_no_raw_manifest_dir_in_it(excluded, path, node, source, out);
        }
        if let Some(excluded) = &self.no_raw_manifest_dir_in_tests {
            check_no_raw_manifest_dir_in_tests(excluded, path, node, source, out);
        }
        if let Some(excluded) = &self.no_test_case_loop {
            check_no_test_case_loop_macro(excluded, path, node, source, out);
        }
        if let Some(config) = &self.no_indoc_assert_eq {
            check_no_indoc_assert_eq(config, path, node, source, out);
        }
    }

    fn check_call_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        if matches!(self.regex_quality, RuleSwitch::On) {
            check_regex_quality(path, node, source, out);
        }
        if let Some(config) = &self.no_imperative_test_fs {
            check_no_imperative_test_fs(config, path, node, source, out);
        }
        if matches!(self.no_chained_unwrap, RuleSwitch::On) {
            check_no_chained_unwrap(path, node, source, out);
        }
        if matches!(self.no_literal_line_join, RuleSwitch::On) {
            check_no_literal_line_join_call(path, node, source, out);
        }
        if matches!(self.no_stuttering_call, RuleSwitch::On) {
            check_no_stuttering_call(path, node, source, out);
        }
    }

    fn disabled() -> Self {
        Self {
            no_escaped_quote: RuleSwitch::Off,
            no_escaped_newline: RuleSwitch::Off,
            no_bare_multiline_string: RuleSwitch::Off,
            long_embedded_text: None,
            long_inline_snapshot: None,
            placeholder_name: RuleSwitch::Off,
            inline_test_module: None,
            concat_macro: RuleSwitch::Off,
            serde_buffered_input: RuleSwitch::Off,
            include_placement: None,
            include_parent_path: RuleSwitch::Off,
            concat_manifest_dir: RuleSwitch::Off,
            if_else_enum_chain: RuleSwitch::Off,
            match_arm_if_else: RuleSwitch::Off,
            regex_quality: RuleSwitch::Off,
            no_imperative_test_fs: None,
            no_contains_chain_assert: None,
            no_indoc_assert_eq: None,
            no_chained_unwrap: RuleSwitch::Off,
            no_discarded_test_error: None,
            no_literal_line_join: RuleSwitch::Off,
            no_raw_manifest_dir_in_it: None,
            no_raw_manifest_dir_in_tests: None,
            no_stuttering_call: RuleSwitch::Off,
            no_test_case_loop: None,
            no_tuple_clone_fanout: RuleSwitch::Off,
            #[cfg(feature = "rust-bok")]
            bok: BokRules::default(),
            hygiene: HygieneRules::disabled(),
            ladders: LadderRules::disabled(),
            projection: ProjectionRules::disabled(),
        }
    }

    fn check_string_literal(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        let Some(lit) = RustString::from_node(node, source) else {
            return;
        };
        let span = node_span(node);

        if matches!(self.no_escaped_quote, RuleSwitch::On)
            && let Some(replacement) = lit.raw_quote_replacement()
        {
            out.push(
                Diagnostic::builder()
                    .rule_id("rust/no-escaped-quote")
                    .path(path)
                    .span(span)
                    .severity(Severity::Error)
                    .message("string literal escapes double quotes instead of using a raw string")
                    .note(r##"Use a raw string literal such as r#"..."#."##)
                    .fix(text_edit_for_span(span, replacement))
                    .build(),
            );
        }

        if matches!(self.no_escaped_newline, RuleSwitch::On) && lit.has_escaped_newline() {
            out.push(
                Diagnostic::builder()
                    .rule_id("rust/no-escaped-newline")
                    .path(path)
                    .span(span)
                    .severity(Severity::Error)
                    .message("multiline string uses escaped \\n instead of readable lines")
                    .note("Move fixtures to tests/fixtures/ or indent inside indoc!.")
                    .build(),
            );
        }

        let is_snapshot = is_insta_inline_snapshot(node, source);
        if matches!(self.no_bare_multiline_string, RuleSwitch::On)
            && !is_snapshot
            && lit.has_literal_newline()
        {
            let in_dedent = is_inside_dedent_macro(node, source);
            if !in_dedent || lit.has_column0_content_line() {
                out.push(
                    Diagnostic::builder()
                        .rule_id("rust/no-bare-multiline-string")
                        .path(path)
                        .span(span)
                        .severity(Severity::Error)
                        .message(
                            "multiline string must be indented in indoc!/dedent! or in a fixture file",
                        )
                        .note(
                            "Move test data into tests/fixtures/ or indent inside indoc!/dedent!.",
                        )
                        .build(),
                );
            }
        }

        if let Some(limit) = self.long_embedded_text
            && !is_snapshot
            && lit.content_line_count() > limit
        {
            out.push(
                Diagnostic::builder()
                    .rule_id("rust/long-embedded-text")
                    .path(path)
                    .span(span)
                    .severity(Severity::Error)
                    .message(format!("embedded string literal exceeds {limit} lines"))
                    .note("Move long text into src/assets/ or tests/fixtures/.")
                    .build(),
            );
        }

        if let Some(limit) = self.long_inline_snapshot
            && is_snapshot
            && lit.content_line_count() > limit
        {
            out.push(Diagnostic {
                rule_id: "rust/long-inline-snapshot".to_owned(),
                path: path.to_owned(),
                span,
                severity: Severity::Error,
                message: format!("inline snapshot exceeds {limit} lines"),
                note: Some(
                    "Accept a file snapshot under snapshots/ instead of inline @.".to_owned(),
                ),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
        }
    }
}

fn check_placeholder_name(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    if !is_in_rust_test_code(path, node, source)
        && let Some(name_node) = node.child_by_field_name("name")
        && let Ok(name) = name_node.utf8_text(source)
        && PLACEHOLDER_SUFFIXES
            .iter()
            .any(|suffix| name.len() > suffix.len() && name.ends_with(suffix))
    {
        out.push(Diagnostic {
            rule_id: "rust/placeholder-name".to_owned(),
            path: path.to_owned(),
            span: node_span(name_node),
            severity: Severity::Error,
            message: format!("type name {name:?} ends with a generic placeholder suffix"),
            note: Some("Name the type for what it represents in the domain.".to_owned()),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

fn check_inline_test_module(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    limit: usize,
    out: &mut Vec<Diagnostic>,
) {
    if node.child_by_field_name("body").is_none() || !has_test_attribute(node, source) {
        return;
    }
    let lines = node_line_count(node);
    if lines > limit {
        out.push(Diagnostic {
            rule_id: "rust/inline-test-module".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: format!("inline test module has {lines} lines (limit {limit})"),
            note: Some("Move the module into a sibling tests.rs file.".to_owned()),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

fn check_concat_macro(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let is_concat = node
        .child_by_field_name("macro")
        .and_then(|mac| mac.utf8_text(source).ok())
        .is_some_and(|name| name.rsplit("::").next() == Some("concat"));
    let allowed_env = node.utf8_text(source).is_ok_and(|full_text| {
        full_text.contains("OUT_DIR") || full_text.contains("CARGO_MANIFEST_DIR")
    });
    if is_concat && !allowed_env {
        out.push(Diagnostic {
            rule_id: "rust/concat-macro".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: "concat! joins strings inline instead of using indoc! or formatdoc!"
                .to_owned(),
            note: Some("Replace concat! with indoc!, formatdoc!, or a fixture file.".to_owned()),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}
