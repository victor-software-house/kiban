//! CLI flags for dynamic Tree-sitter grammars.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, ValueHint};
use kiban_core::plan::{AuditLevel, DynamicGrammarMode, GrammarsCliOverrides};

use crate::cli::usage_error;

/// Flags for dynamic Tree-sitter grammars.
#[derive(Debug, Clone, Default, Args)]
pub struct DynamicGrammarArgs {
    /// Local folder searched for dynamic Tree-sitter shared libraries.
    #[arg(long = "grammar-dir", value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub grammar_dirs: Vec<PathBuf>,
    /// Skip loading dynamic Tree-sitter shared libraries for this run.
    #[arg(long = "no-dynamic-grammars")]
    pub no_dynamic_grammars: bool,
    /// Set missing grammar severity (`ignore`, `warn`, or `error`).
    #[arg(long = "on-missing-grammar", value_name = "LEVEL")]
    pub on_missing_grammar: Option<String>,
}

impl DynamicGrammarArgs {
    /// Checks these CLI flags and builds [`GrammarsCliOverrides`].
    ///
    /// # Errors
    ///
    /// Fails if `--on-missing-grammar` is not `ignore`, `warn`, or `error`.
    pub fn resolve_override(&self) -> Result<GrammarsCliOverrides> {
        let on_missing = self
            .on_missing_grammar
            .as_deref()
            .map(|raw| AuditLevel::parse(raw).map_err(|err| usage_error(err.to_string())))
            .transpose()?;
        let mode = if self.no_dynamic_grammars {
            DynamicGrammarMode::Disabled
        } else {
            DynamicGrammarMode::Inherit
        };
        Ok(GrammarsCliOverrides {
            grammar_dirs: self.grammar_dirs.clone(),
            mode,
            on_missing,
        })
    }
}
