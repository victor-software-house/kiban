//! Config resolution and tool filtering methods for [`Plan`].

use std::collections::BTreeSet;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{
    ArtifactsConfig, ArtifactsLayer, AutoImportOverride, CheckSpec, ComponentSpec,
    ExtractToFileConfig, GrammarsCliOverrides, GrammarsConfig, HistoryConfig, ImportsConfig,
    ImportsOverride, LspPolicyConfig, OrganizeImportsOverride, Plan, PlanFilter, SizeBudgetConfig,
    SizeBudgetOverride, TargetOs, TiebreakConfig,
};
use crate::{error::KibanError, pack::STRICT_PACKS};

impl Plan {
    /// Returns `true` when strict error mode is active via `repo { strict =
    /// true }` or `@std/strict-gates`.
    #[must_use]
    pub fn is_strict(&self) -> bool {
        self.repo.strict
            || self
                .packs
                .iter()
                .any(|pack| STRICT_PACKS.contains(&pack.as_str()))
    }

    /// Resolves LSP debounce and peer-guard settings from `configure "lsp"`.
    #[must_use]
    pub fn resolve_lsp_policy(&self) -> LspPolicyConfig {
        self.overrides
            .get("lsp")
            .map_or_else(LspPolicyConfig::default, deserialize_fields_best_effort)
    }

    /// Resolves 5-signal baseline tiebreak settings from `configure
    /// "baseline"`.
    #[must_use]
    pub fn resolve_tiebreak_config(&self) -> TiebreakConfig {
        self.overrides
            .get("baseline")
            .map_or_else(TiebreakConfig::default, deserialize_fields_best_effort)
    }

    /// Resolves git co-change and migration guard settings from `configure
    /// "history"`.
    ///
    /// # Errors
    ///
    /// Fails if the `history` table has unknown keys, bad types, or invalid
    /// bounds.
    pub fn resolve_history_config(&self) -> Result<HistoryConfig, KibanError> {
        HistoryConfig::from_plan(self)
    }

    /// Resolves `refactor.extract_to_file` settings from `configure` overrides.
    ///
    /// # Errors
    ///
    /// Fails if an override has unknown keys, bad types, or invalid values.
    pub fn resolve_extract_to_file_config(&self) -> Result<ExtractToFileConfig, KibanError> {
        let mut cfg = ExtractToFileConfig::default();
        if let Some(raw_refactor) = self.overrides.get("refactor")
            && let Some(nested) = raw_refactor
                .as_object()
                .and_then(|o| o.get("extract_to_file"))
        {
            cfg.apply_json_override(nested)?;
        }
        if let Some(raw_direct) = self
            .overrides
            .get("refactor.extract_to_file")
            .or_else(|| self.overrides.get("refactor/extract-to-file"))
        {
            cfg.apply_json_override(raw_direct)?;
        }
        Ok(cfg)
    }

    /// Resolves dynamic grammar settings from plan tables and CLI overrides.
    ///
    /// # Errors
    ///
    /// Fails if grammar settings have unknown keys, bad language IDs, or bad
    /// hashes.
    pub fn resolve_grammars_config(
        &self,
        cli: &GrammarsCliOverrides,
    ) -> Result<GrammarsConfig, KibanError> {
        GrammarsConfig::from_plan_with_cli(self, cli)
    }

    /// Resolves the active [`SizeBudgetConfig`] from plan overrides and
    /// defaults.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Parse`] if a `size-budget` override is
    /// malformed.
    pub fn resolve_size_budget(&self) -> Result<SizeBudgetConfig, KibanError> {
        let mut merged = SizeBudgetOverride::default();
        if let Some(val) = self
            .overrides
            .get("size-budget")
            .or_else(|| self.overrides.get("size_budget"))
        {
            let cfg: SizeBudgetOverride = serde_json::from_value(val.clone())
                .map_err(|err| KibanError::parse("size-budget override", err))?;
            merged.merge_from(&cfg);
        }
        if let Some(direct) = &self.size_budget {
            merged.merge_from(direct);
        }
        Ok(merged.resolve())
    }

    /// Resolves the active [`ArtifactsConfig`] from plan layers and checks
    /// caps.
    ///
    /// # Errors
    ///
    /// Fails if an `artifacts` override cannot parse or has invalid settings.
    pub fn resolve_artifacts(&self) -> Result<ArtifactsConfig, KibanError> {
        let mut merged = match self.overrides.get("artifacts") {
            Some(val) => ArtifactsLayer::from_json(val)?,
            None => ArtifactsLayer::default(),
        };
        merged.merge_from(&self.artifacts);
        merged.resolve()
    }

    /// Resolves the active [`ImportsConfig`] from overrides and defaults.
    ///
    /// # Errors
    ///
    /// Fails if an import override has unknown fields, bad types, or invalid
    /// bounds.
    pub fn resolve_imports_config(&self) -> Result<ImportsConfig, KibanError> {
        let mut merged = ImportsOverride::default();
        if let Some(val) = self.overrides.get("imports") {
            let parsed = ImportsOverride::from_flat_organize_json(val)?;
            merged.merge_from(&parsed);
        }
        if let Some(val) = self.overrides.get("imports.organize") {
            let organize: OrganizeImportsOverride = serde_json::from_value(val.clone())
                .map_err(|err| KibanError::parse("imports.organize override", err))?;
            merged.merge_from(&ImportsOverride {
                organize: Some(organize),
                auto_import: None,
            });
        }
        if let Some(val) = self.overrides.get("imports.auto_import") {
            let auto_import: AutoImportOverride = serde_json::from_value(val.clone())
                .map_err(|err| KibanError::parse("imports.auto_import override", err))?;
            merged.merge_from(&ImportsOverride {
                organize: None,
                auto_import: Some(auto_import),
            });
        }
        if let Some(val) = self.overrides.get("organize_imports") {
            let parsed = ImportsOverride::from_flat_organize_json(val)?;
            merged.merge_from(&parsed);
        }
        if let Some(direct) = &self.imports {
            merged.merge_from(direct);
        }
        merged.resolve()
    }

    /// Layers CLI and env organize-imports flags on top of this plan.
    pub fn apply_organize_imports_cli_override(&mut self, cli: OrganizeImportsOverride) {
        if cli == OrganizeImportsOverride::default() {
            return;
        }
        let next = ImportsOverride {
            organize: Some(cli),
            auto_import: None,
        };
        self.imports
            .get_or_insert_with(ImportsOverride::default)
            .merge_from(&next);
    }

    /// Returns active callback checks for `host_os` excluding disabled IDs.
    pub fn active_callback_checks(
        &self,
        host_os: Option<TargetOs>,
    ) -> impl Iterator<Item = &CheckSpec> {
        self.checks
            .iter()
            .filter(|check| check.has_run && !self.disabled.contains(&check.id))
            .filter(move |check| match (check.os, host_os) {
                (Some(check_os), Some(current)) => check_os == current,
                (None, _) | (_, None) => true,
            })
    }

    /// Resolves the sorted list of external `mise` tools needed by active
    /// checks.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::UnknownReference`] if `filter` names a missing
    /// profile, component, or overlay.
    pub fn required_tools(&self, filter: &PlanFilter) -> Result<Vec<String>, KibanError> {
        let mut disabled = self.disabled.clone();
        let overlay = filter
            .overlay
            .as_deref()
            .map(|name| {
                self.overlays
                    .get(name)
                    .ok_or_else(|| KibanError::unknown_reference("overlay", name))
            })
            .transpose()?;
        if let Some(ov) = overlay {
            disabled.extend(ov.disable.iter().cloned());
        }

        let component = filter
            .component
            .as_deref()
            .map(|name| {
                self.components
                    .iter()
                    .find(|c| c.name == name)
                    .ok_or_else(|| KibanError::unknown_reference("component", name))
            })
            .transpose()?;

        let mut selected: Option<BTreeSet<&str>> = match &filter.profile {
            Some(name) => {
                let profile = self
                    .profiles
                    .get(name)
                    .ok_or_else(|| KibanError::unknown_reference("profile", name.as_str()))?;
                if let (Some(profile_os), Some(host_os)) = (profile.os, filter.host_os)
                    && profile_os != host_os
                {
                    return Ok(Vec::new());
                }
                if profile.run.iter().any(|entry| entry == "all") {
                    None
                } else {
                    Some(profile.run.iter().map(String::as_str).collect())
                }
            }
            None => None,
        };

        if let Some(ov) = overlay {
            if ov.run.iter().any(|entry| entry == "all") {
                selected = None;
            } else if let Some(set) = &mut selected {
                set.extend(ov.run.iter().map(String::as_str));
            }
        }

        let mut needed = BTreeSet::new();
        for check in &self.checks {
            if disabled.contains(&check.id) {
                continue;
            }
            if let (Some(check_os), Some(host_os)) = (check.os, filter.host_os)
                && check_os != host_os
            {
                continue;
            }
            if !matches_component(&check.globs, &check.defined_in, component) {
                continue;
            }
            if let Some(set) = &selected
                && !set.contains(check.id.as_str())
            {
                continue;
            }
            needed.extend(check.tools.iter().cloned());
        }

        for adapter in &self.tools {
            if disabled.contains(&adapter.id) {
                continue;
            }
            if !matches_component(&adapter.globs, &adapter.defined_in, component) {
                continue;
            }
            if let Some(set) = &selected
                && !set.contains(adapter.id.as_str())
                && !set.contains("lint")
            {
                continue;
            }
            needed.insert(adapter.bin.clone());
        }

        Ok(needed.into_iter().collect())
    }
}

fn matches_component(
    globs: &[String],
    defined_in: &str,
    component: Option<&ComponentSpec>,
) -> bool {
    component.is_none_or(|comp| {
        let prefix = comp.path.trim_start_matches("./").trim_matches('/');
        let defined = defined_in.trim_start_matches("./");
        prefix.is_empty()
            || prefix == "."
            || globs.is_empty()
            || path_under_prefix(defined, prefix)
            || globs.iter().any(|glob| {
                let normalized = glob.trim_start_matches("./");
                normalized.starts_with("**")
                    || normalized.starts_with('*')
                    || path_under_prefix(normalized, prefix)
            })
    })
}

fn path_under_prefix(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn deserialize_fields_best_effort<T>(val: &Value) -> T
where
    T: Default + Serialize + DeserializeOwned,
{
    serde_json::from_value::<T>(val.clone()).unwrap_or_else(|_| {
        let (Some(map), Ok(mut base)) = (val.as_object(), serde_json::to_value(T::default()))
        else {
            return T::default();
        };
        for (key, field_val) in map {
            let mut candidate = base.clone();
            if let Some(obj) = candidate.as_object_mut() {
                obj.insert(key.clone(), field_val.clone());
            }
            if serde_json::from_value::<T>(candidate.clone()).is_ok() {
                base = candidate;
            }
        }
        serde_json::from_value(base).unwrap_or_default()
    })
}
