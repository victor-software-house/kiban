//! Static Tree-sitter grammars and language detection.

use std::{fmt, path::Path};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tree_sitter::Language as TsLanguage;

/// Source language backed by a compiled-in Tree-sitter C grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// Rust (`*.rs`).
    Rust,
    /// POSIX shell and Bash (`*.sh`, `*.bash`, or shell shebang).
    Bash,
    /// Nix (`*.nix`).
    Nix,
    /// TOML (`*.toml`).
    Toml,
    /// YAML (`*.yml`, `*.yaml`).
    Yaml,
    /// Luau (`*.luau`).
    Luau,
    /// Swift (`*.swift`).
    Swift,
    /// Go (`*.go`).
    Go,
    /// TypeScript (`*.ts`, `*.mts`, `*.cts`).
    TypeScript,
    /// TypeScript XML syntax (`*.tsx`).
    Tsx,
}

impl Language {
    /// All built-in languages supported by `kiban`.
    pub const ALL: [Self; 10] = [
        Self::Rust,
        Self::Bash,
        Self::Nix,
        Self::Toml,
        Self::Yaml,
        Self::Luau,
        Self::Swift,
        Self::Go,
        Self::TypeScript,
        Self::Tsx,
    ];

    /// Looks up a language from a rule's `lang = "..."` key.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        match key.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Some(Self::Rust),
            "bash" | "sh" | "shell" => Some(Self::Bash),
            "nix" => Some(Self::Nix),
            "toml" => Some(Self::Toml),
            "yaml" | "yml" => Some(Self::Yaml),
            "luau" => Some(Self::Luau),
            "swift" => Some(Self::Swift),
            "go" | "golang" => Some(Self::Go),
            "typescript" | "ts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            _ => None,
        }
    }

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
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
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
        matches!(effective, "sh" | "bash" | "dash" | "ash").then_some(Self::Bash)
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
            Self::TypeScript | Self::Tsx => cfg!(feature = "typescript"),
        }
    }

    /// Returns the static Tree-sitter grammar for this language when its
    /// Cargo feature is enabled, or `None` when omitted from a minimal build.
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
            feature = "typescript",
        ),
        expect(
            clippy::unnecessary_wraps,
            reason = "returns None for languages whose Cargo grammar feature is disabled"
        )
    )]
    #[must_use]
    pub fn try_grammar(self) -> Option<TsLanguage> {
        match self {
            #[cfg(feature = "rust")]
            Self::Rust => Some(TsLanguage::from(tree_sitter_rust::LANGUAGE)),
            #[cfg(not(feature = "rust"))]
            Self::Rust => None,
            #[cfg(feature = "bash")]
            Self::Bash => Some(TsLanguage::from(tree_sitter_bash::LANGUAGE)),
            #[cfg(not(feature = "bash"))]
            Self::Bash => None,
            #[cfg(feature = "nix")]
            Self::Nix => Some(TsLanguage::from(tree_sitter_nix::LANGUAGE)),
            #[cfg(not(feature = "nix"))]
            Self::Nix => None,
            #[cfg(feature = "toml")]
            Self::Toml => Some(TsLanguage::from(tree_sitter_toml_ng::LANGUAGE)),
            #[cfg(not(feature = "toml"))]
            Self::Toml => None,
            #[cfg(feature = "yaml")]
            Self::Yaml => Some(TsLanguage::from(tree_sitter_yaml::LANGUAGE)),
            #[cfg(not(feature = "yaml"))]
            Self::Yaml => None,
            #[cfg(feature = "luau")]
            Self::Luau => Some(TsLanguage::from(tree_sitter_luau::LANGUAGE)),
            #[cfg(not(feature = "luau"))]
            Self::Luau => None,
            #[cfg(feature = "swift")]
            Self::Swift => Some(TsLanguage::from(tree_sitter_swift::LANGUAGE)),
            #[cfg(not(feature = "swift"))]
            Self::Swift => None,
            #[cfg(feature = "go")]
            Self::Go => Some(TsLanguage::from(tree_sitter_go::LANGUAGE)),
            #[cfg(not(feature = "go"))]
            Self::Go => None,
            #[cfg(feature = "typescript")]
            Self::TypeScript => Some(TsLanguage::from(
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            )),
            #[cfg(not(feature = "typescript"))]
            Self::TypeScript => None,
            #[cfg(feature = "typescript")]
            Self::Tsx => Some(TsLanguage::from(tree_sitter_typescript::LANGUAGE_TSX)),
            #[cfg(not(feature = "typescript"))]
            Self::Tsx => None,
        }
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
            Self::TypeScript => TsLanguage::from(tree_sitter_typescript::LANGUAGE_TYPESCRIPT),
            Self::Tsx => TsLanguage::from(tree_sitter_typescript::LANGUAGE_TSX),
        }
    }

    /// Returns the short canonical key for diagnostics and rule routing.
    #[must_use]
    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Bash => "bash",
            Self::Nix => "nix",
            Self::Toml => "toml",
            Self::Yaml => "yaml",
            Self::Luau => "luau",
            Self::Swift => "swift",
            Self::Go => "go",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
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
        Language::from_key(key).map_or_else(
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
            Self::Builtin(lang) => lang.as_key(),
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
