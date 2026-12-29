//! Sandboxed Luau rule-authoring loop: `kiban ast`, `kiban test-rule`, and
//! `kiban luau-api`.

use std::{
    fmt::Write as _,
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
    result::Result as StdResult,
    time::Instant,
};

use anyhow::{Result, anyhow};
use kiban_core::{
    diagnostic::Diagnostic,
    luau_api::{render_luau_examples, render_std_luau_defs},
    plan::{GrammarsCliOverrides, RuleSpec},
};
use kiban_luau::sandbox::evaluate_rule_source;
use kiban_stm::{MatchResult, StmConfig, compile_template_with_registry, find_matches};
use kiban_syntax::{
    Node, Parser, TsLanguage,
    dynamic::{DynamicGrammarRegistry, DynamicLoadPolicy, LoadedDynamicGrammar},
    lang::{Language, LanguageId},
};
use serde::{Serialize, Serializer, ser::SerializeStruct as _};

use crate::{
    cli::{
        AstArgs, CliOutput, LuauApiArgs, TestRuleArgs, discover_repo_root, resolve_root,
        usage_error,
    },
    commands::index_cache::load_plan_or_default,
};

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

#[derive(Debug, Clone)]
enum RuleHitSite {
    Template(MatchResult),
    Node {
        line: usize,
        column: usize,
        byte_start: usize,
        byte_end: usize,
    },
}

impl RuleHitSite {
    const fn coords(&self) -> (usize, usize, usize, usize) {
        match self {
            Self::Template(matched) => (
                matched.line,
                matched.column,
                matched.byte_start,
                matched.byte_end,
            ),
            Self::Node {
                line,
                column,
                byte_start,
                byte_end,
            } => (*line, *column, *byte_start, *byte_end),
        }
    }
}

/// One matched span produced while running `kiban test-rule`.
#[derive(Debug, Clone)]
pub struct RuleHit {
    /// Rule ID that matched.
    pub rule_id: String,
    /// Diagnostic message emitted by the rule.
    pub message: String,
    site: RuleHitSite,
}

impl RuleHit {
    /// Returns `(line, column, byte_start, byte_end)` for this hit.
    #[must_use]
    pub(crate) const fn location(&self) -> (usize, usize, usize, usize) {
        self.site.coords()
    }
}

impl Serialize for RuleHit {
    fn serialize<S: Serializer>(&self, serializer: S) -> StdResult<S::Ok, S::Error> {
        let (line, column, byte_start, byte_end) = self.site.coords();
        let mut state = serializer.serialize_struct("RuleHit", 6)?;
        state.serialize_field("rule_id", &self.rule_id)?;
        state.serialize_field("message", &self.message)?;
        state.serialize_field("line", &line)?;
        state.serialize_field("column", &column)?;
        state.serialize_field("byte_start", &byte_start)?;
        state.serialize_field("byte_end", &byte_end)?;
        state.end()
    }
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

    let grammars_cli = args.grammars.resolve_override()?;
    let anchor = (args.file != "-")
        .then(|| Path::new(&args.file).parent().map(Path::to_path_buf))
        .flatten();
    let (registry, load_diags) =
        load_authoring_registry(args.dir.clone(), anchor.as_deref(), &grammars_cli)?;

    let (lang_id, ts_lang) =
        resolve_ast_lang(args.lang.as_deref(), &args.file, &registry, &load_diags)?;
    let mut parser = Parser::new();
    parser
        .set_language(&ts_lang)
        .map_err(|err| anyhow!("grammar unavailable for {lang_id}: {err}"))?;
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
        lang: lang_id.as_key().to_owned(),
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

    let grammars_cli = args.grammars.resolve_override()?;
    let (registry, load_diags) =
        load_authoring_registry(args.dir.clone(), args.rule.parent(), &grammars_cli)?;

    let mut cases = Vec::new();
    if let Some(raw_inline) = args.inline.as_deref() {
        let snippet = if raw_inline == "-" {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf)?;
            buf
        } else {
            raw_inline.to_owned()
        };
        let lang = resolve_rule_lang(args.lang.as_deref(), &rules, None, &registry, &load_diags)?;
        let hits = evaluate_rules_on_text(&rules, &lang, &registry, &snippet)?;
        cases.push(RuleTestCase {
            name: "<inline>".to_owned(),
            expectation: "any".to_owned(),
            passed: true,
            hits,
        });
    } else if let Some(fixture_dir) = args.fixture.as_deref() {
        cases = evaluate_fixture_dir(
            &rules,
            fixture_dir,
            args.lang.as_deref(),
            &registry,
            &load_diags,
        )?;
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

fn load_authoring_registry(
    explicit_dir: Option<PathBuf>,
    anchor_dir: Option<&Path>,
    cli: &GrammarsCliOverrides,
) -> Result<(DynamicGrammarRegistry, Vec<Diagnostic>)> {
    let root = if let Some(dir) = explicit_dir {
        dir
    } else if let Some(anchor) = anchor_dir.filter(|p| !p.as_os_str().is_empty()) {
        discover_repo_root(anchor)
    } else {
        resolve_root(None)?
    };
    let plan = load_plan_or_default(&root)?;
    let cfg = plan.resolve_grammars_config(cli)?;
    let load = DynamicGrammarRegistry::load(&root, &cfg, DynamicLoadPolicy::Allow);
    Ok((load.registry, load.diagnostics))
}

fn resolve_ast_lang(
    explicit: Option<&str>,
    file: &str,
    registry: &DynamicGrammarRegistry,
    load_diags: &[Diagnostic],
) -> Result<(LanguageId, TsLanguage)> {
    if let Some(key) = explicit {
        return registry.resolve_key(key).ok_or_else(|| {
            load_diags
                .iter()
                .find(|d| {
                    d.message
                        .contains(&format!("`{}`", key.to_ascii_lowercase()))
                })
                .map_or_else(
                    || usage_error(format!("unknown language {key:?}")),
                    |diag| anyhow!("{}", diag.message),
                )
        });
    }
    let from_file = (file != "-").then(|| {
        let path = Path::new(file);
        Language::from_path(path)
            .map(|lang| (LanguageId::Builtin(lang), lang.grammar()))
            .or_else(|| {
                registry
                    .detect_path(path)
                    .map(|dynamic| (dynamic.language_id(), dynamic.language.clone()))
            })
    });
    match from_file.flatten() {
        Some(resolved) => Ok(resolved),
        None if file != "-" => load_diags.first().map_or_else(
            || {
                Err(usage_error(
                    "pass `--lang <lang>` when reading from stdin or an unrecognized extension",
                ))
            },
            |diag| Err(anyhow!("{}", diag.message)),
        ),
        None => Err(usage_error(
            "pass `--lang <lang>` when reading from stdin or an unrecognized extension",
        )),
    }
}

fn resolve_rule_lang(
    explicit: Option<&str>,
    rules: &[RuleSpec],
    file_path: Option<&Path>,
    registry: &DynamicGrammarRegistry,
    load_diags: &[Diagnostic],
) -> Result<LanguageId> {
    if let Some(key) = explicit {
        return registry
            .resolve_key(key)
            .map(|(lang_id, _)| lang_id)
            .ok_or_else(|| {
                load_diags
                    .iter()
                    .find(|d| {
                        d.message
                            .contains(&format!("`{}`", key.to_ascii_lowercase()))
                    })
                    .map_or_else(
                        || usage_error(format!("unknown language {key:?}")),
                        |diag| anyhow!("{}", diag.message),
                    )
            });
    }
    file_path
        .and_then(|path| {
            Language::from_path(path)
                .map(LanguageId::Builtin)
                .or_else(|| {
                    registry
                        .detect_path(path)
                        .map(LoadedDynamicGrammar::language_id)
                })
        })
        .or_else(|| {
            rules
                .iter()
                .filter_map(|rule| rule.lang.as_deref())
                .find_map(|key| registry.resolve_key(key).map(|(lang_id, _)| lang_id))
        })
        .ok_or_else(|| {
            load_diags.first().map_or_else(
                || {
                    usage_error(
                        "cannot infer target language; pass `--lang <lang>` or set `lang` on the rule",
                    )
                },
                |diag| anyhow!("{}", diag.message),
            )
        })
}

fn evaluate_fixture_dir(
    rules: &[RuleSpec],
    fixture_dir: &Path,
    explicit_lang: Option<&str>,
    registry: &DynamicGrammarRegistry,
    load_diags: &[Diagnostic],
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
        let lang = resolve_rule_lang(explicit_lang, rules, Some(&path), registry, load_diags)?;
        let hits = evaluate_rules_on_text(rules, &lang, registry, &source)?;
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
    lang: &LanguageId,
    registry: &DynamicGrammarRegistry,
    source: &str,
) -> Result<Vec<RuleHit>> {
    let grammar = registry
        .language_for_id(lang)
        .ok_or_else(|| anyhow!("grammar unavailable for {lang}"))?;
    let mut parser = Parser::new();
    parser
        .set_language(&grammar)
        .map_err(|err| anyhow!("grammar error: {err}"))?;
    let Some(tree) = parser.parse(source, None) else {
        return Ok(Vec::new());
    };

    let stm_cfg = StmConfig::default();
    let mut hits = Vec::new();
    for rule in rules {
        if let Some(rule_lang) = rule.lang.as_deref()
            && LanguageId::from_key_or_dynamic(rule_lang) != *lang
        {
            continue;
        }
        let message = rule
            .message
            .clone()
            .unwrap_or_else(|| format!("rule `{}` matched", rule.id));
        if let Some(pattern) = rule.pattern.as_deref() {
            let template =
                compile_template_with_registry(lang.clone(), registry, pattern, &stm_cfg, &[])?;
            let report = find_matches(&template, &tree, source, &stm_cfg);
            for matched in report.matches {
                hits.push(RuleHit {
                    rule_id: rule.id.clone(),
                    message: message.clone(),
                    site: RuleHitSite::Template(matched),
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
                site: RuleHitSite::Node {
                    line: pos.row + 1,
                    column: pos.column + 1,
                    byte_start: node.start_byte(),
                    byte_end: node.end_byte(),
                },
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
