//! Native rules run over parsed Tree-sitter syntax trees.

mod comments;
#[cfg(feature = "rust-bok")]
pub mod context;
pub(crate) mod dispatch;
#[cfg(feature = "luau")]
mod luau;
#[cfg(feature = "nix")]
mod nix;
#[cfg(feature = "rust")]
mod rust;
#[cfg(feature = "shell")]
mod shell;
#[cfg(feature = "swift")]
mod swift;

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    plan::{Plan, SanityConfig, Severity},
};
#[cfg(any(feature = "rust", feature = "nix", feature = "swift"))]
use kiban_syntax::{Node, node_span};
use kiban_syntax::{
    Tree,
    dynamic::DynamicGrammarRegistry,
    lang::{Language, LanguageId},
};
use serde_json::Value;

#[cfg(feature = "rust-bok")]
#[cfg_attr(docsrs, doc(cfg(feature = "rust-bok")))]
pub use self::context::{RuleContext, RuleFinding};
#[cfg(feature = "luau")]
use self::luau::LuauRules;
#[cfg(feature = "nix")]
use self::nix::NixRules;
#[cfg(feature = "rust")]
#[cfg_attr(docsrs, doc(cfg(feature = "rust")))]
pub use self::rust::RUST_CARGO_COMMENTS_RULE;
#[cfg(feature = "rust-bok")]
#[cfg_attr(docsrs, doc(cfg(feature = "rust-bok")))]
pub use self::rust::bok;
#[cfg(feature = "rust")]
use self::rust::{CargoCommentRules, RustRules};
#[cfg(feature = "shell")]
use self::shell::ShellRules;
#[cfg(feature = "swift")]
use self::swift::SwiftRules;
pub use self::{
    comments::COMMENTS_NO_HISTORY_RULE,
    dispatch::{DirOverrideCache, DirOverrideRule, SANITY_BREAKER_RULE},
};
use self::{
    comments::CommentHistoryRules,
    dispatch::{
        DeclarativeRulePayload, DiagnosticTemplate, RuleEnum, apply_sanity_breakers,
        collect_tree_node_ids, evaluate_rules_bucketed,
    },
};
use crate::{
    checks::{Selector, normalize_id},
    files::compile_glob_set,
};

/// Active native rules compiled from a [`Plan`].
#[derive(Debug)]
pub struct CompiledRules {
    #[cfg(feature = "rust")]
    rust: RustRules,
    #[cfg(feature = "rust")]
    cargo_comments: CargoCommentRules,
    comments: CommentHistoryRules,
    #[cfg(feature = "luau")]
    luau: LuauRules,
    #[cfg(feature = "shell")]
    shell: ShellRules,
    #[cfg(feature = "nix")]
    nix: NixRules,
    #[cfg(feature = "swift")]
    swift: SwiftRules,
    custom_by_lang: BTreeMap<LanguageId, Vec<RuleEnum>>,
    rule_allows: BTreeMap<String, Vec<String>>,
    sanity: SanityConfig,
}

impl CompiledRules {
    /// Compiles built-in pack rules and declarative custom rules from `plan`.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Eval`] when a custom rule names an unknown
    /// language or invalid file glob.
    pub fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        Self::from_plan_with_grammars(plan, &DynamicGrammarRegistry::empty())
    }

    /// Compiles built-in pack rules and declarative custom rules from `plan`,
    /// resolving dynamic language node IDs through `registry`.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError`] when a custom rule names an unknown language
    /// or invalid file glob.
    pub fn from_plan_with_grammars(
        plan: &Plan,
        registry: &DynamicGrammarRegistry,
    ) -> Result<Self, KibanError> {
        #[cfg(feature = "rust")]
        let rust = RustRules::from_plan(plan)?;
        #[cfg(feature = "rust")]
        let cargo_comments = CargoCommentRules::from_plan(plan)?;
        let comments = CommentHistoryRules::from_plan(plan)?;
        #[cfg(feature = "luau")]
        let luau = LuauRules::from_plan(plan);
        #[cfg(feature = "shell")]
        let shell = ShellRules::from_plan(plan);
        #[cfg(feature = "nix")]
        let nix = NixRules::from_plan(plan);
        #[cfg(feature = "swift")]
        let swift = SwiftRules::from_plan(plan)?;
        let mut custom_by_lang: BTreeMap<LanguageId, Vec<RuleEnum>> = BTreeMap::new();
        let mut rule_allows: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (rule_id, cfg) in &plan.overrides {
            let Some(arr) = cfg.get("allow").and_then(Value::as_array) else {
                continue;
            };
            let entries: Vec<String> = arr
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect();
            if !entries.is_empty() {
                rule_allows
                    .entry(normalize_id(rule_id))
                    .or_default()
                    .extend(entries);
            }
        }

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
            let lang_id = resolve_rule_lang_id(lang_key, plan, registry).ok_or_else(|| {
                KibanError::grammar(
                    lang_key,
                    format!("unsupported language referenced by rule `{}`", spec.id),
                )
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
            let mut allow = spec.allow.clone();
            if let Some(extra) = rule_allows.get(&normalize_id(&spec.id)) {
                allow.extend(extra.iter().cloned());
            }
            let selector_kind_id = registry.language_for_id(&lang_id).and_then(|grammar| {
                let raw_id = grammar.id_for_node_kind(selector, true);
                (raw_id != 0).then_some(raw_id)
            });
            let diagnostic = DiagnosticTemplate::new(spec.id.clone(), spec.severity, message);
            custom_by_lang
                .entry(lang_id)
                .or_default()
                .push(RuleEnum::from_payload(DeclarativeRulePayload {
                    diagnostic,
                    files,
                    selector: selector.clone(),
                    selector_kind_id,
                    pattern: spec.pattern.clone(),
                    allow,
                }));
        }

        Ok(Self {
            #[cfg(feature = "rust")]
            rust,
            #[cfg(feature = "rust")]
            cargo_comments,
            comments,
            #[cfg(feature = "luau")]
            luau,
            #[cfg(feature = "shell")]
            shell,
            #[cfg(feature = "nix")]
            nix,
            #[cfg(feature = "swift")]
            swift,
            custom_by_lang,
            rule_allows,
            sanity: plan.sanity,
        })
    }

    /// Returns true when at least one rule targets `lang`.
    #[must_use]
    pub fn has_rules_for(&self, lang: Language) -> bool {
        self.has_rules_for_id(&LanguageId::Builtin(lang))
    }

    /// Returns true when at least one rule targets built-in or dynamic `lang`.
    #[must_use]
    pub fn has_rules_for_id(&self, lang: &LanguageId) -> bool {
        let builtin_hit = lang
            .as_builtin()
            .is_some_and(|builtin| self.has_builtin_for(builtin));
        (self.comments.is_active() && is_code_language_id(lang))
            || builtin_hit
            || self
                .custom_by_lang
                .get(lang)
                .is_some_and(|list| !list.is_empty())
    }

    /// Returns true when at least one active rule for `lang` can match
    /// `selectors` (or any rule targets `lang` when `selectors` is empty).
    #[must_use]
    pub fn may_match_selectors(&self, lang: Language, selectors: &[Selector]) -> bool {
        self.may_match_selectors_for_id(&LanguageId::Builtin(lang), selectors)
    }

    /// Returns true when at least one active rule for built-in or dynamic
    /// `lang` can match `selectors`.
    #[must_use]
    pub fn may_match_selectors_for_id(&self, lang: &LanguageId, selectors: &[Selector]) -> bool {
        if selectors.is_empty() {
            return self.has_rules_for_id(lang);
        }
        let builtin_hit = lang.as_builtin().is_some_and(|builtin| {
            self.has_builtin_for(builtin)
                && builtin_namespace(builtin)
                    .is_some_and(|ns| selectors.iter().any(|sel| sel.matches_namespace(ns)))
        });
        (self.comments.is_active()
            && is_code_language_id(lang)
            && selectors.iter().any(|sel| {
                sel.matches_namespace("comments") || sel.matches_id(COMMENTS_NO_HISTORY_RULE)
            }))
            || self.custom_by_lang.get(lang).is_some_and(|list| {
                list.iter().any(|rule| {
                    selectors
                        .iter()
                        .any(|sel| sel.matches_id(rule.as_declarative().id()))
                })
            })
            || builtin_hit
    }

    #[cfg_attr(
        not(any(
            feature = "rust",
            feature = "shell",
            feature = "nix",
            feature = "swift",
            feature = "luau"
        )),
        expect(
            clippy::unused_self,
            reason = "inspects compiled language rule fields when language features are enabled"
        )
    )]
    fn has_builtin_for(&self, lang: Language) -> bool {
        match lang {
            #[cfg(feature = "rust")]
            Language::Rust => self.rust.is_active(),
            #[cfg(not(feature = "rust"))]
            Language::Rust => false,
            #[cfg(feature = "rust")]
            Language::Toml => self.cargo_comments.is_active(),
            #[cfg(not(feature = "rust"))]
            Language::Toml => false,
            #[cfg(feature = "luau")]
            Language::Luau => self.luau.is_active(),
            #[cfg(not(feature = "luau"))]
            Language::Luau => false,
            #[cfg(feature = "shell")]
            Language::Bash => self.shell.is_active(),
            #[cfg(not(feature = "shell"))]
            Language::Bash => false,
            #[cfg(feature = "nix")]
            Language::Nix => self.nix.is_active(),
            #[cfg(not(feature = "nix"))]
            Language::Nix => false,
            #[cfg(feature = "swift")]
            Language::Swift => self.swift.is_active(),
            #[cfg(not(feature = "swift"))]
            Language::Swift => false,
            Language::Yaml
            | Language::Go
            | Language::Python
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
        self.evaluate_tree_for_id(&LanguageId::Builtin(lang), path, tree, source)
    }

    /// Evaluates every active rule for built-in or dynamic `lang` in one
    /// `TreeCursor` pass.
    #[must_use]
    pub fn evaluate_tree_for_id(
        &self,
        lang: &LanguageId,
        path: &str,
        tree: &Tree,
        source: &[u8],
    ) -> Vec<Diagnostic> {
        let mut out = self.evaluate_builtins_for_id(lang, path, tree, source);
        if let Some(lang_rules) = self.custom_by_lang.get(lang)
            && !lang_rules.is_empty()
        {
            let file_node_ids = collect_tree_node_ids(tree);
            let (custom_diags, _) =
                evaluate_rules_bucketed::<false>(lang_rules, path, tree, source, &file_node_ids);
            out.extend(custom_diags);
        }
        let filtered = self.apply_rule_allows(source, out);
        apply_sanity_breakers(path, tree, self.sanity, filtered)
    }

    /// Evaluates every active rule for `lang` while recording per-rule timing
    /// microseconds when requested via `--timings`.
    #[must_use]
    pub fn evaluate_tree_timed(
        &self,
        lang: Language,
        path: &str,
        tree: &Tree,
        source: &[u8],
    ) -> (Vec<Diagnostic>, BTreeMap<String, u64>) {
        self.evaluate_tree_timed_for_id(&LanguageId::Builtin(lang), path, tree, source)
    }

    /// Evaluates every active rule for built-in or dynamic `lang` while
    /// recording per-rule timing microseconds.
    #[must_use]
    pub fn evaluate_tree_timed_for_id(
        &self,
        lang: &LanguageId,
        path: &str,
        tree: &Tree,
        source: &[u8],
    ) -> (Vec<Diagnostic>, BTreeMap<String, u64>) {
        let mut out = self.evaluate_builtins_for_id(lang, path, tree, source);
        let mut timings = BTreeMap::new();
        if let Some(lang_rules) = self.custom_by_lang.get(lang)
            && !lang_rules.is_empty()
        {
            let file_node_ids = collect_tree_node_ids(tree);
            let (custom_diags, custom_timings) =
                evaluate_rules_bucketed::<true>(lang_rules, path, tree, source, &file_node_ids);
            out.extend(custom_diags);
            timings = custom_timings;
        }
        let filtered = self.apply_rule_allows(source, out);
        let bounded = apply_sanity_breakers(path, tree, self.sanity, filtered);
        (bounded, timings)
    }

    fn evaluate_builtins_for_id(
        &self,
        lang: &LanguageId,
        path: &str,
        tree: &Tree,
        source: &[u8],
    ) -> Vec<Diagnostic> {
        let Some(builtin) = lang.as_builtin() else {
            if !self.comments.is_active() {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut cursor = tree.walk();
            loop {
                self.comments
                    .check_node(path, cursor.node(), source, &mut out);
                if cursor.goto_first_child() {
                    continue;
                }
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return out;
                    }
                }
            }
        };
        self.evaluate_builtins(builtin, path, tree, source)
    }

    fn evaluate_builtins(
        &self,
        lang: Language,
        path: &str,
        tree: &Tree,
        source: &[u8],
    ) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        #[cfg(feature = "rust")]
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
                #[cfg(feature = "rust")]
                Language::Rust => self.rust.check_node(path, node, source, &mut out),
                #[cfg(not(feature = "rust"))]
                Language::Rust => {}
                #[cfg(feature = "luau")]
                Language::Luau => self.luau.check_node(path, node, source, &mut out),
                #[cfg(not(feature = "luau"))]
                Language::Luau => {}
                #[cfg(feature = "shell")]
                Language::Bash => self.shell.check_node(path, node, source, &mut out),
                #[cfg(not(feature = "shell"))]
                Language::Bash => {}
                #[cfg(feature = "nix")]
                Language::Nix => self.nix.check_node(path, node, source, &mut out),
                #[cfg(not(feature = "nix"))]
                Language::Nix => {}
                #[cfg(feature = "swift")]
                Language::Swift => self.swift.check_node(path, node, source, &mut out),
                #[cfg(not(feature = "swift"))]
                Language::Swift => {}
                Language::Toml
                | Language::Yaml
                | Language::Go
                | Language::Python
                | Language::TypeScript
                | Language::Tsx => {}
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

    fn apply_rule_allows(&self, source: &[u8], diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
        if self.rule_allows.is_empty() {
            return diagnostics;
        }
        diagnostics
            .into_iter()
            .filter(|diag| {
                let Some(tokens) = self.rule_allows.get(&normalize_id(&diag.rule_id)) else {
                    return true;
                };
                let snippet = source
                    .get(diag.span.byte_start..diag.span.byte_end.min(source.len()))
                    .and_then(|bytes| str::from_utf8(bytes).ok())
                    .unwrap_or("");
                !tokens.iter().any(|tok| {
                    !tok.is_empty()
                        && (diag.path.contains(tok.as_str())
                            || snippet.contains(tok.as_str())
                            || diag.message.contains(tok.as_str()))
                })
            })
            .collect()
    }
}

/// On/off toggle shared across built-in Tree-sitter rule groups.
#[cfg(any(
    feature = "rust",
    feature = "shell",
    feature = "nix",
    feature = "swift"
))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuleSwitch {
    #[default]
    Off,
    On,
}

#[cfg(any(feature = "rust", feature = "nix", feature = "swift"))]
pub(super) fn push_error_diag(
    path: &str,
    node: Node<'_>,
    rule_id: &str,
    message: &str,
    hint: &str,
    out: &mut Vec<Diagnostic>,
) {
    out.push(
        Diagnostic::builder()
            .rule_id(rule_id)
            .path(path)
            .span(node_span(node))
            .severity(Severity::Error)
            .message(message)
            .note(hint)
            .build(),
    );
}

#[cfg(any(
    feature = "rust",
    feature = "shell",
    feature = "nix",
    feature = "swift"
))]
pub(super) fn switch_for(plan: &Plan, id: &str) -> RuleSwitch {
    if rule_enabled(&plan.disabled, id) { RuleSwitch::On } else { RuleSwitch::Off }
}

pub(super) fn pack_enabled(packs: &[String], names: &[&str]) -> bool {
    packs.iter().any(|pack| names.contains(&pack.as_str()))
}

pub(super) fn rule_enabled(disabled: &BTreeSet<String>, id: &str) -> bool {
    !disabled.contains(id)
}

fn resolve_rule_lang_id(
    lang_key: &str,
    plan: &Plan,
    registry: &DynamicGrammarRegistry,
) -> Option<LanguageId> {
    Language::parse_str(lang_key)
        .map(LanguageId::Builtin)
        .or_else(|| {
            let normalized = lang_key.trim().to_ascii_lowercase();
            (registry.get(&normalized).is_some() || plan.grammars.dynamic.contains_key(&normalized))
                .then_some(LanguageId::Dynamic(normalized))
        })
}

const fn is_code_language(lang: Language) -> bool {
    lang.is_code_language()
}

const fn is_code_language_id(lang: &LanguageId) -> bool {
    match lang {
        LanguageId::Builtin(builtin) => is_code_language(*builtin),
        LanguageId::Dynamic(_) => true,
    }
}

const fn builtin_namespace(lang: Language) -> Option<&'static str> {
    match lang {
        Language::Rust | Language::Toml => Some("rust"),
        Language::Luau => Some("luau"),
        Language::Bash => Some("shell"),
        Language::Nix => Some("nix"),
        Language::Swift => Some("swift"),
        Language::Yaml | Language::Go | Language::Python | Language::TypeScript | Language::Tsx => {
            None
        }
    }
}
