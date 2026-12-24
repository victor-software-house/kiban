//! Native rules run over parsed Tree-sitter syntax trees.

mod comments;
pub(crate) mod dispatch;
mod luau;
mod nix;
mod rust;
mod shell;

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, SanityConfig, Severity};
use kiban_syntax::Tree;
use kiban_syntax::lang::Language;
use serde_json::Value;

pub use self::comments::COMMENTS_NO_HISTORY_RULE;
use self::comments::CommentHistoryRules;
use self::dispatch::{
    DeclarativeRulePayload, RuleEnum, apply_sanity_breakers, collect_tree_node_ids,
    evaluate_rules_bucketed,
};
pub use self::dispatch::{DirOverrideCache, DirOverrideRule, SANITY_BREAKER_RULE};
use self::luau::LuauRules;
use self::nix::NixRules;
pub use self::rust::RUST_CARGO_COMMENTS_RULE;
use self::rust::{CargoCommentRules, RustRules};
use self::shell::ShellRules;
use crate::checks::Selector;
use crate::files::compile_glob_set;

/// Active native rules compiled from a [`Plan`].
#[derive(Debug)]
pub struct CompiledRules {
    rust: RustRules,
    cargo_comments: CargoCommentRules,
    comments: CommentHistoryRules,
    luau: LuauRules,
    shell: ShellRules,
    nix: NixRules,
    custom_by_lang: BTreeMap<Language, Vec<RuleEnum>>,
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
        let rust = RustRules::from_plan(plan)?;
        let cargo_comments = CargoCommentRules::from_plan(plan)?;
        let comments = CommentHistoryRules::from_plan(plan)?;
        let luau = LuauRules::from_plan(plan);
        let shell = ShellRules::from_plan(plan);
        let nix = NixRules::from_plan(plan);
        let mut custom_by_lang: BTreeMap<Language, Vec<RuleEnum>> = BTreeMap::new();
        let mut rule_allows: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for (rule_id, cfg) in &plan.overrides {
            if let Some(arr) = cfg.get("allow").and_then(Value::as_array) {
                let entries: Vec<String> = arr
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect();
                if !entries.is_empty() {
                    rule_allows.insert(rule_id.clone(), entries);
                }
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
            let mut allow = spec.allow.clone();
            if let Some(extra) = rule_allows.get(&spec.id) {
                allow.extend(extra.iter().cloned());
            }
            let grammar = lang.grammar();
            let raw_id = grammar.id_for_node_kind(selector, true);
            let selector_kind_id = (raw_id != 0).then_some(raw_id);
            custom_by_lang
                .entry(lang)
                .or_default()
                .push(RuleEnum::from_payload(DeclarativeRulePayload {
                    id: spec.id.clone(),
                    files,
                    selector: selector.clone(),
                    selector_kind_id,
                    pattern: spec.pattern.clone(),
                    allow,
                    severity: spec.severity,
                    message,
                }));
        }

        Ok(Self {
            rust,
            cargo_comments,
            comments,
            luau,
            shell,
            nix,
            custom_by_lang,
            rule_allows,
            sanity: plan.sanity,
        })
    }

    /// Returns true when at least one rule targets `lang`.
    #[must_use]
    pub fn has_rules_for(&self, lang: Language) -> bool {
        (self.comments.is_active() && is_code_language(lang))
            || self.has_builtin_for(lang)
            || self
                .custom_by_lang
                .get(&lang)
                .is_some_and(|list| !list.is_empty())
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
        if self.custom_by_lang.get(&lang).is_some_and(|list| {
            list.iter().any(|rule| {
                selectors
                    .iter()
                    .any(|sel| sel.matches_id(&rule.as_declarative().id))
            })
        }) {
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
        let mut out = self.evaluate_builtins(lang, path, tree, source);
        if let Some(lang_rules) = self.custom_by_lang.get(&lang)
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
        let mut out = self.evaluate_builtins(lang, path, tree, source);
        let mut timings = BTreeMap::new();
        if let Some(lang_rules) = self.custom_by_lang.get(&lang)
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

    fn evaluate_builtins(
        &self,
        lang: Language,
        path: &str,
        tree: &Tree,
        source: &[u8],
    ) -> Vec<Diagnostic> {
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
                let Some(tokens) = self.rule_allows.get(&diag.rule_id) else {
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
