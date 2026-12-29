//! Two fix plans for an unused param: local `_` prefix and cross-caller drop.

use std::{collections::BTreeMap, path::PathBuf};

use kiban_core::{
    error::KibanError,
    plan::{ByteEdit, EditPlan, FileEditPlan},
};
use serde::{Deserialize, Serialize};

/// One caller argument span that can be dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerArgSite {
    /// Repo-relative caller file path.
    pub path: String,
    /// Full source text of the caller file.
    pub source: String,
    /// Byte span covering the arg and comma.
    pub byte_start: usize,
    /// Exclusive end byte offset.
    pub byte_end: usize,
}

/// Two [`EditPlan`] fixes for an unused param.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DualParamFixes {
    /// Safe default plan adding a `_` prefix.
    pub underscore_prefix: EditPlan,
    /// Opt-in plan dropping the param and caller args.
    pub remove_across_callers: Option<EditPlan>,
}

/// Builds both a local `_` prefix [`EditPlan`] and a cross-caller drop plan.
///
/// # Errors
///
/// Returns [`KibanError`] when any edit byte range is out of bounds.
pub fn build_unused_param_fixes(
    fn_name: &str,
    param_name: &str,
    decl_path: &str,
    decl_source: &str,
    name_byte_range: (usize, usize),
    full_param_byte_range: (usize, usize),
    caller_sites: &[CallerArgSite],
) -> Result<DualParamFixes, KibanError> {
    let prefix_plan = FileEditPlan::new(
        PathBuf::from(decl_path),
        decl_source,
        vec![ByteEdit {
            start: name_byte_range.0,
            end: name_byte_range.1,
            replacement: format!("_{param_name}"),
        }],
    )?;
    let underscore_prefix = EditPlan {
        id: format!("reachability/underscore/{fn_name}/{param_name}"),
        summary: format!("prefix unused parameter `{param_name}` with `_` in `{fn_name}`"),
        confidence: 0.98,
        files: vec![prefix_plan],
        evidence: None,
    };

    let mut edits_by_file: BTreeMap<String, (String, Vec<ByteEdit>)> = BTreeMap::new();
    edits_by_file.insert(
        decl_path.to_owned(),
        (
            decl_source.to_owned(),
            vec![delete_bytes(
                full_param_byte_range.0,
                full_param_byte_range.1,
            )],
        ),
    );
    for site in caller_sites {
        let entry = edits_by_file
            .entry(site.path.clone())
            .or_insert_with(|| (site.source.clone(), Vec::new()));
        entry.1.push(delete_bytes(site.byte_start, site.byte_end));
    }

    let mut file_plans = Vec::with_capacity(edits_by_file.len());
    for (path, (original, edits)) in edits_by_file {
        file_plans.push(FileEditPlan::new(PathBuf::from(path), &original, edits)?);
    }
    let remove_across_callers = Some(EditPlan {
        id: format!("reachability/remove-param/{fn_name}/{param_name}"),
        summary: format!(
            "remove unused parameter `{param_name}` from `{fn_name}` and {} call site(s)",
            caller_sites.len()
        ),
        confidence: 0.90,
        files: file_plans,
        evidence: None,
    });

    Ok(DualParamFixes {
        underscore_prefix,
        remove_across_callers,
    })
}

const fn delete_bytes(start: usize, end: usize) -> ByteEdit {
    ByteEdit {
        start,
        end,
        replacement: String::new(),
    }
}
