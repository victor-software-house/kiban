//! TypeScript and Go import split emitters for `extract-to-file`.

use std::{collections::BTreeSet, fmt::Write as _};

use super::{
    GoImportAlias, GoImportSpec, ImportSplitPlan, ParsedImportStmt, TsBinding, TsImportMode,
    UsageBucket, adjust_ts_specifier, classify_name, go_import_dedup_key,
};

struct TsDefaultSplit<'a> {
    moved_only: Option<&'a str>,
    for_target: Option<&'a str>,
    remaining: Option<&'a str>,
}

fn classify_ts_default<'a>(
    default_binding: Option<&'a str>,
    used_by_moved: &BTreeSet<String>,
    used_by_kept: &BTreeSet<String>,
) -> TsDefaultSplit<'a> {
    let Some(name) = default_binding else {
        return TsDefaultSplit {
            moved_only: None,
            for_target: None,
            remaining: None,
        };
    };
    match classify_name(name, used_by_moved, used_by_kept) {
        UsageBucket::MovedOnly => TsDefaultSplit {
            moved_only: Some(name),
            for_target: Some(name),
            remaining: None,
        },
        UsageBucket::Shared => TsDefaultSplit {
            moved_only: None,
            for_target: Some(name),
            remaining: Some(name),
        },
        UsageBucket::KeptOnly => TsDefaultSplit {
            moved_only: None,
            for_target: None,
            remaining: Some(name),
        },
    }
}

fn format_ts_import(
    mode: TsImportMode,
    default_name: Option<&str>,
    bindings: &[&TsBinding],
    specifier: &str,
) -> Option<String> {
    let type_kw = match mode {
        TsImportMode::TypeOnly => "type ",
        TsImportMode::Runtime => "",
    };
    let joined = bindings
        .iter()
        .map(|b| b.raw.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    match (default_name, bindings.is_empty()) {
        (None, true) => None,
        (Some(def), true) => Some(format!(r#"import {type_kw}{def} from "{specifier}";"#)),
        (None, false) => Some(format!(
            r#"import {type_kw}{{ {joined} }} from "{specifier}";"#
        )),
        (Some(def), false) => Some(format!(
            r#"import {type_kw}{def}, {{ {joined} }} from "{specifier}";"#
        )),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal TypeScript named and mixed import splitter receiving pre-parsed bindings"
)]
pub(super) fn handle_ts_named(
    stmt: &ParsedImportStmt,
    mode: TsImportMode,
    default_binding: Option<&str>,
    specifier: &str,
    bindings: &[TsBinding],
    source_path: &str,
    target_path: &str,
    used_by_moved: &BTreeSet<String>,
    used_by_kept: &BTreeSet<String>,
    emitted_target_keys: &mut BTreeSet<String>,
    plan: &mut ImportSplitPlan,
) {
    let def_split = classify_ts_default(default_binding, used_by_moved, used_by_kept);
    let mut moved_only = Vec::new();
    let mut for_target = Vec::new();
    let mut remaining = Vec::new();

    for binding in bindings {
        match classify_name(&binding.local_name, used_by_moved, used_by_kept) {
            UsageBucket::MovedOnly => {
                moved_only.push(binding);
                for_target.push(binding);
            }
            UsageBucket::Shared => {
                for_target.push(binding);
                remaining.push(binding);
            }
            UsageBucket::KeptOnly => {
                remaining.push(binding);
            }
        }
    }

    let adjusted_spec = adjust_ts_specifier(source_path, target_path, specifier);
    let target_default = def_split
        .for_target
        .filter(|name| emitted_target_keys.insert(format!("ts:{adjusted_spec}:{name}")));
    let target_bindings: Vec<&TsBinding> = for_target
        .into_iter()
        .filter(|b| emitted_target_keys.insert(format!("ts:{adjusted_spec}:{}", b.local_name)))
        .collect();
    if let Some(rendered) = format_ts_import(mode, target_default, &target_bindings, &adjusted_spec)
    {
        plan.target_imports.push(rendered.clone());
        plan.summary.adds.push(rendered);
    }

    if def_split.moved_only.is_none() && moved_only.is_empty() {
        plan.summary.retained.push(stmt.raw_line.clone());
        return;
    }

    if let Some(rebuilt) = format_ts_import(mode, def_split.remaining, &remaining, specifier) {
        plan.source_edits
            .push(stmt.replace_edit(format!("{rebuilt}\n")));
        if let Some(deleted) = format_ts_import(mode, def_split.moved_only, &moved_only, specifier)
        {
            plan.summary.deletes.push(deleted);
        }
        plan.summary.retained.push(rebuilt);
    } else {
        plan.source_edits.push(stmt.delete_edit());
        plan.summary.deletes.push(stmt.raw_line.clone());
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal TypeScript default/namespace import classifier"
)]
pub(super) fn handle_ts_single(
    stmt: &ParsedImportStmt,
    local_name: Option<&str>,
    specifier: &str,
    source_path: &str,
    target_path: &str,
    used_by_moved: &BTreeSet<String>,
    used_by_kept: &BTreeSet<String>,
    emitted_target_keys: &mut BTreeSet<String>,
    plan: &mut ImportSplitPlan,
) {
    let Some(name) = local_name else {
        plan.summary.retained.push(stmt.raw_line.clone());
        return;
    };
    let bucket = classify_name(name, used_by_moved, used_by_kept);
    let adjusted_spec = adjust_ts_specifier(source_path, target_path, specifier);
    let target_line = if adjusted_spec == specifier {
        stmt.raw_line.clone()
    } else {
        stmt.raw_line
            .replace(
                &format!(r#""{specifier}""#),
                &format!(r#""{adjusted_spec}""#),
            )
            .replace(&format!("'{specifier}'"), &format!(r#""{adjusted_spec}""#))
    };

    match bucket {
        UsageBucket::MovedOnly => {
            if emitted_target_keys.insert(format!("ts:{adjusted_spec}:{name}")) {
                plan.target_imports.push(target_line.clone());
                plan.summary.adds.push(target_line);
            }
            plan.source_edits.push(stmt.delete_edit());
            plan.summary.deletes.push(stmt.raw_line.clone());
        }
        UsageBucket::Shared => {
            if emitted_target_keys.insert(format!("ts:{adjusted_spec}:{name}")) {
                plan.target_imports.push(target_line.clone());
                plan.summary.adds.push(target_line);
            }
            plan.summary.retained.push(stmt.raw_line.clone());
        }
        UsageBucket::KeptOnly => {
            plan.summary.retained.push(stmt.raw_line.clone());
        }
    }
}

pub(super) fn handle_go_import(
    stmt: &ParsedImportStmt,
    specs: &[GoImportSpec],
    used_by_moved: &BTreeSet<String>,
    used_by_kept: &BTreeSet<String>,
    emitted_target_keys: &mut BTreeSet<String>,
    plan: &mut ImportSplitPlan,
) {
    let mut moved_only = Vec::new();
    let mut for_target = Vec::new();
    let mut remaining = Vec::new();

    for spec in specs {
        let bucket = match spec.alias {
            GoImportAlias::Dot => UsageBucket::Shared,
            GoImportAlias::Blank => UsageBucket::KeptOnly,
            GoImportAlias::Named => classify_name(&spec.local_name, used_by_moved, used_by_kept),
        };
        match bucket {
            UsageBucket::MovedOnly => {
                moved_only.push(spec);
                for_target.push(spec);
            }
            UsageBucket::Shared => {
                for_target.push(spec);
                remaining.push(spec);
            }
            UsageBucket::KeptOnly => {
                remaining.push(spec);
            }
        }
    }

    for spec in &for_target {
        let key = go_import_dedup_key(spec);
        if emitted_target_keys.insert(key) {
            plan.target_imports.push(spec.raw_spec.clone());
            plan.summary.adds.push(format!("import {}", spec.raw_spec));
        }
    }

    if moved_only.is_empty() {
        plan.summary.retained.push(stmt.raw_line.clone());
        return;
    }

    if remaining.is_empty() {
        plan.source_edits.push(stmt.delete_edit());
        for spec in &moved_only {
            plan.summary
                .deletes
                .push(format!("import {}", spec.raw_spec));
        }
    } else {
        let rebuilt = render_go_import_block(
            &remaining
                .iter()
                .map(|s| s.raw_spec.clone())
                .collect::<Vec<_>>(),
        );
        plan.source_edits
            .push(stmt.replace_edit(format!("{rebuilt}\n")));
        for spec in &moved_only {
            plan.summary
                .deletes
                .push(format!("import {}", spec.raw_spec));
        }
        plan.summary.retained.push(rebuilt);
    }
}

/// Formats Go import paths as one line or an `import ( ... )` block.
#[must_use]
pub(crate) fn render_go_import_block(specs: &[String]) -> String {
    match specs {
        [] => String::new(),
        [single] => format!("import {single}"),
        many => {
            let mut out = String::from("import (");
            for spec in many {
                out.push('\n');
                let _ = write!(out, "\t{spec}");
            }
            out.push('\n');
            out.push(')');
            out
        }
    }
}
