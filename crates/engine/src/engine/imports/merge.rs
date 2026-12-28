//! Groups imports, keeps walls, merges duplicates, and writes clean output.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    mem,
};

use globset::Glob;
use kiban_core::plan::{
    ImportComparator, ImportGroupRule, ImportGroupStrategy, OrganizeImportsConfig,
};

use super::{
    extract::{
        ImportBindings, ImportEntry, ImportGroup, ImportOrigin, ImportRegion, TsSpecifier,
        TsStatementSyntax,
    },
    sort::{SortDetectionReport, compare_paths, resolve_file_comparator},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FenceMode {
    Barrier,
    Free,
}

struct TsRenderSpec<'a> {
    syntax: TsStatementSyntax,
    default_binding: Option<&'a str>,
    namespace_binding: Option<&'a str>,
    named: &'a [TsSpecifier],
    module_path: &'a str,
}

/// Sorts all groups in `region` and returns the new text and score report.
#[must_use]
pub(super) fn organize_region(
    region: &ImportRegion,
    config: &OrganizeImportsConfig,
    used_identifiers: Option<&BTreeSet<String>>,
) -> (String, Option<SortDetectionReport>) {
    let grouped = match config.group_strategy {
        ImportGroupStrategy::PreserveBlankLines => region.groups.clone(),
        ImportGroupStrategy::Rules => regroup_by_rules(&region.groups, config),
    };
    let fence_mode = if config.side_effect_boundary { FenceMode::Barrier } else { FenceMode::Free };

    let raw_segments: Vec<Vec<&str>> = grouped
        .iter()
        .flat_map(|group| {
            split_fence_slices(&group.entries, fence_mode)
                .into_iter()
                .filter_map(|slice| match slice {
                    FenceSlice::Sortable(entries) if entries.len() >= 2 => {
                        Some(entries.iter().map(|it| it.module_path.as_str()).collect())
                    }
                    FenceSlice::Sortable(_) | FenceSlice::Fence(_) => None,
                })
        })
        .collect();

    let detection = resolve_file_comparator(&raw_segments, config);
    let comparator = detection.as_ref().map(|rep| rep.chosen);
    let spec_cmp = comparator.unwrap_or(config.default_sort_mode);

    let mut rendered_groups: Vec<String> = Vec::with_capacity(grouped.len());
    for group in grouped {
        let mut next_entries: Vec<ImportEntry> = Vec::with_capacity(group.entries.len());
        for slice in split_fence_slices(&group.entries, fence_mode) {
            match slice {
                FenceSlice::Fence(entry) => next_entries.push(entry.clone()),
                FenceSlice::Sortable(entries) => {
                    let mut processed: Vec<ImportEntry> = entries.into_iter().cloned().collect();
                    if config.remove_unused
                        && let Some(used) = used_identifiers
                    {
                        processed = prune_unused_entries(processed, used, spec_cmp);
                    }
                    if config.merge_duplicates {
                        processed = merge_duplicates_in_segment(processed, comparator, spec_cmp);
                    }
                    if let Some(active_cmp) = comparator {
                        processed.sort_by(|a, b| compare_entries(a, b, active_cmp));
                    }
                    next_entries.extend(processed);
                }
            }
        }

        if next_entries.is_empty() && group.banner_comments.is_empty() {
            continue;
        }
        let mut block = String::new();
        if !group.banner_comments.is_empty() {
            for banner in &group.banner_comments {
                block.push_str(&region.indent);
                block.push_str(banner);
                block.push_str(region.line_ending);
            }
            block.push_str(region.line_ending);
        }
        for (idx, entry) in next_entries.iter().enumerate() {
            if idx > 0 {
                block.push_str(region.line_ending);
            }
            block.push_str(&entry.render(&region.indent, region.line_ending));
        }
        rendered_groups.push(block);
    }

    let separator = format!("{}{}", region.line_ending, region.line_ending);
    (rendered_groups.join(&separator), detection)
}

enum FenceSlice<'a> {
    Sortable(Vec<&'a ImportEntry>),
    Fence(&'a ImportEntry),
}

fn split_fence_slices<'a>(
    entries: &'a [ImportEntry],
    fence_mode: FenceMode,
) -> Vec<FenceSlice<'a>> {
    if fence_mode == FenceMode::Free {
        return vec![FenceSlice::Sortable(entries.iter().collect())];
    }
    let mut slices = Vec::new();
    let mut current: Vec<&'a ImportEntry> = Vec::new();
    for entry in entries {
        if entry.is_side_effect {
            if !current.is_empty() {
                slices.push(FenceSlice::Sortable(mem::take(&mut current)));
            }
            slices.push(FenceSlice::Fence(entry));
        } else {
            current.push(entry);
        }
    }
    if !current.is_empty() {
        slices.push(FenceSlice::Sortable(current));
    }
    slices
}

fn regroup_by_rules(groups: &[ImportGroup], config: &OrganizeImportsConfig) -> Vec<ImportGroup> {
    let mut flat: Vec<ImportEntry> = Vec::new();
    let mut preserved_banners: Vec<String> = Vec::new();
    for group in groups {
        preserved_banners.extend(group.banner_comments.iter().cloned());
        flat.extend(group.entries.iter().cloned());
    }

    let mut out_groups: Vec<ImportGroup> = Vec::new();
    let mut section_entries: Vec<ImportEntry> = Vec::new();

    for entry in flat {
        if config.side_effect_boundary && entry.is_side_effect {
            flush_rules_section(&mut section_entries, &config.groups, &mut out_groups);
            out_groups.push(ImportGroup {
                banner_comments: Vec::new(),
                entries: vec![entry],
            });
        } else {
            section_entries.push(entry);
        }
    }
    flush_rules_section(&mut section_entries, &config.groups, &mut out_groups);

    if !preserved_banners.is_empty()
        && let Some(first) = out_groups.first_mut()
    {
        first.banner_comments = preserved_banners;
    }
    out_groups
}

fn flush_rules_section(
    entries: &mut Vec<ImportEntry>,
    rules: &[ImportGroupRule],
    out_groups: &mut Vec<ImportGroup>,
) {
    if entries.is_empty() {
        return;
    }
    let mut buckets: BTreeMap<usize, Vec<ImportEntry>> = BTreeMap::new();
    let tail_bucket = rules.len();
    for entry in entries.drain(..) {
        let idx = rules
            .iter()
            .position(|rule| rule_matches_entry(rule, &entry))
            .unwrap_or(tail_bucket);
        buckets.entry(idx).or_default().push(entry);
    }
    for (_, bucket_entries) in buckets {
        out_groups.push(ImportGroup {
            banner_comments: Vec::new(),
            entries: bucket_entries,
        });
    }
}

fn rule_matches_entry(rule: &ImportGroupRule, entry: &ImportEntry) -> bool {
    rule.matchers()
        .iter()
        .any(|matcher| match matcher.as_str() {
            "stdlib" => entry.origin == ImportOrigin::Stdlib,
            "external" => entry.origin == ImportOrigin::External,
            "workspace" => entry.origin == ImportOrigin::Workspace,
            "relative" => entry.origin == ImportOrigin::Relative,
            pattern => Glob::new(pattern)
                .is_ok_and(|glob| glob.compile_matcher().is_match(&entry.module_path)),
        })
}

fn compare_entries(a: &ImportEntry, b: &ImportEntry, comparator: ImportComparator) -> Ordering {
    compare_paths(&a.module_path, &b.module_path, comparator)
        .then_with(|| a.statement_text.cmp(&b.statement_text))
}

fn merge_duplicates_in_segment(
    entries: Vec<ImportEntry>,
    comparator: Option<ImportComparator>,
    spec_cmp: ImportComparator,
) -> Vec<ImportEntry> {
    let mut merged: Vec<ImportEntry> = Vec::with_capacity(entries.len());
    for entry in entries {
        if let Some(existing) = merged
            .iter_mut()
            .find(|target| can_merge_entries(target, &entry))
        {
            merge_into_existing(existing, entry, spec_cmp);
        } else {
            let next = match comparator {
                Some(active_cmp) => normalize_single_entry(entry, active_cmp),
                None => entry,
            };
            merged.push(next);
        }
    }
    merged
}

fn can_merge_entries(target: &ImportEntry, incoming: &ImportEntry) -> bool {
    if target.is_side_effect || incoming.is_side_effect {
        return false;
    }
    match (&target.bindings, &incoming.bindings) {
        (
            ImportBindings::TypeScript {
                syntax: t_syn,
                default_binding: t_def,
                namespace_binding: t_ns,
                named: _,
            },
            ImportBindings::TypeScript {
                syntax: i_syn,
                default_binding: i_def,
                namespace_binding: i_ns,
                named: _,
            },
        ) => {
            target.module_path == incoming.module_path
                && t_syn.type_only == i_syn.type_only
                && compatible_opt_binding(t_def.as_deref(), i_def.as_deref())
                && t_ns.is_none()
                && i_ns.is_none()
        }
        (
            ImportBindings::RustUse {
                visibility: t_vis,
                prefix: t_prefix,
                members: _,
                mergeable: true,
            },
            ImportBindings::RustUse {
                visibility: i_vis,
                prefix: i_prefix,
                members: _,
                mergeable: true,
            },
        ) => t_vis == i_vis && t_prefix == i_prefix,
        (ImportBindings::Opaque { bound_names: _ }, ImportBindings::Opaque { bound_names: _ }) => {
            target.statement_text == incoming.statement_text
        }
        (
            ImportBindings::TypeScript {
                syntax: _,
                default_binding: _,
                namespace_binding: _,
                named: _,
            }
            | ImportBindings::RustUse {
                visibility: _,
                prefix: _,
                members: _,
                mergeable: _,
            }
            | ImportBindings::Opaque { bound_names: _ },
            ImportBindings::TypeScript {
                syntax: _,
                default_binding: _,
                namespace_binding: _,
                named: _,
            }
            | ImportBindings::RustUse {
                visibility: _,
                prefix: _,
                members: _,
                mergeable: _,
            }
            | ImportBindings::Opaque { bound_names: _ },
        ) => false,
    }
}

fn compatible_opt_binding(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x == y,
        (Some(_) | None, None) | (None, Some(_)) => true,
    }
}

fn merge_into_existing(
    target: &mut ImportEntry,
    incoming: ImportEntry,
    spec_cmp: ImportComparator,
) {
    for line in incoming.span.leading_trivia {
        if !target.span.leading_trivia.contains(&line) {
            target.span.leading_trivia.push(line);
        }
    }
    if target.span.trailing_comment.is_none() {
        target.span.trailing_comment = incoming.span.trailing_comment;
    }

    match (&mut target.bindings, incoming.bindings) {
        (
            ImportBindings::TypeScript {
                syntax,
                default_binding,
                namespace_binding,
                named,
            },
            ImportBindings::TypeScript {
                syntax: _,
                default_binding: inc_def,
                namespace_binding: _,
                named: inc_named,
            },
        ) => {
            if default_binding.is_none() {
                *default_binding = inc_def;
            }
            for spec in inc_named {
                if !named.contains(&spec) {
                    named.push(spec);
                }
            }
            sort_ts_specifiers(named, spec_cmp);
            target.statement_text = render_ts_statement(&TsRenderSpec {
                syntax: *syntax,
                default_binding: default_binding.as_deref(),
                namespace_binding: namespace_binding.as_deref(),
                named,
                module_path: &target.module_path,
            });
        }
        (
            ImportBindings::RustUse {
                visibility,
                prefix,
                members,
                mergeable: _,
            },
            ImportBindings::RustUse {
                visibility: _,
                prefix: _,
                members: inc_members,
                mergeable: _,
            },
        ) => {
            for member in inc_members {
                if !members.contains(&member) {
                    members.push(member);
                }
            }
            members.sort_by(|a, b| compare_paths(a, b, spec_cmp));
            target.statement_text = render_rust_use(visibility, prefix, members);
        }
        (
            ImportBindings::TypeScript {
                syntax: _,
                default_binding: _,
                namespace_binding: _,
                named: _,
            }
            | ImportBindings::RustUse {
                visibility: _,
                prefix: _,
                members: _,
                mergeable: _,
            }
            | ImportBindings::Opaque { bound_names: _ },
            ImportBindings::TypeScript {
                syntax: _,
                default_binding: _,
                namespace_binding: _,
                named: _,
            }
            | ImportBindings::RustUse {
                visibility: _,
                prefix: _,
                members: _,
                mergeable: _,
            }
            | ImportBindings::Opaque { bound_names: _ },
        ) => {}
    }
}

fn normalize_single_entry(mut entry: ImportEntry, spec_cmp: ImportComparator) -> ImportEntry {
    if let ImportBindings::TypeScript {
        syntax,
        default_binding,
        namespace_binding,
        named,
    } = &mut entry.bindings
        && named.len() > 1
    {
        let mut sorted = named.clone();
        sort_ts_specifiers(&mut sorted, spec_cmp);
        sorted.dedup();
        if sorted != *named {
            *named = sorted;
            entry.statement_text = render_ts_statement(&TsRenderSpec {
                syntax: *syntax,
                default_binding: default_binding.as_deref(),
                namespace_binding: namespace_binding.as_deref(),
                named,
                module_path: &entry.module_path,
            });
        }
    }
    entry
}

fn prune_unused_entries(
    entries: Vec<ImportEntry>,
    used: &BTreeSet<String>,
    spec_cmp: ImportComparator,
) -> Vec<ImportEntry> {
    let mut kept = Vec::with_capacity(entries.len());
    for mut entry in entries {
        if entry.is_side_effect {
            kept.push(entry);
            continue;
        }
        match &mut entry.bindings {
            ImportBindings::TypeScript {
                syntax,
                default_binding,
                namespace_binding,
                named,
            } => {
                let mut changed = false;
                if let Some(def) = default_binding.as_deref()
                    && !used.contains(def)
                {
                    *default_binding = None;
                    changed = true;
                }
                if let Some(ns) = namespace_binding.as_deref()
                    && !used.contains(ns)
                {
                    *namespace_binding = None;
                    changed = true;
                }
                let prev_len = named.len();
                named.retain(|spec| used.contains(spec.local_name()));
                if named.len() != prev_len {
                    changed = true;
                }
                if default_binding.is_none() && namespace_binding.is_none() && named.is_empty() {
                    continue;
                }
                if changed {
                    sort_ts_specifiers(named, spec_cmp);
                    entry.statement_text = render_ts_statement(&TsRenderSpec {
                        syntax: *syntax,
                        default_binding: default_binding.as_deref(),
                        namespace_binding: namespace_binding.as_deref(),
                        named,
                        module_path: &entry.module_path,
                    });
                }
                kept.push(entry);
            }
            ImportBindings::RustUse {
                visibility,
                prefix,
                members,
                mergeable: true,
            } => {
                let prev_len = members.len();
                members.retain(|member| rust_use_member_is_used(member, used));
                if members.is_empty() {
                    continue;
                }
                if members.len() != prev_len {
                    members.sort_by(|a, b| compare_paths(a, b, spec_cmp));
                    entry.statement_text = render_rust_use(visibility, prefix, members);
                }
                kept.push(entry);
            }
            ImportBindings::Opaque { bound_names } if !bound_names.is_empty() => {
                if bound_names.iter().any(|name| used.contains(name)) {
                    kept.push(entry);
                }
            }
            ImportBindings::RustUse {
                visibility: _,
                prefix: _,
                members: _,
                mergeable: false,
            }
            | ImportBindings::Opaque { bound_names: _ } => kept.push(entry),
        }
    }
    kept
}

fn rust_use_member_is_used(member: &str, used: &BTreeSet<String>) -> bool {
    let trimmed = member.trim();
    if trimmed == "self" || trimmed == "*" || trimmed.ends_with(" as _") {
        return true;
    }
    let local = trimmed
        .split(" as ")
        .last()
        .unwrap_or(trimmed)
        .rsplit("::")
        .next()
        .unwrap_or(trimmed)
        .trim();
    used.contains(local)
}

fn sort_ts_specifiers(specifiers: &mut [TsSpecifier], comparator: ImportComparator) {
    specifiers.sort_by(|a, b| {
        compare_paths(a.sort_key(), b.sort_key(), comparator)
            .then_with(|| a.local_name().cmp(b.local_name()))
    });
}

fn render_ts_statement(spec: &TsRenderSpec<'_>) -> String {
    let mut clauses = Vec::new();
    if let Some(def) = spec.default_binding {
        clauses.push(def.to_owned());
    }
    if let Some(ns) = spec.namespace_binding {
        clauses.push(format!("* as {ns}"));
    }
    if !spec.named.is_empty() {
        let joined = spec
            .named
            .iter()
            .map(TsSpecifier::render)
            .collect::<Vec<_>>()
            .join(", ");
        clauses.push(format!("{{ {joined} }}"));
    }
    let type_kw = if spec.syntax.type_only { "type " } else { "" };
    let semi = if spec.syntax.has_semicolon { ";" } else { "" };
    format!(
        "import {type_kw}{} from {}{}{}{semi}",
        clauses.join(", "),
        spec.syntax.quote,
        spec.module_path,
        spec.syntax.quote,
    )
}

fn render_rust_use(visibility: &str, prefix: &str, members: &[String]) -> String {
    let vis = if visibility.is_empty() { String::new() } else { format!("{visibility} ") };
    match members {
        [single] => format!("{vis}use {prefix}::{single};"),
        many => format!("{vis}use {prefix}::{{{}}};", many.join(", ")),
    }
}
