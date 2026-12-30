//! Shared CLI flags for offline `index.scip`, lookup table, and compiler
//! JSON artifact ingestion.

use clap::{Args, ValueHint};
use kiban_core::{
    error::KibanError,
    plan::{ArtifactsCliOverrides, AuditLevel, CompilerJsonSpec},
};

/// Shared flags for offline `index.scip`, lookup table, and compiler JSON
/// files.
#[derive(Debug, Clone, Default, Args)]
pub struct ArtifactArgs {
    /// Offline `index.scip` path or glob (repeatable).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub scip: Vec<String>,
    /// Offline lookup table path or glob for symbols and subtypes (repeatable).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub lookup_table: Vec<String>,
    /// Offline compiler JSON log `<format>:<path>` (`cargo`, `tsc`, `go`,
    /// `pyright`, `ruff`, or `swiftc`; repeatable).
    #[arg(long, value_name = "FORMAT:PATH")]
    pub compiler_json: Vec<String>,
    /// Override stale-artifact policy (`ignore`, `warn`, or `error`).
    #[arg(long, value_name = "LEVEL")]
    pub on_stale_artifact: Option<String>,
    /// Override missing-artifact policy (`ignore`, `warn`, or `error`).
    #[arg(long, value_name = "LEVEL")]
    pub on_missing_artifact: Option<String>,
}

impl ArtifactArgs {
    /// Returns `true` when no artifact CLI flags were provided.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.scip.is_empty()
            && self.lookup_table.is_empty()
            && self.compiler_json.is_empty()
            && self.on_stale_artifact.is_none()
            && self.on_missing_artifact.is_none()
    }

    /// Parses repeatable `--compiler-json` specs and stale/missing audit
    /// levels into [`ArtifactsCliOverrides`].
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when any `--compiler-json`,
    /// `--on-stale-artifact`, or `--on-missing-artifact` value is invalid.
    pub fn into_overrides(self) -> Result<ArtifactsCliOverrides, KibanError> {
        let mut compiler_json = Vec::with_capacity(self.compiler_json.len());
        for raw in &self.compiler_json {
            compiler_json.push(CompilerJsonSpec::parse_cli_arg(raw)?);
        }
        let on_stale = self
            .on_stale_artifact
            .as_deref()
            .map(AuditLevel::parse)
            .transpose()?;
        let on_missing = self
            .on_missing_artifact
            .as_deref()
            .map(AuditLevel::parse)
            .transpose()?;
        Ok(ArtifactsCliOverrides::builder()
            .scip(self.scip)
            .lookup_tables(self.lookup_table)
            .compiler_json(compiler_json)
            .maybe_on_stale(on_stale)
            .maybe_on_missing(on_missing)
            .build())
    }
}
