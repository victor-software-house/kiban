//! Progressive three-tier `SKILL.md` declaration for `kiban`.

use ctl_core::prelude::*;

/// Builds the three-tier progressive skill document served by `kiban skill`.
#[must_use]
pub(super) fn skill_doc() -> SkillDoc {
    SkillDoc::new()
        .description(const {
            SkillDescription::from_static(
                "Run repo lint rules, Luau checks, Git hooks, IDE setup, MCP tools, and the kiban LSP server. Use in repositories with .config/kiban.luau, .config/kiban/, kiban.luau, or .kiban/.",
            )
        })
        .license("MIT")
        .compatibility("Requires `kiban` on PATH.")
        .allowed_tool("Bash(kiban:*)")
        .section(
            "Rules",
            doc! {
                ul {
                    li {
                        "Keep Phase 1 files (" code { ".config/kiban.luau" } ", "
                        code { ".config/kiban/*.luau" } ", " code { "kiban.luau" } ", "
                        code { ".kiban/*.luau" } ") pure and free of IO."
                    }
                    li {
                        "Built-in " code { "@std/*" }
                        " packs always win over external packs with the same name."
                    }
                    li {
                        "Run " code { "kiban trust" }
                        " before repo-local Phase 2 callbacks execute inside "
                        code { "kiban lsp" } "."
                    }
                    li {
                        "Pass " code { "--format json" } " (or " code { "--json" }
                        ") for machine-readable diagnostics without ANSI escapes."
                    }
                }
            },
        )
        .commands_slot()
        .example(
            "Inspect active configuration and required tools",
            "kiban plan --profile pre-push --tools --json",
        )
        .example(
            "Evaluate active rules and Luau checks as JSON",
            "kiban check --format json",
        )
        .example("Apply safe autofixes across changed files", "kiban fix --changed")
        .example(
            "Regenerate merged Luau type declarations and JSON Schema",
            "kiban ide setup --json",
        )
        .topic(packs_topic())
        .topic(ide_topic())
}

fn packs_topic() -> SkillTopic {
    SkillTopic::new(
        const { TopicSlug::from_static("packs") },
        "External pack search paths, @std precedence, and plan inspection",
        doc! {
            section("Pack resolution order") {
                p {
                    "Built-in " code { "@std/*" }
                    " packs always take precedence over external packs with the same name. External packs resolve from:"
                }
                ul {
                    li {
                        code { ".config/kiban/packs/" } " and " code { ".kiban/packs/" }
                        " inside the repository"
                    }
                    li {
                        code { ".pm/kiban/" } " and " code { "$PM_STATE_DIR/env/<hash>/kiban/" }
                        " (managed by " code { "pm" } ")"
                    }
                    li { code { "$KIBAN_PACKS_DIR" } }
                    li { code { "<prefix>/share/kiban/" } }
                }
                p {
                    "Inspect active config, packs, and required tools with "
                    code { "kiban plan --json" } " or "
                    code { "kiban plan --profile pre-push --tools" } "."
                }
            }
        },
    )
    .alias("rules")
    .keyword("luau")
    .keyword("std")
}

fn ide_topic() -> SkillTopic {
    SkillTopic::new(
        const { TopicSlug::from_static("ide") },
        "IDE setup, LSP server, callback trust, Git hooks, and MCP",
        doc! {
            section("IDE setup and LSP server") {
                ul {
                    li {
                        "Run " code { "kiban ide setup --json" }
                        " to regenerate merged Luau type declarations and the baseline JSON Schema."
                    }
                    li {
                        "Start the language server over stdio with "
                        code { "kiban lsp [--dir <path>]" } "."
                    }
                    li {
                        "Manage trust for repository-local Phase 2 callbacks with "
                        code { "kiban trust" } ", " code { "kiban trust --status" } ", "
                        code { "kiban trust --list" } ", and "
                        code { "kiban trust --revoke" } "."
                    }
                }
            }
            section("Git hooks and MCP") {
                ul {
                    li {
                        "Run native Git hook checks with " code { "kiban hook head" } ", "
                        code { "kiban hook pushed" } ", " code { "kiban hook lockfile" }
                        ", and " code { "kiban commit-msg" } "."
                    }
                    li {
                        "Start the embedded MCP server over stdio with "
                        code { "kiban mcp" } "."
                    }
                }
            }
        },
    )
    .alias("lsp")
    .alias("hooks")
    .keyword("trust")
    .keyword("mcp")
}
