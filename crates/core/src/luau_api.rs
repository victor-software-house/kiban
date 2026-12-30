//! Typed Luau host API descriptors and `std.d.luau` renderer.
//!
//! Both `kiban-luau` (runtime bindings) and `kiban-engine` (`kiban ide setup`)
//! use these constants and tables so `std.d.luau` stays in sync with Rust.

pub mod phase1;
pub mod phase2;
mod tables;

use std::fmt::Write as _;

pub use self::tables::LUAU_TABLES;
use crate::{
    assets::LUAU_API_EXAMPLES,
    diagnostic::OutputFormat,
    plan::{
        AuditLevel, BoundaryEnforcement, CompilerJsonFormat, ImportComparator, ImportGroupStrategy,
        ImportSortMode, ReexportPolicy, Severity, TargetOs, VisibilityPromotion,
    },
};

/// One field inside an exported Luau table type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuauField {
    /// Table key name in Luau.
    pub name: &'static str,
    /// Luau type string for the field.
    pub annotation: &'static str,
}

/// One exported Luau table (`export type Name = { ... }`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuauTable {
    /// Exported Luau type name.
    pub name: &'static str,
    /// Ordered table fields.
    pub fields: &'static [LuauField],
}

/// One Phase 1 global function (`declare function ...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuauFunctionDecl {
    /// Global function name bound in Phase 1.
    pub name: &'static str,
    /// Parameter list inside parentheses.
    pub params: &'static str,
    /// Return type after `: `.
    pub returns: &'static str,
}

/// One Phase 2 host global (`declare name: TableName`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuauGlobalDecl {
    /// Global name bound during Phase 2 callbacks.
    pub name: &'static str,
    /// Exported Luau table name for this global.
    pub table: &'static str,
}

/// Ordered Phase 1 global functions declared in `std.d.luau`.
pub const PHASE1_FUNCTIONS: &[LuauFunctionDecl] = &[
    LuauFunctionDecl {
        name: phase1::REPO,
        params: "spec: RepoSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::USE,
        params: "packs: { string }",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::DISABLE,
        params: "ids: { string }",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::CONFIGURE,
        params: "id: string",
        returns: "(config: { [string]: any }) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::RULE,
        params: "id: string",
        returns: "(spec: RuleSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::CHECK,
        params: "id: string",
        returns: "(spec: CheckSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::TOOL,
        params: "id: string",
        returns: "(spec: ToolAdapterSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::COMPONENT,
        params: "name: string",
        returns: "(spec: ComponentSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::PROFILE,
        params: "name: string",
        returns: "(spec: ProfileSpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::OVERLAY,
        params: "name: string",
        returns: "(spec: OverlaySpec) -> ()",
    },
    LuauFunctionDecl {
        name: phase1::SIZE_BUDGET,
        params: "spec: SizeBudgetSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::IGNORE,
        params: "entries: { string | IgnoreSpec } & IgnoreOptions",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::SANITY,
        params: "spec: SanitySpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::ARTIFACTS,
        params: "spec: ArtifactsSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::ORGANIZE_IMPORTS,
        params: "spec: OrganizeImportsSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::TASK_QUEUE,
        params: "spec: TaskQueueSpec",
        returns: "()",
    },
    LuauFunctionDecl {
        name: phase1::GRAMMARS,
        params: "spec: GrammarsSpec",
        returns: "()",
    },
];

/// Ordered Phase 2 host globals bound during check callbacks.
pub const PHASE2_GLOBALS: &[LuauGlobalDecl] = &[
    LuauGlobalDecl {
        name: phase2::GIT,
        table: "GitApi",
    },
    LuauGlobalDecl {
        name: phase2::FS,
        table: "FsApi",
    },
    LuauGlobalDecl {
        name: phase2::PROC,
        table: "ProcApi",
    },
    LuauGlobalDecl {
        name: phase2::CARGO,
        table: "CargoApi",
    },
    LuauGlobalDecl {
        name: phase2::TOML,
        table: "TomlApi",
    },
    LuauGlobalDecl {
        name: phase2::YAML,
        table: "YamlApi",
    },
    LuauGlobalDecl {
        name: phase2::JSON,
        table: "JsonApi",
    },
    LuauGlobalDecl {
        name: phase2::ENV,
        table: "EnvApi",
    },
];

/// Finds a declared table descriptor by name.
#[must_use]
pub fn find_table(name: &str) -> Option<&'static LuauTable> {
    LUAU_TABLES.iter().find(|table| table.name == name)
}

/// Renders the standard `@std` Luau type definitions from the Rust descriptors.
#[must_use]
pub fn render_std_luau_defs() -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        r#"-- Standard kiban Luau type declarations for luau-lsp (`luau-lsp.platform.type = "standard"`)."#
    );
    out.push('\n');
    write_literal_union(&mut out, "Severity", Severity::LUAU_LITERALS);
    write_literal_union(&mut out, "AuditLevel", AuditLevel::LUAU_LITERALS);
    write_literal_union(&mut out, "TargetOs", TargetOs::LUAU_LITERALS);
    write_literal_union(&mut out, "OutputFormat", OutputFormat::LUAU_LITERALS);
    write_literal_union(
        &mut out,
        "CompilerJsonFormat",
        CompilerJsonFormat::LUAU_LITERALS,
    );
    write_literal_union(&mut out, "ReexportPolicy", ReexportPolicy::LUAU_LITERALS);
    write_literal_union(
        &mut out,
        "VisibilityPromotion",
        VisibilityPromotion::LUAU_LITERALS,
    );
    write_literal_union(
        &mut out,
        "BoundaryEnforcement",
        BoundaryEnforcement::LUAU_LITERALS,
    );
    write_literal_union(
        &mut out,
        "ImportGroupStrategy",
        ImportGroupStrategy::LUAU_LITERALS,
    );
    write_literal_union(&mut out, "ImportSortMode", ImportSortMode::LUAU_LITERALS);
    write_literal_union(
        &mut out,
        "ImportComparator",
        ImportComparator::LUAU_LITERALS,
    );
    let _ = writeln!(out, "export type StringOrList = string | {{ string }}");

    for table in LUAU_TABLES {
        out.push('\n');
        let _ = writeln!(out, "export type {} = {{", table.name);
        for field in table.fields {
            let _ = writeln!(out, "  {}: {},", field.name, field.annotation);
        }
        out.push_str("}\n");
    }

    out.push('\n');
    for func in PHASE1_FUNCTIONS {
        let _ = writeln!(
            out,
            "declare function {}({}): {}",
            func.name, func.params, func.returns
        );
    }

    out.push('\n');
    for global in PHASE2_GLOBALS {
        let _ = writeln!(out, "declare {}: {}", global.name, global.table);
    }

    out
}

/// Renders runnable Luau configuration examples covering every Phase 1 block
/// and built-in subsystem `configure` schema.
#[must_use]
pub fn render_luau_examples() -> String {
    LUAU_API_EXAMPLES.to_owned()
}

fn write_literal_union(out: &mut String, name: &str, literals: &[&str]) {
    let _ = write!(out, "export type {name} = ");
    for (idx, literal) in literals.iter().enumerate() {
        if idx > 0 {
            out.push_str(" | ");
        }
        let _ = write!(out, r#""{literal}""#);
    }
    out.push('\n');
}
