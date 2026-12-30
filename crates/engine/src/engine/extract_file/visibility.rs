//! Access widening, sibling imports, re-exports, and Rust `mod` lines.

mod rust_mod;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use kiban_core::plan::{ByteEdit, ExtractToFileConfig, ReexportPolicy, VisibilityPromotion};
use kiban_syntax::lang::Language;

use self::rust_mod::is_rust_child_of;
pub(crate) use self::rust_mod::{
    advance_rust_attr_depth, find_rust_parent_mod_file, parent_has_mod_decl, parse_rust_module,
    rust_minimal_visibility, rust_mod_insertion_edit, rust_use_prefix,
};
use super::{
    decls::{DeclVisibility, TopLevelDecl},
    imports::relative_ts_module_spec,
};

/// Whether the target file already exists in the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetFileState {
    NewFile,
    ExistingFile,
}

/// Planned cross-file wiring for source, target, and optional Rust parent.
#[derive(Debug, Clone, Default)]
pub(crate) struct CrossRefPlan {
    /// Extra import, re-export, or `mod` lines to add to the source file.
    pub(crate) source_additions: Vec<String>,
    /// Extra import lines to add to the target file.
    pub(crate) target_additions: Vec<String>,
    /// Access-widening edits for kept private items in the source file.
    pub(crate) kept_visibility_edits: Vec<ByteEdit>,
    /// Moved item names that need wider access in the target file.
    /// Maps each name to the prefix to put before its item keyword.
    pub(crate) moved_visibility_prefixes: BTreeMap<String, String>,
    /// Optional Rust parent file edit (`(parent_path, mod_decl)`).
    pub(crate) external_parent_mod: Option<(String, String)>,
    /// Names re-exported at the source file so callers keep building.
    pub(crate) reexported_names: BTreeSet<String>,
}

/// Plans access updates, sibling imports, re-exports, and Rust `mod` lines.
///
/// # Errors
///
/// Fails when a shared private item needs wider access while
/// `config.visibility_promotion` is `None`.
#[expect(
    clippy::too_many_arguments,
    reason = "internal planner combining AST items, usage sets, and workspace files"
)]
pub(crate) fn plan_cross_references(
    lang: Language,
    source_path: &str,
    target_path: &str,
    target_state: TargetFileState,
    moved_decls: &[&TopLevelDecl],
    kept_decls: &[&TopLevelDecl],
    used_by_moved: &BTreeSet<String>,
    used_by_kept: &BTreeSet<String>,
    workspace_sources: &BTreeMap<String, String>,
    config: &ExtractToFileConfig,
) -> Result<CrossRefPlan, String> {
    let mut plan = CrossRefPlan::default();
    let go_same_package =
        lang == Language::Go && Path::new(source_path).parent() == Path::new(target_path).parent();
    let mut go_widening_needed = false;

    // 1. Pick moved items that need source re-exports.
    for decl in moved_decls {
        if decl.is_inherent_impl {
            continue;
        }
        let should_reexport = match config.reexport_at_origin {
            ReexportPolicy::Never => false,
            ReexportPolicy::PublicOnly => decl.visibility == DeclVisibility::Public,
            ReexportPolicy::Always => true,
        };
        if !should_reexport {
            continue;
        }
        if !go_same_package && decl.visibility == DeclVisibility::Private {
            widen_moved_decl(lang, source_path, target_path, decl, config, &mut plan)?;
            go_widening_needed |= lang == Language::Go;
        }
        plan.reexported_names.insert(decl.name.clone());
    }

    // 2. Moved items used by kept code need wider access and a source import.
    let mut source_import_names: Vec<String> = Vec::new();
    for decl in moved_decls {
        if decl.is_inherent_impl || !used_by_kept.contains(&decl.name) || go_same_package {
            continue;
        }
        if decl.visibility == DeclVisibility::Private {
            widen_moved_decl(lang, source_path, target_path, decl, config, &mut plan)?;
            go_widening_needed |= lang == Language::Go;
        }
        let rust_reexport_brings_into_scope =
            lang == Language::Rust && plan.reexported_names.contains(&decl.name);
        if !rust_reexport_brings_into_scope {
            source_import_names.push(decl.name.clone());
        }
    }

    // 3. Kept items used by moved code need wider access and a target import.
    let mut target_import_names: Vec<String> = Vec::new();
    for decl in kept_decls {
        if decl.is_inherent_impl || !used_by_moved.contains(&decl.name) || go_same_package {
            continue;
        }
        if kept_decl_needs_widening(lang, decl, source_path, target_path) {
            if config.visibility_promotion == VisibilityPromotion::None {
                return Err(format!(
                    r#"moved code references private kept item `{}` in `{source_path}` while visibility_promotion is "none""#,
                    decl.name
                ));
            }
            go_widening_needed |= lang == Language::Go;
            if let Some(prefix) = visibility_prefix_for(lang, source_path, target_path) {
                plan.kept_visibility_edits
                    .push(insert_edit(decl.decl_start, prefix));
            }
        }
        target_import_names.push(decl.name.clone());
    }

    // 4. Build language-specific mod lines, imports, and re-exports.
    match lang {
        Language::Rust => emit_rust_wiring(
            source_path,
            target_path,
            target_state,
            moved_decls,
            &source_import_names,
            &target_import_names,
            workspace_sources,
            config,
            &mut plan,
        ),
        Language::TypeScript | Language::Tsx => emit_ts_wiring(
            source_path,
            target_path,
            &source_import_names,
            &target_import_names,
            &mut plan,
        ),
        Language::Go => {
            if !go_same_package
                && (!source_import_names.is_empty()
                    || !target_import_names.is_empty()
                    || go_widening_needed
                    || !plan.reexported_names.is_empty())
            {
                return Err(format!(
                    "cross-package Go extraction from `{source_path}` to `{target_path}` requiring cross-package imports, re-exports, or identifier export renaming is not supported"
                ));
            }
        }
        Language::Python
        | Language::Bash
        | Language::Nix
        | Language::Toml
        | Language::Yaml
        | Language::Luau
        | Language::Swift => {}
    }

    Ok(plan)
}

fn kept_decl_needs_widening(
    lang: Language,
    decl: &TopLevelDecl,
    source_path: &str,
    target_path: &str,
) -> bool {
    match lang {
        Language::Rust => {
            decl.visibility == DeclVisibility::Private
                && !is_rust_child_of(target_path, source_path)
        }
        Language::TypeScript | Language::Tsx | Language::Go => {
            decl.visibility == DeclVisibility::Private
        }
        Language::Python
        | Language::Bash
        | Language::Nix
        | Language::Toml
        | Language::Yaml
        | Language::Luau
        | Language::Swift => false,
    }
}

fn widen_moved_decl(
    lang: Language,
    source_path: &str,
    target_path: &str,
    decl: &TopLevelDecl,
    config: &ExtractToFileConfig,
    plan: &mut CrossRefPlan,
) -> Result<(), String> {
    if config.visibility_promotion == VisibilityPromotion::None {
        return Err(format!(
            r#"cannot widen private moved item `{}` while visibility_promotion is "none""#,
            decl.name
        ));
    }
    if let Some(prefix) = visibility_prefix_for(lang, source_path, target_path) {
        plan.moved_visibility_prefixes
            .insert(decl.name.clone(), prefix);
    }
    Ok(())
}

fn visibility_prefix_for(lang: Language, source_path: &str, target_path: &str) -> Option<String> {
    match lang {
        Language::Rust => Some(format!(
            "{} ",
            rust_minimal_visibility(source_path, target_path)
        )),
        Language::TypeScript | Language::Tsx => Some("export ".to_owned()),
        Language::Go
        | Language::Python
        | Language::Bash
        | Language::Nix
        | Language::Toml
        | Language::Yaml
        | Language::Luau
        | Language::Swift => None,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal Rust module/import/re-export emitter"
)]
fn emit_rust_wiring(
    source_path: &str,
    target_path: &str,
    target_state: TargetFileState,
    moved_decls: &[&TopLevelDecl],
    source_import_names: &[String],
    target_import_names: &[String],
    workspace_sources: &BTreeMap<String, String>,
    config: &ExtractToFileConfig,
    plan: &mut CrossRefPlan,
) {
    if target_state == TargetFileState::NewFile
        && let Some((parent_file, mod_name)) =
            find_rust_parent_mod_file(target_path, workspace_sources)
        && let Some(parent_src) = workspace_sources.get(&parent_file)
        && !parent_has_mod_decl(parent_src, &mod_name)
    {
        let has_public_moved = moved_decls
            .iter()
            .any(|decl| !decl.is_inherent_impl && decl.visibility == DeclVisibility::Public);
        let mod_decl = if has_public_moved && config.reexport_at_origin == ReexportPolicy::Never {
            format!("pub mod {mod_name};")
        } else {
            format!("mod {mod_name};")
        };
        if parent_file == source_path {
            plan.source_additions.push(mod_decl);
        } else {
            plan.external_parent_mod = Some((parent_file, mod_decl));
        }
    }

    let src_to_tgt = rust_use_prefix(source_path, target_path);
    if !source_import_names.is_empty() {
        plan.source_additions
            .push(format_rust_use_list("", &src_to_tgt, source_import_names));
    }

    if !plan.reexported_names.is_empty() {
        let mut pub_names = Vec::new();
        let mut restricted_names = Vec::new();
        for decl in moved_decls {
            if !plan.reexported_names.contains(&decl.name) {
                continue;
            }
            if decl.visibility == DeclVisibility::Public {
                pub_names.push(decl.name.clone());
            } else {
                restricted_names.push(decl.name.clone());
            }
        }
        if !pub_names.is_empty() {
            plan.source_additions
                .push(format_rust_use_list("pub ", &src_to_tgt, &pub_names));
        }
        if !restricted_names.is_empty() {
            let vis = format!("{} ", rust_minimal_visibility(source_path, target_path));
            plan.source_additions
                .push(format_rust_use_list(&vis, &src_to_tgt, &restricted_names));
        }
    }

    if !target_import_names.is_empty() {
        let tgt_to_src = rust_use_prefix(target_path, source_path);
        plan.target_additions
            .push(format_rust_use_list("", &tgt_to_src, target_import_names));
    }
}

fn emit_ts_wiring(
    source_path: &str,
    target_path: &str,
    source_import_names: &[String],
    target_import_names: &[String],
    plan: &mut CrossRefPlan,
) {
    let src_to_tgt = relative_ts_module_spec(source_path, target_path);
    let imported_set: BTreeSet<&str> = source_import_names.iter().map(String::as_str).collect();

    if !source_import_names.is_empty() {
        let joined = source_import_names.join(", ");
        plan.source_additions
            .push(format!(r#"import {{ {joined} }} from "{src_to_tgt}";"#));
    }

    if !plan.reexported_names.is_empty() {
        let local_reexports: Vec<&str> = plan
            .reexported_names
            .iter()
            .map(String::as_str)
            .filter(|name| imported_set.contains(name))
            .collect();
        let direct_reexports: Vec<&str> = plan
            .reexported_names
            .iter()
            .map(String::as_str)
            .filter(|name| !imported_set.contains(name))
            .collect();
        if !local_reexports.is_empty() {
            plan.source_additions
                .push(format!("export {{ {} }};", local_reexports.join(", ")));
        }
        if !direct_reexports.is_empty() {
            plan.source_additions.push(format!(
                r#"export {{ {} }} from "{src_to_tgt}";"#,
                direct_reexports.join(", ")
            ));
        }
    }

    if !target_import_names.is_empty() {
        let tgt_to_src = relative_ts_module_spec(target_path, source_path);
        let joined = target_import_names.join(", ");
        plan.target_additions
            .push(format!(r#"import {{ {joined} }} from "{tgt_to_src}";"#));
    }
}

fn format_rust_use_list(vis_prefix: &str, module_prefix: &str, names: &[String]) -> String {
    match names {
        [] => String::new(),
        [single] => format!("{vis_prefix}use {module_prefix}::{single};"),
        many => format!("{vis_prefix}use {module_prefix}::{{{}}};", many.join(", ")),
    }
}

const fn insert_edit(offset: usize, replacement: String) -> ByteEdit {
    ByteEdit {
        start: offset,
        end: offset,
        replacement,
    }
}
