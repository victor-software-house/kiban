//! Access widening, sibling imports, re-exports, and Rust `mod` lines.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    str::Chars,
};

use kiban_core::plan::{ByteEdit, ExtractToFileConfig, ReexportPolicy, VisibilityPromotion};
use kiban_syntax::lang::Language;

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

/// Parsed Rust crate root and module segments for one `.rs` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RustModuleLoc {
    pub(crate) crate_prefix: String,
    pub(crate) segments: Vec<String>,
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

/// Parses a repo-relative Rust file path into crate root and module segments.
#[must_use]
pub(crate) fn parse_rust_module(rel_path: &str) -> RustModuleLoc {
    let norm = rel_path.replace('\\', "/");
    let (crate_prefix, inside_src) = norm.rfind("/src/").map_or_else(
        || {
            norm.strip_prefix("src/")
                .map_or((String::new(), norm.as_str()), |rest| (String::new(), rest))
        },
        |idx| {
            let prefix = norm.get(..=idx).unwrap_or("").to_owned();
            let rest = norm.get(idx + "/src/".len()..).unwrap_or("");
            (prefix, rest)
        },
    );

    let without_ext = inside_src.strip_suffix(".rs").unwrap_or(inside_src);
    let mut segments: Vec<String> = without_ext
        .split('/')
        .filter(|seg| !seg.is_empty())
        .map(str::to_owned)
        .collect();
    match segments.as_slice() {
        [single] if single == "lib" || single == "main" => segments.clear(),
        _ => {
            if segments.last().is_some_and(|last| last == "mod") {
                let _ = segments.pop();
            }
        }
    }
    RustModuleLoc {
        crate_prefix,
        segments,
    }
}

/// Computes the shortest Rust `use` module path from `from_file` to `to_file`.
#[must_use]
pub(crate) fn rust_use_prefix(from_file: &str, to_file: &str) -> String {
    let from = parse_rust_module(from_file);
    let to = parse_rust_module(to_file);
    if from.crate_prefix == to.crate_prefix {
        let is_child =
            to.segments.len() == from.segments.len() + 1 && to.segments.starts_with(&from.segments);
        let is_parent =
            from.segments.len() == to.segments.len() + 1 && from.segments.starts_with(&to.segments);
        let is_sibling = !from.segments.is_empty()
            && from.segments.len() == to.segments.len()
            && from.segments.get(..from.segments.len() - 1)
                == to.segments.get(..to.segments.len() - 1);
        match (is_child, is_parent, is_sibling, to.segments.last()) {
            (true, _, _, Some(leaf)) => return format!("self::{leaf}"),
            (_, true, _, _) => return "super".to_owned(),
            (_, _, true, Some(leaf)) => return format!("super::{leaf}"),
            _ => {}
        }
    }
    if to.segments.is_empty() {
        "crate".to_owned()
    } else {
        format!("crate::{}", to.segments.join("::"))
    }
}

/// Picks the smallest Rust access level (`pub(super)` for sibling or
/// parent/child files, `pub(crate)` across folders).
#[must_use]
pub(crate) fn rust_minimal_visibility(source_path: &str, target_path: &str) -> &'static str {
    let src = parse_rust_module(source_path);
    let tgt = parse_rust_module(target_path);
    if src.crate_prefix != tgt.crate_prefix {
        return "pub(crate)";
    }
    let same_parent = !src.segments.is_empty()
        && src.segments.len() == tgt.segments.len()
        && src.segments.get(..src.segments.len() - 1) == tgt.segments.get(..tgt.segments.len() - 1);
    let parent_child = (tgt.segments.len() == src.segments.len() + 1
        && tgt.segments.starts_with(&src.segments))
        || (src.segments.len() == tgt.segments.len() + 1
            && src.segments.starts_with(&tgt.segments));
    if same_parent || parent_child { "pub(super)" } else { "pub(crate)" }
}

/// Finds the Rust parent file that needs `mod <target>;` for a new `.rs` file.
#[must_use]
pub(crate) fn find_rust_parent_mod_file(
    target_path: &str,
    workspace_sources: &BTreeMap<String, String>,
) -> Option<(String, String)> {
    let loc = parse_rust_module(target_path);
    let mod_name = loc.segments.last()?.clone();
    let parent_segs = loc.segments.get(..loc.segments.len() - 1)?;

    let candidates: Vec<String> = if parent_segs.is_empty() {
        vec![
            format!("{}src/lib.rs", loc.crate_prefix),
            format!("{}src/main.rs", loc.crate_prefix),
        ]
    } else {
        let joined = parent_segs.join("/");
        vec![
            format!("{}src/{joined}.rs", loc.crate_prefix),
            format!("{}src/{joined}/mod.rs", loc.crate_prefix),
        ]
    };

    candidates
        .into_iter()
        .find(|cand| workspace_sources.contains_key(cand))
        .map(|parent| (parent, mod_name))
}

/// Returns `true` when `parent_source` already declares `mod <mod_name>;`.
#[must_use]
pub(crate) fn parent_has_mod_decl(parent_source: &str, mod_name: &str) -> bool {
    let needle = format!("mod {mod_name};");
    parent_source.lines().any(|raw| {
        let trimmed = raw.trim();
        !trimmed.starts_with("//")
            && (trimmed == needle || trimmed.ends_with(&format!(" {needle}")))
    })
}

/// Updates bracket, paren, and brace depth across one line of a Rust `#![...]`
/// inner attribute, skipping string literals, char literals, and `//` comments.
#[must_use]
pub(crate) fn advance_rust_attr_depth(line: &str, mut depth: usize) -> usize {
    let mut chars = line.chars();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if in_string {
            match (escaped, ch) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                (false, _) => {}
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '/' if chars.as_str().starts_with('/') => break,
            '\'' => skip_rust_char_literal(&mut chars),
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

fn skip_rust_char_literal(chars: &mut Chars<'_>) {
    let mut lookahead = chars.clone();
    match (lookahead.next(), lookahead.next(), lookahead.next()) {
        (Some('\\'), Some(_), Some('\'')) => {
            let _ = chars.next();
            let _ = chars.next();
            let _ = chars.next();
        }
        (Some(ch), Some('\''), _) if ch != '\'' => {
            let _ = chars.next();
            let _ = chars.next();
        }
        _ => {}
    }
}

/// Builds a [`ByteEdit`] that adds `mod_decl` to a Rust parent file
/// right after existing `mod` lines or top comments.
#[must_use]
pub(crate) fn rust_mod_insertion_edit(parent_source: &str, mod_decl: &str) -> ByteEdit {
    let mut last_mod_end: Option<usize> = None;
    let mut header_end = 0usize;
    let mut offset = 0usize;
    let mut in_leading_header = true;
    let mut attr_depth = 0usize;

    for raw_line in parent_source.split_inclusive('\n') {
        let trimmed = raw_line.trim();
        let line_end = offset + raw_line.len();
        match (attr_depth > 0, is_rust_mod_decl_line(trimmed)) {
            (true, _) => {
                attr_depth = advance_rust_attr_depth(trimmed, attr_depth);
                if attr_depth == 0 {
                    header_end = line_end;
                }
            }
            (false, true) => {
                last_mod_end = Some(line_end);
                in_leading_header = false;
            }
            (false, false) if in_leading_header && trimmed.starts_with("#![") => {
                attr_depth = advance_rust_attr_depth(trimmed, 0);
                if attr_depth == 0 {
                    header_end = line_end;
                }
            }
            (false, false) if in_leading_header && is_rust_header_comment_or_blank(trimmed) => {
                header_end = line_end;
            }
            (false, false) if !trimmed.is_empty() => {
                in_leading_header = false;
            }
            (false, false) => {}
        }
        offset = line_end;
    }

    let insert_at = last_mod_end.unwrap_or(header_end);
    let prefix = if insert_at > 0
        && parent_source
            .as_bytes()
            .get(insert_at - 1)
            .is_none_or(|&b| b != b'\n')
    {
        "\n"
    } else {
        ""
    };
    ByteEdit {
        start: insert_at,
        end: insert_at,
        replacement: format!("{prefix}{mod_decl}\n"),
    }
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

fn is_rust_child_of(child_path: &str, parent_path: &str) -> bool {
    let child = parse_rust_module(child_path);
    let parent = parse_rust_module(parent_path);
    child.crate_prefix == parent.crate_prefix
        && child.segments.len() == parent.segments.len() + 1
        && child.segments.starts_with(&parent.segments)
}

fn is_rust_header_comment_or_blank(trimmed: &str) -> bool {
    trimmed.is_empty()
        || trimmed.starts_with("//!")
        || (trimmed.starts_with("//") && !trimmed.starts_with("///"))
}

fn is_rust_mod_decl_line(trimmed: &str) -> bool {
    let rest = trimmed.strip_prefix("pub(").map_or_else(
        || {
            trimmed
                .strip_prefix("pub ")
                .map_or(trimmed, str::trim_start)
        },
        |after| {
            after
                .split_once(')')
                .map_or(trimmed, |(_, tail)| tail.trim_start())
        },
    );
    rest.starts_with("mod ") && rest.ends_with(';')
}

const fn insert_edit(offset: usize, replacement: String) -> ByteEdit {
    ByteEdit {
        start: offset,
        end: offset,
        replacement,
    }
}
