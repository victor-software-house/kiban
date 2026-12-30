//! Joins matching imports and writes clean lines.

use kiban_core::plan::ImportComparator;

use crate::engine::imports::{
    model::{ImportBindings, ImportEntry, TsSpecifier, TsStatementSyntax},
    sort::compare_paths,
};

pub(super) struct TsRenderSpec<'a> {
    pub(super) syntax: TsStatementSyntax,
    pub(super) default_binding: Option<&'a str>,
    pub(super) namespace_binding: Option<&'a str>,
    pub(super) named: &'a [TsSpecifier],
    pub(super) module_path: &'a str,
}

pub(super) fn merge_duplicates_in_segment(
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
                named: t_named,
            },
            ImportBindings::TypeScript {
                syntax: i_syn,
                default_binding: i_def,
                namespace_binding: i_ns,
                named: i_named,
            },
        ) => {
            let has_default = t_def.is_some() || i_def.is_some();
            let has_named = !t_named.is_empty() || !i_named.is_empty();
            target.module_path == incoming.module_path
                && t_syn.type_only == i_syn.type_only
                && !(t_syn.type_only && has_default && has_named)
                && compatible_opt_binding(t_def.as_deref(), i_def.as_deref())
                && t_ns.is_none()
                && i_ns.is_none()
                && !has_inline_comment(&target.statement_text)
                && !has_inline_comment(&incoming.statement_text)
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
        ) => t_vis == i_vis && t_prefix == i_prefix && same_leading_attrs(target, incoming),
        (ImportBindings::Opaque { bound_names: _ }, ImportBindings::Opaque { bound_names: _ }) => {
            target.statement_text == incoming.statement_text && same_leading_attrs(target, incoming)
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

fn same_leading_attrs(target: &ImportEntry, incoming: &ImportEntry) -> bool {
    let is_attr = |line: &&String| line.trim_start().starts_with("#[");
    target
        .span
        .leading_trivia
        .iter()
        .filter(is_attr)
        .eq(incoming.span.leading_trivia.iter().filter(is_attr))
}

pub(super) fn has_inline_comment(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' | b'`' => quote = Some(b),
            b'/' if matches!(bytes.get(i + 1), Some(b'/' | b'*')) => return true,
            _ => {}
        }
        i += 1;
    }
    false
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
    } else if let Some(comment) = incoming.span.trailing_comment
        && target.span.trailing_comment.as_ref() != Some(&comment)
        && !target.span.leading_trivia.contains(&comment)
    {
        target.span.leading_trivia.push(comment);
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
        && !has_inline_comment(&entry.statement_text)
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

pub(super) fn sort_ts_specifiers(specifiers: &mut [TsSpecifier], comparator: ImportComparator) {
    specifiers.sort_by(|a, b| {
        compare_paths(a.sort_key(), b.sort_key(), comparator)
            .then_with(|| a.local_name().cmp(b.local_name()))
    });
}

pub(super) fn render_ts_statement(spec: &TsRenderSpec<'_>) -> String {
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
        [single] if single != "self" && !single.starts_with("self ") => {
            format!("{vis}use {prefix}::{single};")
        }
        many => format!("{vis}use {prefix}::{{{}}};", many.join(", ")),
    }
}
