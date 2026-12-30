//! Three-way import splitting (`moved-only`, `shared`, `kept-only`) and
//! existing-target import deduplication across Rust, TypeScript/TSX, and Go.

mod emit;
mod parse;

use std::collections::BTreeSet;

use kiban_core::plan::ByteEdit;
use kiban_syntax::{Tree, lang::Language};
use serde::{Deserialize, Serialize};

pub(super) use self::parse::{
    consume_trailing_newline, normalize_path, strip_quotes, strip_ts_ext,
};
pub(crate) use self::{
    emit::render_go_import_block,
    parse::{adjust_ts_specifier, relative_ts_module_spec},
};
use self::{
    emit::{handle_go_import, handle_ts_named, handle_ts_single},
    parse::{
        adjust_rust_path_for_target, adjust_rust_use_for_target, collect_existing_import_keys,
        parse_import_statements,
    },
};

/// Three-way summary of source imports produced by `extract-to-file`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSplitSummary {
    /// Import lines added to the target file (after deduplicating existing
    /// target imports).
    pub adds: Vec<String>,
    /// Import lines removed from the source file (used only by moved code).
    pub deletes: Vec<String>,
    /// Import lines retained in the source file (shared or kept-only).
    pub retained: Vec<String>,
}

/// Output of splitting imports between source and target files.
#[derive(Debug, Clone, Default)]
pub(crate) struct ImportSplitPlan {
    pub(crate) source_edits: Vec<ByteEdit>,
    pub(crate) target_imports: Vec<String>,
    pub(crate) summary: ImportSplitSummary,
    pub(crate) last_import_end: Option<usize>,
}

#[derive(Debug, Clone)]
struct ParsedImportStmt {
    start_byte: usize,
    end_byte: usize,
    raw_line: String,
    shape: ImportStmtShape,
}

impl ParsedImportStmt {
    const fn delete_edit(&self) -> ByteEdit {
        byte_edit(self.start_byte, self.end_byte, String::new())
    }

    const fn replace_edit(&self, replacement: String) -> ByteEdit {
        byte_edit(self.start_byte, self.end_byte, replacement)
    }
}

const fn byte_edit(start: usize, end: usize, replacement: String) -> ByteEdit {
    ByteEdit {
        start,
        end,
        replacement,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RustUseMode {
    Explicit,
    Glob,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TsImportMode {
    Runtime,
    TypeOnly,
}

#[derive(Debug, Clone)]
enum ImportStmtShape {
    /// Rust `use ...;` with flattened `(full_path, local_name)` leaves.
    RustUse {
        visibility: String,
        leaves: Vec<(String, String)>,
        mode: RustUseMode,
    },
    /// TypeScript named or mixed default + named import:
    /// `import { a, b } from "...";` or `import Def, { a, b } from "...";`.
    TsNamed {
        mode: TsImportMode,
        default_binding: Option<String>,
        specifier: String,
        bindings: Vec<TsBinding>,
    },
    /// TypeScript single-unit import (`import Foo from "..."`, `import * as x`,
    /// or side-effect `import "..."`).
    TsSingle {
        local_name: Option<String>,
        specifier: String,
    },
    /// Go `import "pkg"` or `import ( ... )` block.
    GoImport { specs: Vec<GoImportSpec> },
}

#[derive(Debug, Clone)]
struct TsBinding {
    raw: String,
    local_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoImportAlias {
    Named,
    Dot,
    Blank,
}

#[derive(Debug, Clone)]
struct GoImportSpec {
    raw_spec: String,
    pkg_path: String,
    local_name: String,
    alias: GoImportAlias,
}

fn go_import_dedup_key(spec: &GoImportSpec) -> String {
    match spec.alias {
        GoImportAlias::Dot => format!("go:.:{}", spec.pkg_path),
        GoImportAlias::Named | GoImportAlias::Blank => format!("go:{}", spec.pkg_path),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageBucket {
    MovedOnly,
    Shared,
    KeptOnly,
}

/// Inputs passed into [`split_imports`].
pub(crate) struct ImportSplitInput<'a> {
    pub(crate) lang: Language,
    pub(crate) source_path: &'a str,
    pub(crate) target_path: &'a str,
    pub(crate) source_text: &'a str,
    pub(crate) source_tree: &'a Tree,
    pub(crate) existing_target: Option<(&'a str, &'a Tree)>,
    pub(crate) used_by_moved: &'a BTreeSet<String>,
    pub(crate) used_by_kept: &'a BTreeSet<String>,
}

/// Computes exact source import edits, target import additions (deduplicated
/// against `existing_target`), and an [`ImportSplitSummary`].
#[must_use]
pub(crate) fn split_imports(input: &ImportSplitInput<'_>) -> ImportSplitPlan {
    let stmts = parse_import_statements(input.lang, input.source_text, input.source_tree);
    let existing_keys = input
        .existing_target
        .map_or_else(BTreeSet::new, |(tgt_src, tgt_tree)| {
            collect_existing_import_keys(input.lang, input.target_path, tgt_src, tgt_tree)
        });

    let mut plan = ImportSplitPlan {
        last_import_end: stmts.last().map(|s| s.end_byte),
        ..ImportSplitPlan::default()
    };
    let mut emitted_target_keys = existing_keys;

    for stmt in &stmts {
        classify_and_apply_stmt(
            stmt,
            input.source_path,
            input.target_path,
            input.used_by_moved,
            input.used_by_kept,
            &mut emitted_target_keys,
            &mut plan,
        );
    }
    plan
}

fn classify_and_apply_stmt(
    stmt: &ParsedImportStmt,
    source_path: &str,
    target_path: &str,
    used_by_moved: &BTreeSet<String>,
    used_by_kept: &BTreeSet<String>,
    emitted_target_keys: &mut BTreeSet<String>,
    plan: &mut ImportSplitPlan,
) {
    match &stmt.shape {
        ImportStmtShape::RustUse {
            visibility,
            leaves,
            mode,
        } => handle_rust_use(
            stmt,
            visibility,
            leaves,
            *mode,
            source_path,
            used_by_moved,
            used_by_kept,
            emitted_target_keys,
            plan,
        ),
        ImportStmtShape::TsNamed {
            mode,
            default_binding,
            specifier,
            bindings,
        } => handle_ts_named(
            stmt,
            *mode,
            default_binding.as_deref(),
            specifier,
            bindings,
            source_path,
            target_path,
            used_by_moved,
            used_by_kept,
            emitted_target_keys,
            plan,
        ),
        ImportStmtShape::TsSingle {
            local_name,
            specifier,
        } => handle_ts_single(
            stmt,
            local_name.as_deref(),
            specifier,
            source_path,
            target_path,
            used_by_moved,
            used_by_kept,
            emitted_target_keys,
            plan,
        ),
        ImportStmtShape::GoImport { specs } => handle_go_import(
            stmt,
            specs,
            used_by_moved,
            used_by_kept,
            emitted_target_keys,
            plan,
        ),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal Rust use-statement splitter receiving pre-parsed AST metadata"
)]
fn handle_rust_use(
    stmt: &ParsedImportStmt,
    visibility: &str,
    leaves: &[(String, String)],
    mode: RustUseMode,
    source_path: &str,
    used_by_moved: &BTreeSet<String>,
    used_by_kept: &BTreeSet<String>,
    emitted_target_keys: &mut BTreeSet<String>,
    plan: &mut ImportSplitPlan,
) {
    if mode == RustUseMode::Glob {
        plan.summary.retained.push(stmt.raw_line.clone());
        let adjusted = adjust_rust_use_for_target(source_path, &stmt.raw_line);
        let key = format!("rust:{adjusted}");
        if emitted_target_keys.insert(key) {
            plan.target_imports.push(adjusted.clone());
            plan.summary.adds.push(adjusted);
        }
        return;
    }

    let mut moved_only = Vec::new();
    let mut for_target = Vec::new();
    let mut remaining = Vec::new();

    for (path, local) in leaves {
        match classify_name(local, used_by_moved, used_by_kept) {
            UsageBucket::MovedOnly => {
                moved_only.push((path.clone(), local.clone()));
                for_target.push((path.clone(), local.clone()));
            }
            UsageBucket::Shared => {
                for_target.push((path.clone(), local.clone()));
                remaining.push((path.clone(), local.clone()));
            }
            UsageBucket::KeptOnly => {
                remaining.push((path.clone(), local.clone()));
            }
        }
    }

    for (path, _local) in &for_target {
        let adjusted_path = adjust_rust_path_for_target(source_path, path);
        let rendered = format!("use {adjusted_path};");
        let key = format!("rust:{adjusted_path}");
        if emitted_target_keys.insert(key) {
            plan.target_imports.push(rendered.clone());
            plan.summary.adds.push(rendered);
        }
    }

    if moved_only.is_empty() {
        plan.summary.retained.push(stmt.raw_line.clone());
    } else if remaining.is_empty() {
        plan.source_edits.push(stmt.delete_edit());
        plan.summary.deletes.push(stmt.raw_line.clone());
    } else {
        let prefix = if visibility.is_empty() { String::new() } else { format!("{visibility} ") };
        let rebuilt = remaining
            .iter()
            .map(|(p, _)| format!("{prefix}use {p};"))
            .collect::<Vec<_>>()
            .join("\n");
        plan.source_edits
            .push(stmt.replace_edit(format!("{rebuilt}\n")));
        for (p, _) in &moved_only {
            plan.summary.deletes.push(format!("use {p};"));
        }
        plan.summary.retained.push(rebuilt);
    }
}

fn classify_name(
    local_name: &str,
    used_by_moved: &BTreeSet<String>,
    used_by_kept: &BTreeSet<String>,
) -> UsageBucket {
    match (
        used_by_moved.contains(local_name),
        used_by_kept.contains(local_name),
    ) {
        (true, false) => UsageBucket::MovedOnly,
        (true, true) => UsageBucket::Shared,
        (false, _) => UsageBucket::KeptOnly,
    }
}
