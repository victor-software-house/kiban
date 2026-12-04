//! Per-language Tree-sitter node profiles for clone detection.

use kiban_syntax::lang::Language;

/// Static Tree-sitter node kinds for one code language.
#[derive(Debug, Clone, Copy)]
pub struct LanguageProfile {
    /// Comment node kinds stripped before hashing.
    pub comments: &'static [&'static str],
    /// Boilerplate subtrees skipped from clone extraction.
    pub skipped_subtrees: &'static [&'static str],
    /// Local identifier node kinds alpha-renamed inside a fragment.
    pub identifiers: &'static [&'static str],
    /// Literal node kinds normalized inside a fragment.
    pub literals: &'static [&'static str],
    /// Block or list node kinds whose statements use sliding windows.
    pub statement_containers: &'static [&'static str],
    /// Standalone structural nodes hashed as whole subtrees.
    pub candidate_subtrees: &'static [&'static str],
}

impl LanguageProfile {
    /// True when `kind` is a comment node.
    #[must_use]
    pub fn is_comment(&self, kind: &str) -> bool {
        self.comments.contains(&kind)
    }

    /// True when `kind` is skipped boilerplate such as an import.
    #[must_use]
    pub fn is_skipped_subtree(&self, kind: &str) -> bool {
        self.skipped_subtrees.contains(&kind)
    }

    /// True when `kind` is a local identifier subject to alpha-renaming.
    #[must_use]
    pub fn is_identifier(&self, kind: &str) -> bool {
        self.identifiers.contains(&kind)
    }

    /// True when `kind` is a literal subject to normalization.
    #[must_use]
    pub fn is_literal(&self, kind: &str) -> bool {
        self.literals.contains(&kind)
    }

    /// True when `kind` contains a sequence of statements for rolling windows.
    #[must_use]
    pub fn is_statement_container(&self, kind: &str) -> bool {
        self.statement_containers.contains(&kind)
    }

    /// True when `kind` is hashed directly as a standalone subtree.
    #[must_use]
    pub fn is_candidate_subtree(&self, kind: &str) -> bool {
        self.candidate_subtrees.contains(&kind)
    }
}

const RUST_PROFILE: LanguageProfile = LanguageProfile {
    comments: &["line_comment", "block_comment"],
    skipped_subtrees: &[
        "use_declaration",
        "extern_crate_declaration",
        "attribute_item",
        "inner_attribute_item",
    ],
    identifiers: &["identifier", "shorthand_field_identifier"],
    literals: &[
        "string_literal",
        "raw_string_literal",
        "char_literal",
        "integer_literal",
        "float_literal",
        "boolean_literal",
    ],
    statement_containers: &["block", "source_file", "declaration_list", "match_block"],
    candidate_subtrees: &[
        "function_item",
        "impl_item",
        "block",
        "match_arm",
        "if_expression",
        "match_expression",
        "for_expression",
        "while_expression",
        "loop_expression",
        "closure_expression",
    ],
};

const TYPESCRIPT_PROFILE: LanguageProfile = LanguageProfile {
    comments: &["comment"],
    skipped_subtrees: &["import_statement", "export_statement"],
    identifiers: &[
        "identifier",
        "shorthand_property_identifier",
        "shorthand_property_identifier_pattern",
    ],
    literals: &[
        "string",
        "template_string",
        "number",
        "true",
        "false",
        "null",
        "regex",
    ],
    statement_containers: &["statement_block", "program", "switch_body", "class_body"],
    candidate_subtrees: &[
        "function_declaration",
        "method_definition",
        "arrow_function",
        "function_expression",
        "statement_block",
        "if_statement",
        "switch_case",
        "for_statement",
        "for_in_statement",
        "while_statement",
        "try_statement",
    ],
};

const GO_PROFILE: LanguageProfile = LanguageProfile {
    comments: &["comment"],
    skipped_subtrees: &["package_clause", "import_declaration"],
    identifiers: &["identifier"],
    literals: &[
        "interpreted_string_literal",
        "raw_string_literal",
        "rune_literal",
        "int_literal",
        "float_literal",
        "imaginary_literal",
        "true",
        "false",
        "nil",
    ],
    statement_containers: &["block", "source_file", "statement_list"],
    candidate_subtrees: &[
        "function_declaration",
        "method_declaration",
        "func_literal",
        "block",
        "if_statement",
        "for_statement",
        "expression_case",
        "type_case",
        "communication_case",
    ],
};

const SWIFT_PROFILE: LanguageProfile = LanguageProfile {
    comments: &["comment", "multiline_comment"],
    skipped_subtrees: &["import_declaration"],
    identifiers: &["simple_identifier"],
    literals: &[
        "line_string_literal",
        "multi_line_string_literal",
        "integer_literal",
        "hex_literal",
        "oct_literal",
        "bin_literal",
        "real_literal",
        "boolean_literal",
        "nil",
    ],
    statement_containers: &["statements", "function_body", "source_file", "class_body"],
    candidate_subtrees: &[
        "function_declaration",
        "init_declaration",
        "lambda_literal",
        "function_body",
        "if_statement",
        "guard_statement",
        "for_statement",
        "while_statement",
        "switch_entry",
        "do_statement",
    ],
};

const BASH_PROFILE: LanguageProfile = LanguageProfile {
    comments: &["comment"],
    skipped_subtrees: &[],
    identifiers: &["variable_name"],
    literals: &["string", "raw_string", "number"],
    statement_containers: &[
        "program",
        "compound_statement",
        "do_group",
        "elif_clause",
        "else_clause",
    ],
    candidate_subtrees: &[
        "function_definition",
        "compound_statement",
        "if_statement",
        "case_item",
        "for_statement",
        "while_statement",
    ],
};

const NIX_PROFILE: LanguageProfile = LanguageProfile {
    comments: &["comment"],
    skipped_subtrees: &[],
    identifiers: &["identifier", "variable_expression"],
    literals: &[
        "string_expression",
        "indented_string_expression",
        "integer_expression",
        "float_expression",
        "path_expression",
        "uri_expression",
    ],
    statement_containers: &[
        "binding_set",
        "attrset_expression",
        "rec_attrset_expression",
        "let_expression",
    ],
    candidate_subtrees: &[
        "function_expression",
        "let_expression",
        "attrset_expression",
        "rec_attrset_expression",
        "if_expression",
        "binding",
    ],
};

const LUAU_PROFILE: LanguageProfile = LanguageProfile {
    comments: &["comment"],
    skipped_subtrees: &[],
    identifiers: &["identifier"],
    literals: &["string", "number", "true", "false", "nil"],
    statement_containers: &["block", "chunk"],
    candidate_subtrees: &[
        "function_declaration",
        "local_function_declaration",
        "function_expression",
        "block",
        "if_statement",
        "for_statement",
        "while_statement",
        "repeat_statement",
    ],
};

/// Returns the duplicate-detection profile for `lang`, or `None` for data
/// formats (`toml`, `yaml`).
#[must_use]
pub const fn profile_for(lang: Language) -> Option<&'static LanguageProfile> {
    match lang {
        Language::Rust => Some(&RUST_PROFILE),
        Language::TypeScript | Language::Tsx => Some(&TYPESCRIPT_PROFILE),
        Language::Go => Some(&GO_PROFILE),
        Language::Swift => Some(&SWIFT_PROFILE),
        Language::Bash => Some(&BASH_PROFILE),
        Language::Nix => Some(&NIX_PROFILE),
        Language::Luau => Some(&LUAU_PROFILE),
        Language::Toml | Language::Yaml => None,
    }
}
