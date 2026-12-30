//! Static Tree-sitter grammars and language detection.

#[cfg(any(
    feature = "rust",
    feature = "bash",
    feature = "nix",
    feature = "toml",
    feature = "yaml",
    feature = "luau",
    feature = "swift",
    feature = "go",
    feature = "python",
    feature = "typescript",
))]
use std::sync::OnceLock;
use std::{fmt, path::Path};

use bok::EnumStr;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tree_sitter::Language as TsLanguage;

#[cfg(any(
    feature = "rust",
    feature = "bash",
    feature = "nix",
    feature = "toml",
    feature = "yaml",
    feature = "luau",
    feature = "swift",
    feature = "go",
    feature = "python",
    feature = "typescript",
))]
macro_rules! cached_grammar {
    ($lang_fn:expr) => {{
        static GRAMMAR: OnceLock<TsLanguage> = OnceLock::new();
        Some(GRAMMAR.get_or_init(|| TsLanguage::from($lang_fn)))
    }};
}

/// Source language backed by a compiled-in Tree-sitter C grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, EnumStr)]
#[bok(rename_all = "lowercase", case_insensitive, copy, serde)]
pub enum Language {
    /// Rust (`*.rs`).
    #[bok(alias = "rs")]
    Rust,
    /// POSIX shell and Bash (`*.sh`, `*.bash`, or shell shebang).
    #[bok(alias = "sh", alias = "shell")]
    Bash,
    /// Nix (`*.nix`).
    Nix,
    /// TOML (`*.toml`).
    Toml,
    /// YAML (`*.yml`, `*.yaml`).
    #[bok(alias = "yml")]
    Yaml,
    /// Luau (`*.luau`).
    Luau,
    /// Swift (`*.swift`).
    Swift,
    /// Go (`*.go`).
    #[bok(alias = "golang")]
    Go,
    /// Python (`*.py`, `*.pyi`, or Python shebang).
    #[bok(alias = "py", alias = "pyi")]
    Python,
    /// TypeScript and JavaScript (`*.ts`, `*.mts`, `*.cts`, `*.js`, `*.mjs`,
    /// `*.cjs`).
    #[bok(alias = "ts", alias = "js", alias = "javascript")]
    TypeScript,
    /// TypeScript and JavaScript XML syntax (`*.tsx`, `*.jsx`).
    #[bok(alias = "jsx")]
    Tsx,
}

impl Language {
    /// All built-in languages supported by `kiban`.
    pub const ALL: [Self; 11] = [
        Self::Rust,
        Self::Bash,
        Self::Nix,
        Self::Toml,
        Self::Yaml,
        Self::Luau,
        Self::Swift,
        Self::Go,
        Self::Python,
        Self::TypeScript,
        Self::Tsx,
    ];

    /// Detects a language from a file extension or leading shebang line.
    #[must_use]
    pub fn detect(path: &Path, source: &[u8]) -> Option<Self> {
        Self::from_path(path).or_else(|| Self::from_shebang(source))
    }

    /// Detects a language from a file path extension.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        match ext.to_ascii_lowercase().as_str() {
            "rs" => Some(Self::Rust),
            "sh" | "bash" => Some(Self::Bash),
            "nix" => Some(Self::Nix),
            "toml" => Some(Self::Toml),
            "yml" | "yaml" => Some(Self::Yaml),
            "luau" => Some(Self::Luau),
            "swift" => Some(Self::Swift),
            "go" => Some(Self::Go),
            "py" | "pyi" => Some(Self::Python),
            "ts" | "mts" | "cts" | "js" | "mjs" | "cjs" => Some(Self::TypeScript),
            "tsx" | "jsx" => Some(Self::Tsx),
            _ => None,
        }
    }

    /// Detects shell scripts from a `#!` shebang when no extension matches.
    #[must_use]
    pub fn from_shebang(source: &[u8]) -> Option<Self> {
        let first_end = source
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(source.len());
        let first = str::from_utf8(source.get(..first_end)?).ok()?.trim();
        let rest = first.strip_prefix("#!")?.trim();
        let mut parts = rest.split_whitespace();
        let cmd = parts.next()?;
        let bin = Path::new(cmd).file_name()?.to_str()?;
        let effective = if bin == "env" { parts.find(|arg| !arg.starts_with('-'))? } else { bin };
        if matches!(effective, "sh" | "bash" | "dash" | "ash") {
            Some(Self::Bash)
        } else if effective == "python"
            || effective == "python3"
            || effective
                .strip_prefix("python3.")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        {
            Some(Self::Python)
        } else {
            None
        }
    }

    /// Returns `true` for programming/scripting languages and `false` for data
    /// formats (`toml`, `yaml`).
    #[must_use]
    pub const fn is_code_language(self) -> bool {
        !matches!(self, Self::Toml | Self::Yaml)
    }

    /// Returns `true` when this language's Tree-sitter grammar was compiled in
    /// via Cargo features.
    #[must_use]
    pub const fn is_grammar_enabled(self) -> bool {
        match self {
            Self::Rust => cfg!(feature = "rust"),
            Self::Bash => cfg!(feature = "bash"),
            Self::Nix => cfg!(feature = "nix"),
            Self::Toml => cfg!(feature = "toml"),
            Self::Yaml => cfg!(feature = "yaml"),
            Self::Luau => cfg!(feature = "luau"),
            Self::Swift => cfg!(feature = "swift"),
            Self::Go => cfg!(feature = "go"),
            Self::Python => cfg!(feature = "python"),
            Self::TypeScript | Self::Tsx => cfg!(feature = "typescript"),
        }
    }

    /// Returns a cached `'static` reference to the Tree-sitter grammar for this
    /// language when its Cargo feature is enabled, or `None` when omitted from
    /// a minimal build.
    #[cfg_attr(
        all(
            feature = "rust",
            feature = "bash",
            feature = "nix",
            feature = "toml",
            feature = "yaml",
            feature = "luau",
            feature = "swift",
            feature = "go",
            feature = "python",
            feature = "typescript",
        ),
        expect(
            clippy::unnecessary_wraps,
            reason = "returns None for languages whose Cargo grammar feature is disabled"
        )
    )]
    #[must_use]
    pub fn static_grammar(self) -> Option<&'static TsLanguage> {
        match self {
            #[cfg(feature = "rust")]
            Self::Rust => cached_grammar!(tree_sitter_rust::LANGUAGE),
            #[cfg(not(feature = "rust"))]
            Self::Rust => None,
            #[cfg(feature = "bash")]
            Self::Bash => cached_grammar!(tree_sitter_bash::LANGUAGE),
            #[cfg(not(feature = "bash"))]
            Self::Bash => None,
            #[cfg(feature = "nix")]
            Self::Nix => cached_grammar!(tree_sitter_nix::LANGUAGE),
            #[cfg(not(feature = "nix"))]
            Self::Nix => None,
            #[cfg(feature = "toml")]
            Self::Toml => cached_grammar!(tree_sitter_toml_ng::LANGUAGE),
            #[cfg(not(feature = "toml"))]
            Self::Toml => None,
            #[cfg(feature = "yaml")]
            Self::Yaml => cached_grammar!(tree_sitter_yaml::LANGUAGE),
            #[cfg(not(feature = "yaml"))]
            Self::Yaml => None,
            #[cfg(feature = "luau")]
            Self::Luau => cached_grammar!(tree_sitter_luau::LANGUAGE),
            #[cfg(not(feature = "luau"))]
            Self::Luau => None,
            #[cfg(feature = "swift")]
            Self::Swift => cached_grammar!(tree_sitter_swift::LANGUAGE),
            #[cfg(not(feature = "swift"))]
            Self::Swift => None,
            #[cfg(feature = "go")]
            Self::Go => cached_grammar!(tree_sitter_go::LANGUAGE),
            #[cfg(not(feature = "go"))]
            Self::Go => None,
            #[cfg(feature = "python")]
            Self::Python => cached_grammar!(tree_sitter_python::LANGUAGE),
            #[cfg(not(feature = "python"))]
            Self::Python => None,
            #[cfg(feature = "typescript")]
            Self::TypeScript => cached_grammar!(tree_sitter_typescript::LANGUAGE_TYPESCRIPT),
            #[cfg(not(feature = "typescript"))]
            Self::TypeScript => None,
            #[cfg(feature = "typescript")]
            Self::Tsx => cached_grammar!(tree_sitter_typescript::LANGUAGE_TSX),
            #[cfg(not(feature = "typescript"))]
            Self::Tsx => None,
        }
    }

    /// Returns the static Tree-sitter grammar for this language when its
    /// Cargo feature is enabled, or `None` when omitted from a minimal build.
    #[must_use]
    pub fn try_grammar(self) -> Option<TsLanguage> {
        self.static_grammar().cloned()
    }

    /// Resolves a Tree-sitter `kind_id` to its static grammar node name
    /// without allocating.
    #[must_use]
    pub fn node_kind_name(self, kind_id: u16) -> Option<&'static str> {
        self.static_grammar()?.node_kind_for_id(kind_id)
    }

    /// Returns the static Tree-sitter grammar for this language when all
    /// grammars are compiled in (`full` feature).
    #[cfg(all(
        feature = "rust",
        feature = "bash",
        feature = "nix",
        feature = "toml",
        feature = "yaml",
        feature = "luau",
        feature = "swift",
        feature = "go",
        feature = "python",
        feature = "typescript",
    ))]
    #[cfg_attr(docsrs, doc(cfg(feature = "full")))]
    #[must_use]
    pub fn grammar(self) -> TsLanguage {
        match self {
            Self::Rust => TsLanguage::from(tree_sitter_rust::LANGUAGE),
            Self::Bash => TsLanguage::from(tree_sitter_bash::LANGUAGE),
            Self::Nix => TsLanguage::from(tree_sitter_nix::LANGUAGE),
            Self::Toml => TsLanguage::from(tree_sitter_toml_ng::LANGUAGE),
            Self::Yaml => TsLanguage::from(tree_sitter_yaml::LANGUAGE),
            Self::Luau => TsLanguage::from(tree_sitter_luau::LANGUAGE),
            Self::Swift => TsLanguage::from(tree_sitter_swift::LANGUAGE),
            Self::Go => TsLanguage::from(tree_sitter_go::LANGUAGE),
            Self::Python => TsLanguage::from(tree_sitter_python::LANGUAGE),
            Self::TypeScript => TsLanguage::from(tree_sitter_typescript::LANGUAGE_TYPESCRIPT),
            Self::Tsx => TsLanguage::from(tree_sitter_typescript::LANGUAGE_TSX),
        }
    }

    /// Returns the default Tree-sitter statement-container node names for this
    /// language across all built-in grammars.
    #[must_use]
    pub const fn default_statement_containers(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &[
                "block",
                "match_block",
                "declaration_list",
                "source_file",
                "token_tree",
            ],
            Self::TypeScript | Self::Tsx => &[
                "statement_block",
                "switch_body",
                "program",
                "module_body",
                "class_body",
            ],
            Self::Go => &[
                "block",
                "statement_list",
                "expression_case",
                "default_case",
                "communication_case",
                "source_file",
            ],
            Self::Swift => &[
                "statements",
                "function_body",
                "code_block",
                "switch_entry",
                "source_file",
            ],
            Self::Nix => &[
                "let_expression",
                "binding_set",
                "attrset_expression",
                "rec_attrset_expression",
            ],
            Self::Bash => &[
                "compound_statement",
                "do_group",
                "case_item",
                "elif_clause",
                "else_clause",
                "program",
            ],
            Self::Luau => &["block", "chunk"],
            Self::Python => &["block", "module"],
            Self::Toml => &["document", "table", "table_array_element"],
            Self::Yaml => &["block_mapping", "block_sequence", "stream"],
        }
    }
}

/// Identifier for either a statically linked built-in [`Language`] or a
/// dynamically loaded language declared in `.kiban/init.luau`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LanguageId {
    /// One of the statically linked built-in languages.
    Builtin(Language),
    /// Canonical lowercase key for a dynamically loaded Tree-sitter grammar.
    Dynamic(String),
}

impl LanguageId {
    /// Resolves `key` into a built-in [`Language`] when recognized, or a
    /// normalized lowercase [`Self::Dynamic`] identifier otherwise.
    #[must_use]
    pub fn from_key_or_dynamic(key: &str) -> Self {
        Language::parse_str(key).map_or_else(
            || Self::Dynamic(key.trim().to_ascii_lowercase()),
            Self::Builtin,
        )
    }

    /// Returns the built-in [`Language`] when this ID refers to one.
    #[must_use]
    pub const fn as_builtin(&self) -> Option<Language> {
        match self {
            Self::Builtin(lang) => Some(*lang),
            Self::Dynamic(_) => None,
        }
    }

    /// Returns the canonical lowercase key for diagnostics, caches, and rules.
    #[must_use]
    pub fn as_key(&self) -> &str {
        match self {
            Self::Builtin(lang) => lang.as_str(),
            Self::Dynamic(name) => name.as_str(),
        }
    }

    /// Returns the static Tree-sitter grammar when this ID is a compiled-in
    /// built-in language, or `None` for dynamic or disabled languages.
    #[must_use]
    pub fn try_grammar(&self) -> Option<TsLanguage> {
        self.as_builtin().and_then(Language::try_grammar)
    }

    /// Returns built-in default statement containers, or an empty slice for
    /// dynamic languages (whose containers come from `.kiban/init.luau`).
    #[must_use]
    pub const fn default_statement_containers(&self) -> &'static [&'static str] {
        match self {
            Self::Builtin(lang) => lang.default_statement_containers(),
            Self::Dynamic(_) => &[],
        }
    }
}

impl From<Language> for LanguageId {
    fn from(lang: Language) -> Self {
        Self::Builtin(lang)
    }
}

impl PartialEq<Language> for LanguageId {
    fn eq(&self, other: &Language) -> bool {
        matches!(self, Self::Builtin(lang) if lang == other)
    }
}

impl PartialEq<LanguageId> for Language {
    fn eq(&self, other: &LanguageId) -> bool {
        matches!(other, LanguageId::Builtin(lang) if lang == self)
    }
}

impl fmt::Display for LanguageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_key())
    }
}

impl Serialize for LanguageId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_key())
    }
}

impl<'de> Deserialize<'de> for LanguageId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::from_key_or_dynamic(&raw))
    }
}

#[cfg(test)]
mod tests;
