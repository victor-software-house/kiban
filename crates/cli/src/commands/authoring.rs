//! Sandboxed Luau rule-authoring loop: `kiban ast`, `kiban test-rule`, and
//! `kiban luau-api`.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _};
use std::path::Path;
use std::time::Instant;

use anyhow::{Result, anyhow};
use kiban_core::luau_api::{render_luau_examples, render_std_luau_defs};
use kiban_core::plan::RuleSpec;
use kiban_luau::sandbox::evaluate_rule_source;
use kiban_stm::{StmConfig, compile_template, find_matches};
use kiban_syntax::lang::Language;
use kiban_syntax::{Node, Parser};
use serde::Serialize;

use crate::cli::{AstArgs, CliOutput, LuauApiArgs, TestRuleArgs, usage_error};

/// Structured output returned by `kiban ast`.
#[derive(Debug, Clone, Serialize)]
pub struct AstOutcome {
    /// Target Tree-sitter language key.
    pub lang: String,
    /// Input path or `"<stdin>"`.
    pub path: String,
    /// Total Tree-sitter nodes formatted.
    pub node_count: usize,
    /// Indented syntax tree output.
    pub tree_text: String,
}

/// One matched span produced while running `kiban test-rule`.
#[derive(Debug, Clone, Serialize)]
pub struct RuleHit {
    /// Rule ID that matched.
    pub rule_id: String,
    /// Diagnostic message emitted by the rule.
    pub message: String,
    /// 1-indexed start line.
    pub line: usize,
    /// 1-indexed start column.
    pub column: usize,
    /// Start byte offset.
    pub byte_start: usize,
    /// End byte offset.
    pub byte_end: usize,
}

/// One fixture case evaluated by `kiban test-rule`.
#[derive(Debug, Clone, Serialize)]
pub struct RuleTestCase {
    /// Case label (`<inline>` or fixture filename).
    pub name: String,
    /// Expected match polarity (`any`, `violation`, or `clean`).
    pub expectation: String,
    /// True when the case satisfied its expectation.
    pub passed: bool,
    /// Matched hits in source order.
    pub hits: Vec<RuleHit>,
}

/// Structured output returned by `kiban test-rule`.
#[derive(Debug, Clone, Serialize)]
pub struct TestRuleOutcome {
    /// Path to the tested Luau rule file.
    pub rule_path: String,
    /// Number of rules parsed inside the Phase-1 sandbox.
    pub rule_count: usize,
    /// Wall-clock evaluation time in microseconds.
    pub elapsed_micros: u64,
    /// True when every evaluated case passed.
    pub passed: bool,
    /// Per-case evaluation results.
    pub cases: Vec<RuleTestCase>,
}

/// Structured output returned by `kiban luau-api`.
#[derive(Debug, Clone, Serialize)]
pub struct LuauApiOutcome {
    /// True when runnable examples were appended.
    pub include_examples: bool,
    /// Rendered `.d.luau` declarations (plus examples when requested).
    pub text: String,
}

pub(crate) fn run_ast_cmd(args: &AstArgs) -> Result<CliOutput> {
    let (source, display_path) = if args.file == "-" {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf)?;
        (buf, "<stdin>".to_owned())
    } else {
        let text = fs::read_to_string(&args.file)
            .map_err(|err| anyhow!("cannot read {}: {err}", args.file))?;
        (text, args.file.clone())
    };

    let lang = resolve_ast_lang(args.lang.as_deref(), &args.file)?;
    let mut parser = Parser::new();
    parser
        .set_language(&lang.grammar())
        .map_err(|err| anyhow!("grammar unavailable for {lang:?}: {err}"))?;
    let tree = parser
        .parse(&source, None)
        .ok_or_else(|| anyhow!("failed to parse {display_path}"))?;

    let mut tree_text = String::new();
    let mut node_count = 0usize;
    format_cst(
        tree.root_node(),
        None,
        source.as_bytes(),
        0,
        args.max_depth,
        &mut node_count,
        &mut tree_text,
    );

    Ok(CliOutput::Ast(Box::new(AstOutcome {
        lang: lang.as_key().to_owned(),
        path: display_path,
        node_count,
        tree_text,
    })))
}

pub(crate) fn run_test_rule_cmd(args: &TestRuleArgs) -> Result<CliOutput> {
    let started = Instant::now();
    let rule_src = fs::read_to_string(&args.rule)
        .map_err(|err| anyhow!("cannot read rule {}: {err}", args.rule.display()))?;
    let display_rule = args.rule.display().to_string();
    let rules = evaluate_rule_source(&rule_src, &display_rule)?;
    if rules.is_empty() {
        return Err(usage_error(format!(
            r#"no `rule "..." {{ ... }}` declarations found in {display_rule}"#
        )));
    }

    let mut cases = Vec::new();
    if let Some(raw_inline) = args.inline.as_deref() {
        let snippet = if raw_inline == "-" {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf)?;
            buf
        } else {
            raw_inline.to_owned()
        };
        let lang = resolve_rule_lang(args.lang.as_deref(), &rules, None)?;
        let hits = evaluate_rules_on_text(&rules, lang, &snippet)?;
        cases.push(RuleTestCase {
            name: "<inline>".to_owned(),
            expectation: "any".to_owned(),
            passed: true,
            hits,
        });
    } else if let Some(fixture_dir) = args.fixture.as_deref() {
        cases = evaluate_fixture_dir(&rules, fixture_dir, args.lang.as_deref())?;
    } else {
        return Err(usage_error(
            "pass either `--inline <code|->` or `--fixture <dir>` to `kiban test-rule`",
        ));
    }

    let passed = cases.iter().all(|c| c.passed);
    let elapsed_micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);

    Ok(CliOutput::TestRule(Box::new(TestRuleOutcome {
        rule_path: display_rule,
        rule_count: rules.len(),
        elapsed_micros,
        passed,
        cases,
    })))
}

pub(crate) fn run_luau_api_cmd(args: &LuauApiArgs) -> CliOutput {
    let mut text = render_std_luau_defs();
    if args.examples {
        text.push('\n');
        text.push_str(&render_luau_examples());
    }
    CliOutput::LuauApi(Box::new(LuauApiOutcome {
        include_examples: args.examples,
        text,
    }))
}

fn resolve_ast_lang(explicit: Option<&str>, file: &str) -> Result<Language> {
    if let Some(key) = explicit {
        return Language::from_key(key)
            .ok_or_else(|| usage_error(format!("unknown language {key:?}")));
    }
    if file != "-"
        && let Some(lang) = Language::from_path(Path::new(file))
    {
        return Ok(lang);
    }
    Err(usage_error(
        "pass `--lang <lang>` when reading from stdin or an unrecognized extension",
    ))
}

fn resolve_rule_lang(
    explicit: Option<&str>,
    rules: &[RuleSpec],
    file_path: Option<&Path>,
) -> Result<Language> {
    if let Some(key) = explicit {
        return Language::from_key(key)
            .ok_or_else(|| usage_error(format!("unknown language {key:?}")));
    }
    if let Some(path) = file_path
        && let Some(lang) = Language::from_path(path)
    {
        return Ok(lang);
    }
    for rule in rules {
        if let Some(key) = rule.lang.as_deref()
            && let Some(lang) = Language::from_key(key)
        {
            return Ok(lang);
        }
    }
    Err(usage_error(
        "cannot infer target language; pass `--lang <lang>` or set `lang` on the rule",
    ))
}

fn evaluate_fixture_dir(
    rules: &[RuleSpec],
    fixture_dir: &Path,
    explicit_lang: Option<&str>,
) -> Result<Vec<RuleTestCase>> {
    let mut entries: Vec<_> = fs::read_dir(fixture_dir)
        .map_err(|err| anyhow!("cannot read fixture dir {}: {err}", fixture_dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    entries.sort();

    let mut cases = Vec::with_capacity(entries.len());
    for path in entries {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("fixture")
            .to_owned();
        let source = fs::read_to_string(&path)?;
        let lang = resolve_rule_lang(explicit_lang, rules, Some(&path))?;
        let hits = evaluate_rules_on_text(rules, lang, &source)?;
        let (expectation, passed) = if name.starts_with("expect-violation") {
            ("violation".to_owned(), !hits.is_empty())
        } else if name.starts_with("expect-clean") {
            ("clean".to_owned(), hits.is_empty())
        } else {
            ("any".to_owned(), true)
        };
        cases.push(RuleTestCase {
            name,
            expectation,
            passed,
            hits,
        });
    }
    Ok(cases)
}

fn evaluate_rules_on_text(
    rules: &[RuleSpec],
    lang: Language,
    source: &str,
) -> Result<Vec<RuleHit>> {
    let mut parser = Parser::new();
    parser
        .set_language(&lang.grammar())
        .map_err(|err| anyhow!("grammar error: {err}"))?;
    let Some(tree) = parser.parse(source, None) else {
        return Ok(Vec::new());
    };

    let stm_cfg = StmConfig::default();
    let mut hits = Vec::new();
    for rule in rules {
        if let Some(rule_lang) = rule.lang.as_deref()
            && Language::from_key(rule_lang) != Some(lang)
        {
            continue;
        }
        let message = rule
            .message
            .clone()
            .unwrap_or_else(|| format!("rule `{}` matched", rule.id));
        if let Some(pattern) = rule.pattern.as_deref() {
            let template = compile_template(lang, pattern, &stm_cfg, &[])?;
            let report = find_matches(&template, &tree, source, &stm_cfg);
            for matched in report.matches {
                hits.push(RuleHit {
                    rule_id: rule.id.clone(),
                    message: message.clone(),
                    line: matched.line,
                    column: matched.column,
                    byte_start: matched.byte_start,
                    byte_end: matched.byte_end,
                });
            }
        } else if let Some(node_kind) = rule.on.as_deref() {
            collect_matching_nodes(tree.root_node(), node_kind, &rule.id, &message, &mut hits);
        }
    }
    Ok(hits)
}

fn collect_matching_nodes(
    root: Node<'_>,
    target_kind: &str,
    rule_id: &str,
    message: &str,
    hits: &mut Vec<RuleHit>,
) {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.kind() == target_kind {
            let pos = node.start_position();
            hits.push(RuleHit {
                rule_id: rule_id.to_owned(),
                message: message.to_owned(),
                line: pos.row + 1,
                column: pos.column + 1,
                byte_start: node.start_byte(),
                byte_end: node.end_byte(),
            });
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn format_cst(
    node: Node<'_>,
    field_name: Option<&str>,
    source: &[u8],
    depth: usize,
    max_depth: Option<usize>,
    node_count: &mut usize,
    out: &mut String,
) {
    if max_depth.is_some_and(|cap| depth > cap) {
        return;
    }
    *node_count += 1;
    for _ in 0..depth {
        out.push_str("  ");
    }
    if let Some(field) = field_name {
        let _ = write!(out, "{field}: ");
    }
    let _ = write!(
        out,
        "{} [{}..{}]",
        node.kind(),
        node.start_byte(),
        node.end_byte()
    );
    if node.child_count() == 0
        && let Some(text) = source
            .get(node.start_byte()..node.end_byte())
            .and_then(|bytes| str::from_utf8(bytes).ok())
    {
        let escaped = text.replace('\n', "\\n").replace('\r', "\\r");
        let _ = write!(out, " {escaped:?}");
    }
    out.push('\n');

    let mut cursor = node.walk();
    if cursor.goto_first_child() {
        loop {
            let child = cursor.node();
            let child_field = cursor.field_name();
            format_cst(
                child,
                child_field,
                source,
                depth + 1,
                max_depth,
                node_count,
                out,
            );
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
}
