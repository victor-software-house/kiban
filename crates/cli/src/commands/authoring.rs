//! Sandboxed Luau rule-authoring loop: `kiban ast`, `kiban test-rule`, and
//! `kiban luau-api`.

mod test_rule;

use std::{
    fmt::Write as _,
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow};
use kiban_core::{
    diagnostic::Diagnostic,
    luau_api::{render_luau_examples, render_std_luau_defs},
    plan::GrammarsCliOverrides,
};
use kiban_syntax::{
    Node, Parser, TsLanguage,
    dynamic::{DynamicGrammarRegistry, DynamicLoadPolicy},
    lang::{Language, LanguageId},
};
use serde::Serialize;

pub(crate) use self::test_rule::run_test_rule_cmd;
pub use self::test_rule::{RuleHit, RuleTestCase, TestRuleOutcome};
use crate::{
    cli::{AstArgs, CliOutput, LuauApiArgs, discover_repo_root, resolve_root, usage_error},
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
