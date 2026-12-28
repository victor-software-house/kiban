//! Style-preserving import organization CLI arguments.

use clap::Args;
use kiban_core::{
    error::KibanError,
    plan::{ImportGroupStrategy, ImportSortMode, OrganizeImportsOverride},
};

/// Shared flags controlling style-preserving import sorting.
#[derive(Debug, Clone, Default, Args)]
pub struct OrganizeImportsArgs {
    /// Organize imports using style-preserving grouping and sort detection.
    #[arg(long)]
    pub organize_imports: bool,
    /// Import grouping strategy (`preserve_blank_lines` or `rules`).
    #[arg(long, value_name = "STRATEGY")]
    pub import_groups: Option<String>,
    /// Import sort mode (`auto`, `lex_sensitive`, `lex_insensitive`, `natural`,
    /// `path_depth`, or `none`).
    #[arg(long, value_name = "MODE")]
    pub import_sort: Option<String>,
}

impl OrganizeImportsArgs {
    /// Parses CLI and environment import flags into a typed override.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] when `--import-groups` or
    /// `--import-sort` has an unknown value.
    pub fn to_cli_override(&self) -> Result<OrganizeImportsOverride, KibanError> {
        let group_strategy = self
            .import_groups
            .as_deref()
            .map(ImportGroupStrategy::parse)
            .transpose()?;
        let sort_mode = self
            .import_sort
            .as_deref()
            .map(ImportSortMode::parse)
            .transpose()?;
        let enabled = (self.organize_imports || group_strategy.is_some() || sort_mode.is_some())
            .then_some(true);
        Ok(OrganizeImportsOverride {
            enabled,
            group_strategy,
            sort_mode,
            ..OrganizeImportsOverride::default()
        })
    }
}
