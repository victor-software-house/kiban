//! Native rules run over parsed Tree-sitter syntax trees.

mod luau;
mod rust;

use std::collections::BTreeSet;

use globset::GlobSet;
use tree_sitter::{Node, Tree};

use self::luau::LuauRules;
use self::rust::RustRules;
use crate::diagnostic::{Diagnostic, Span};
use crate::error::KibanError;
use crate::files::compile_glob_set;
use crate::lang::Language;
use crate::plan::{Plan, Severity};

/// Declarative custom rule compiled from `.kiban/*.luau` for native Phase 2
/// execution.
#[derive(Debug)]
struct CustomRule {
    id: String,
    lang: Language,
    files: Option<GlobSet>,
    node_kind: String,
    pattern: Option<String>,
    severity: Severity,
    message: String,
}

/// Active native rules compiled from a [`Plan`].
#[derive(Debug)]
pub struct CompiledRules {
    rust: RustRules,
    luau: LuauRules,
    custom: Vec<CustomRule>,
}

impl CompiledRules {
    /// Compiles built-in pack rules and declarative custom rules from `plan`.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Eval`] when a custom rule names an unknown
    /// language or invalid file glob.
    pub fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let rust = RustRules::from_plan(plan);
        let luau = LuauRules::from_plan(plan);
        let mut custom = Vec::new();

        for spec in &plan.rules {
            if spec.has_callback || plan.disabled.contains(&spec.id) {
                continue;
            }
            if spec.severity == Severity::Off {
                continue;
            }
            let Some(lang_key) = &spec.lang else {
                continue;
            };
            let lang = Language::from_key(lang_key).ok_or_else(|| {
                KibanError::Eval(format!(
                    "rule {:?} references unsupported language {lang_key:?}",
                    spec.id
                ))
            })?;
            let Some(node_kind) = &spec.on else {
                continue;
            };
            let files = if spec.files.is_empty() {
                None
            } else {
                Some(compile_glob_set(&spec.files)?)
            };
            let message = spec
                .message
                .clone()
                .unwrap_or_else(|| format!("matched rule {}", spec.id));
            custom.push(CustomRule {
                id: spec.id.clone(),
                lang,
                files,
                node_kind: node_kind.clone(),
                pattern: spec.pattern.clone(),
                severity: spec.severity,
                message,
            });
        }

        Ok(Self { rust, luau, custom })
    }

    /// Returns true when at least one rule targets `lang`.
    #[must_use]
    pub fn has_rules_for(&self, lang: Language) -> bool {
        let builtin = match lang {
            Language::Rust => self.rust.is_active(),
            Language::Luau => self.luau.is_active(),
            Language::Bash
            | Language::Nix
            | Language::Toml
            | Language::Yaml
            | Language::Swift
            | Language::Go
            | Language::TypeScript
            | Language::Tsx => false,
        };
        builtin || self.custom.iter().any(|rule| rule.lang == lang)
    }

    /// Evaluates every active rule for `lang` in one `TreeCursor` pass.
    #[must_use]
    pub fn evaluate_tree(
        &self,
        lang: Language,
        path: &str,
        tree: &Tree,
        source: &[u8],
    ) -> Vec<Diagnostic> {
        let custom_for_file: Vec<&CustomRule> = self
            .custom
            .iter()
            .filter(|rule| {
                rule.lang == lang
                    && rule
                        .files
                        .as_ref()
                        .is_none_or(|globs| globs.is_match(path))
            })
            .collect();

        let mut out = Vec::new();
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            match lang {
                Language::Rust => self.rust.check_node(path, node, source, &mut out),
                Language::Luau => self.luau.check_node(path, node, source, &mut out),
                Language::Bash
                | Language::Nix
                | Language::Toml
                | Language::Yaml
                | Language::Swift
                | Language::Go
                | Language::TypeScript
                | Language::Tsx => {}
            }
            for rule in &custom_for_file {
                check_custom_node(rule, path, node, source, &mut out);
            }

            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return out;
                }
            }
        }
    }
}

pub(super) fn pack_enabled(packs: &[String], names: &[&str]) -> bool {
    packs.iter().any(|pack| names.contains(&pack.as_str()))
}

pub(super) fn rule_enabled(disabled: &BTreeSet<String>, id: &str) -> bool {
    !disabled.contains(id)
}

fn check_custom_node(
    rule: &CustomRule,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if node.kind() != rule.node_kind {
        return;
    }
    if let Some(needle) = &rule.pattern {
        let Ok(text) = node.utf8_text(source) else {
            return;
        };
        if !text.contains(needle.as_str()) {
            return;
        }
    }
    out.push(Diagnostic {
        rule_id: rule.id.clone(),
        path: path.to_owned(),
        span: Span::from_node(node),
        severity: rule.severity,
        message: rule.message.clone(),
        note: None,
        fix: None,
    });
}
