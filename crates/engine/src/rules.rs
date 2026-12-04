//! Native rules run over parsed Tree-sitter syntax trees.

mod comments;
mod luau;
mod nix;
mod rust;
mod shell;

use std::collections::BTreeSet;

use globset::GlobSet;
use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::lang::Language;
use kiban_syntax::{Node, Tree, node_span};

pub use self::comments::COMMENTS_NO_HISTORY_RULE;
use self::comments::CommentHistoryRules;
use self::luau::LuauRules;
use self::nix::NixRules;
pub use self::rust::RUST_CARGO_COMMENTS_RULE;
use self::rust::{CargoCommentRules, RustRules};
use self::shell::ShellRules;
use crate::checks::Selector;
use crate::files::compile_glob_set;

#[derive(Debug)]
struct CustomRule {
    id: String,
    lang: Language,
    files: Option<GlobSet>,
    selector: String,
    pattern: Option<String>,
    severity: Severity,
    message: String,
}

/// Active native rules compiled from a [`Plan`].
#[derive(Debug)]
pub struct CompiledRules {
    rust: RustRules,
    cargo_comments: CargoCommentRules,
    comments: CommentHistoryRules,
    luau: LuauRules,
    shell: ShellRules,
    nix: NixRules,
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
        let rust = RustRules::from_plan(plan)?;
        let cargo_comments = CargoCommentRules::from_plan(plan)?;
        let comments = CommentHistoryRules::from_plan(plan)?;
        let luau = LuauRules::from_plan(plan);
        let shell = ShellRules::from_plan(plan);
        let nix = NixRules::from_plan(plan);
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
            let Some(selector) = &spec.on else {
                continue;
            };
            let files =
                if spec.files.is_empty() { None } else { Some(compile_glob_set(&spec.files)?) };
            let message = spec
                .message
                .clone()
                .unwrap_or_else(|| format!("matched rule {}", spec.id));
            custom.push(CustomRule {
                id: spec.id.clone(),
                lang,
                files,
                selector: selector.clone(),
                pattern: spec.pattern.clone(),
                severity: spec.severity,
                message,
            });
        }

        Ok(Self {
            rust,
            cargo_comments,
            comments,
            luau,
            shell,
            nix,
            custom,
        })
    }

    /// Returns true when at least one rule targets `lang`.
    #[must_use]
    pub fn has_rules_for(&self, lang: Language) -> bool {
        (self.comments.is_active() && is_code_language(lang))
            || self.has_builtin_for(lang)
            || self.custom.iter().any(|rule| rule.lang == lang)
    }

    /// Returns true when at least one active rule for `lang` can match
    /// `selectors` (or any rule targets `lang` when `selectors` is empty).
    #[must_use]
    pub fn may_match_selectors(&self, lang: Language, selectors: &[Selector]) -> bool {
        if selectors.is_empty() {
            return self.has_rules_for(lang);
        }
        if self.comments.is_active()
            && is_code_language(lang)
            && selectors.iter().any(|sel| {
                sel.matches_namespace("comments") || sel.matches_id(COMMENTS_NO_HISTORY_RULE)
            })
        {
            return true;
        }
        if self
            .custom
            .iter()
            .any(|rule| rule.lang == lang && selectors.iter().any(|sel| sel.matches_id(&rule.id)))
        {
            return true;
        }
        if !self.has_builtin_for(lang) {
            return false;
        }
        let Some(namespace) = builtin_namespace(lang) else {
            return false;
        };
        selectors.iter().any(|sel| sel.matches_namespace(namespace))
    }

    fn has_builtin_for(&self, lang: Language) -> bool {
        match lang {
            Language::Rust => self.rust.is_active(),
            Language::Toml => self.cargo_comments.is_active(),
            Language::Luau => self.luau.is_active(),
            Language::Bash => self.shell.is_active(),
            Language::Nix => self.nix.is_active(),
            Language::Yaml
            | Language::Swift
            | Language::Go
            | Language::TypeScript
            | Language::Tsx => false,
        }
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
                rule.lang == lang && rule.files.as_ref().is_none_or(|globs| globs.is_match(path))
            })
            .collect();

        let mut out = Vec::new();
        if lang == Language::Toml {
            self.cargo_comments.check_tree(path, tree, source, &mut out);
        }
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            if is_code_language(lang) {
                self.comments.check_node(path, node, source, &mut out);
            }
            match lang {
                Language::Rust => self.rust.check_node(path, node, source, &mut out),
                Language::Luau => self.luau.check_node(path, node, source, &mut out),
                Language::Bash => self.shell.check_node(path, node, source, &mut out),
                Language::Nix => self.nix.check_node(path, node, source, &mut out),
                Language::Toml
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

/// On/off toggle shared across built-in Tree-sitter rule groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuleSwitch {
    Off,
    On,
}

pub(super) fn switch_for(plan: &Plan, id: &str) -> RuleSwitch {
    if rule_enabled(&plan.disabled, id) { RuleSwitch::On } else { RuleSwitch::Off }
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
    if node.kind() != rule.selector {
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
        span: node_span(node),
        severity: rule.severity,
        message: rule.message.clone(),
        note: None,
        fix: None,
    });
}

const fn is_code_language(lang: Language) -> bool {
    !matches!(lang, Language::Toml | Language::Yaml)
}

const fn builtin_namespace(lang: Language) -> Option<&'static str> {
    match lang {
        Language::Rust | Language::Toml => Some("rust"),
        Language::Luau => Some("luau"),
        Language::Bash => Some("shell"),
        Language::Nix => Some("nix"),
        Language::Yaml | Language::Swift | Language::Go | Language::TypeScript | Language::Tsx => {
            None
        }
    }
}
