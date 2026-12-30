//! Skill doc and command metadata for `kiban`.

use ctl_core::{
    catalog::{CommandHints, CommandMeta, ErrorKindDoc, Exposure},
    prelude::*,
};

/// Builds the skill doc for `kiban skill`.
pub(super) fn skill_doc() -> SkillDoc {
    skill! {
        description: "Run repo lint rules, Luau checks, Git hooks, IDE setup, MCP tools, and the kiban LSP server. Use in repositories with .config/kiban.luau, .config/kiban/, kiban.luau, or .kiban/.",
        license: "MIT",
        compatibility: "Requires `kiban` on PATH.",
        allowed_tools: ["Bash(kiban:*)"],
        align_tables;

        section("Rules") {
            ul {
                li {
                    "Keep Phase 1 files ("
                    code([".config/kiban.luau", ".config/kiban/*.luau", "kiban.luau", ".kiban/*.luau"])
                    ") pure and free of IO."
                }
                li {
                    "Built-in " code("@std/*")
                    " packs always win over external packs with the same name."
                }
                li {
                    "Run " code("kiban trust")
                    " before repo-local Phase 2 callbacks or dynamic Tree-sitter grammars load inside "
                    code("kiban lsp") "."
                }
                li {
                    "Pass " code("--format json") " (or " code("--json")
                    ") or " code("--format sarif")
                    " for machine-readable diagnostics without ANSI escapes."
                }
                li {
                    "Long CLI options bind " code("KIBAN_<OPTION>")
                    " environment variables (for example "
                    code("KIBAN_NESTED_IGNORE_FILE")
                    "); flags win over env vars and " code("--no-*")
                    " flags stay unbound."
                }
            }
        }

        commands_slot;

        examples {
            "Inspect active configuration and required tools" => "kiban plan --profile pre-push --tools --json",
            "Evaluate active rules and Luau checks as JSON" => "kiban check --format json",
            "Run check with root ignore rules only, skipping nested ignore files" => "kiban check --no-nested-ignore",
            "Ingest offline SCIP and compiler JSON logs with SARIF output" => "kiban check --scip index.scip --compiler-json cargo:target/check.json --format sarif",
            "Validate suppression task links against a local task manifest" => "kiban check --task-queue --task-source tasks.yaml",
            "Seed or prune count-ratchet suppressions" => "kiban check --suppress-all && kiban check --prune-suppressions",
            "Gate new findings against a git ref" => "kiban check --baseline-from-ref origin/main",
            "Run bounded git co-change and migration guards in strict CI" => "kiban check --changed --co-change --migration-guard --require-evidence",
            "Render a token-capped workspace map with utility hotspots" => "kiban map --tokens 1024 --json",
            "Run a pre-write clash, clone, boundary, and blast-radius gate" => "kiban preflight --target crates/engine/src/new.rs --name atomic_write_file --json",
            "Search or preview syntax template rewrites with safe auto-parens" => "kiban rewrite --lang rust --pattern 'double($X)' --replace '$X * 2' --dry-run",
            "Preview anti-unification helper extractions or template refactors" => "kiban refactor --dry-run",
            "Move top-level items into a new or existing file with import splitting" => "kiban refactor extract-file --source src/lib.rs --symbol parse_header --target src/header.rs",
            "Dump a concrete syntax tree or test a Luau rule in the sandbox" => "kiban ast src/lib.rs --lang rust && kiban test-rule .kiban/checks/rule.luau --inline 'db.query(x)'",
            "Print Luau API type definitions with runnable examples" => "kiban luau-api --examples",
            "Preview style-preserving import organization diffs" => "kiban fix --organize-imports --dry-run",
            "Apply safe autofixes across changed files" => "kiban fix --changed",
            "Regenerate merged Luau type declarations and JSON Schema" => "kiban ide setup --json",
            "Check a stripped release binary against size caps" => "kiban check-size target/release/kiban --json",
        }

        topic("packs") {
            summary: "External pack search paths, @std precedence, and plan inspection",
            aliases: ["rules"],
            keywords: ["luau", "std"],

            section("Pack resolution order") {
                p {
                    "Built-in " code("@std/*")
                    " packs always take precedence over external packs with the same name. External packs resolve from:"
                }
                ul {
                    li {
                        code("@std/rust")
                        " ships native Rust hygiene rules (path depth, literal and long branch chains, push and early-return ladders, field projection, passthrough wrappers, repeated use prefixes, stringly errors, super::super climbs, bok derives, text macros and builders, and declarative test assertions), each configurable via "
                        code(r#"configure "rust/<rule>" { ... }"#) "."
                    }
                    li {
                        code("@std/swift") " and " code("@std/strict-gates")
                        " add native Swift rules and strict error-promotion defaults."
                    }
                    li {
                        "Configure style-preserving import organization and cycle-safe auto-import ranking via "
                        code("organize_imports { ... }")
                        " or "
                        code(r#"configure "imports" { organize = { ... }, auto_import = { ... } }"#)
                        ", with CLI and "
                        code("KIBAN_*")
                        " overrides "
                        code(["--organize-imports", "--import-groups", "--import-sort"]) "."
                    }
                    li {
                        code(".config/kiban/packs/") " and " code(".kiban/packs/")
                        " inside the repository"
                    }
                    li {
                        code(".pm/kiban/") " and " code("$PM_STATE_DIR/env/<hash>/kiban/")
                        " (managed by " code("pm") ")"
                    }
                    li { code("$KIBAN_PACKS_DIR") }
                    li { code("<prefix>/share/kiban/") }
                }
                p {
                    "Inspect active config, packs, and required tools with "
                    code("kiban plan --json") " or "
                    code("kiban plan --profile pre-push --tools") "."
                }
            }
        }

        topic("ide") {
            summary: "IDE setup, LSP server, callback trust, Git hooks, and MCP",
            aliases: ["lsp", "hooks"],
            keywords: ["trust", "mcp"],

            section("IDE setup and LSP server") {
                ul {
                    li {
                        "Run " code("kiban ide setup --json")
                        " to regenerate merged Luau type declarations and the baseline JSON Schema."
                    }
                    li {
                        "Start the language server over stdio with "
                        code("kiban lsp [--dir <path>]")
                        " (supports "
                        code("source.organizeImports")
                        " code actions matching "
                        code("kiban check")
                        " and "
                        code("kiban fix")
                        "). Editing a nested "
                        code(".kibanignore")
                        " resets only that folder subtree, and editing a task manifest rebuilds only that file's index and refreshes open buffers in place."
                    }
                    li {
                        "Manage trust for repository-local Phase 2 callbacks with "
                        code(["kiban trust", "kiban trust --status", "kiban trust --list"])
                        ", and " code("kiban trust --revoke") "."
                    }
                }
            }
            section("Git hooks and MCP") {
                ul {
                    li {
                        "Run native Git hook checks with "
                        code(["kiban hook head", "kiban hook pushed", "kiban hook lockfile"])
                        ", and " code("kiban commit-msg") "."
                    }
                    li {
                        "Audit module boundaries, cycles, containment, and `#L` links with "
                        code("kiban arch") ", or render a dependency matrix with "
                        code("kiban arch dsm --render ascii|json|html") "."
                    }
                    li {
                        "Enable bounded git co-change partner checks and unfinished-migration guards in "
                        code(r#"configure "history" { ... }"#)
                        " or via "
                        code(["--co-change", "--no-co-change", "--co-change-window", "--migration-guard", "--no-migration-guard"])
                        ", and pass "
                        code("--require-evidence")
                        " in CI to fail on shallow git clones."
                    }
                    li {
                        "Long CLI options bind "
                        code("KIBAN_<FLAG>")
                        " environment variables (for example "
                        code("KIBAN_CO_CHANGE")
                        " and "
                        code("KIBAN_CO_CHANGE_WINDOW")
                        "); explicit CLI flags win over environment variables and config."
                    }
                    li {
                        "Start the embedded symbolic MCP server over stdio with "
                        code("kiban mcp [--tools <mask>]")
                        " (bridges to a live shared daemon when available; pass "
                        code("--no-daemon") " for direct in-process stdio, "
                        code("--daemon") " to serve a private " code("0600")
                        " Unix socket with " code(["KIBAN_SOCKET", "KIBAN_IDLE_TIMEOUT"])
                        ", or " code(["--install-service", "--uninstall-service"])
                        " to manage socket activation)."
                    }
                    li {
                        "Move top-level items across files with exact three-way import splitting, header preservation, visibility updates, and architecture checks using "
                        code("kiban refactor extract-file --source <file> --symbol <name> --target <file>")
                        " (preview by default; pass " code("--apply") " to write), configured under "
                        code(r#"configure "refactor" { extract_to_file = { ... } }"#) "."
                    }
                    li {
                        "Opt into external language server enrichment with "
                        code(["--lsp", "--deep", "--no-lsp"])
                        " or configure warm sockets in "
                        code(r#"configure "lsp_clients""#) "."
                    }
                }
            }
        }

        topic("ignore") {
            summary: "Root ignore lists, nested .kibanignore walking, comment tags, and audit gates",
            aliases: ["kibanignore"],
            keywords: ["nested", "audit"],

            section("Deepest-wins nested ignore files") {
                p {
                    code("kiban check") ", " code("kiban fix") ", " code("kiban map")
                    ", and " code("kiban lsp")
                    " share one deepest-wins " code("IgnoreStack")
                    " resolver rooted at " code(".kiban/init.luau")
                    " and walking per-folder " code(".kibanignore") " files."
                }
                ul {
                    li {
                        "Child rules override or negate (" code("!pattern")
                        ") parent and root rules inside that folder subtree."
                    }
                    li {
                        "Attach contiguous " code(["# reason: <text>", "# task: <ID>", "# on-unused: ignore|warn|error"])
                        " lines directly above a rule block; blank lines reset pending tags."
                    }
                    li {
                        "Configure "
                        code([
                            "nested_enabled",
                            "nested_filename",
                            "max_nested_depth",
                            "nested_on_unused",
                            "nested_on_missing_reason",
                            "nested_metadata_keys",
                        ])
                        " in " code("ignore { ... }") "."
                    }
                    li {
                        "Override from the CLI or environment with "
                        code(["--nested-ignore", "--no-nested-ignore", "--nested-ignore-file", "--nested-ignore-max-depth"])
                        " (" code(["KIBAN_NESTED_IGNORE_FILE", "KIBAN_NESTED_IGNORE_MAX_DEPTH"]) ")."
                    }
                }
            }
        }

        topic("artifacts") {
            summary: "Offline SCIP indexes, lookup tables, compiler JSON logs, and freshness gates",
            aliases: ["scip"],
            keywords: ["compiler-json", "sarif", "require-evidence"],

            section("Offline build artifacts") {
                p {
                    "Configure offline artifact ingestion in "
                    code(".kiban/init.luau") " under " code("artifacts { ... }")
                    " or pass repeatable CLI flags on " code("kiban check") " and "
                    code("kiban arch") ". Every long option also binds "
                    code("KIBAN_<LONG>") " (for example "
                    code("KIBAN_ON_STALE_ARTIFACT") ")."
                }
                ul {
                    li {
                        code("--scip <path>") " and " code("artifacts.scip")
                        " stream " code("index.scip")
                        " files into " code("kiban-index")
                        " without starting a language server."
                    }
                    li {
                        code("--lookup-table <path>") " and "
                        code("artifacts.lookup_tables")
                        " load compact JSON symbol and subtype lookup tables."
                    }
                    li {
                        code("--compiler-json <format>:<path>") " and "
                        code("artifacts.compiler_json")
                        " ingest " code(["cargo", "tsc", "go", "pyright", "ruff", "swiftc", "custom"])
                        " JSON diagnostic logs through ignores, inline disables, "
                        code(".kiban/baseline.toml") " (" code("[diagnostics]")
                        "), and " code("--format sarif") "."
                    }
                    li {
                        code("--on-stale-artifact") ", "
                        code("--on-missing-artifact") ", and "
                        code("--require-evidence")
                        " enforce BLAKE3 hash, mtime, and line-bound freshness checks."
                    }
                }
            }
        }

        topic("task-queue") {
            summary: "Suppression task-link validation against local manifests and Phase-2 resolvers",
            aliases: ["tasks"],
            keywords: ["suppression", "manifest", "trust"],

            section("Local task manifests and audit gates") {
                p {
                    "Enable " code("task_queue { ... }")
                    " to check every " code("task")
                    " ID across root " code(".kiban/init.luau")
                    " ignores, nested " code(".kibanignore")
                    " files, and inline " code("kiban-disable")
                    " comments against local YAML or JSON manifests."
                }
                ul {
                    li {
                        "Set " code(["sources", "schema", "on_unknown_task", "on_closed_task", "on_missing_removal_criteria", "removal_criteria_pattern", "require_task_for_rules", "require_task_on_ignore", "on_missing_source"])
                        " in " code("task_queue { ... }") " or "
                        code(r#"configure "task_queue" { ... }"#) "."
                    }
                    li {
                        "Override from the CLI or environment with "
                        code(["--task-queue", "--no-task-queue", "--task-source"])
                        " (" code(["KIBAN_TASK_QUEUE", "KIBAN_TASK_SOURCE"]) ")."
                    }
                    li {
                        "Optional Phase-2 " code("resolve = function(ctx) ... end")
                        " hooks run in " code("kiban check")
                        " and stay blocked in " code("kiban lsp")
                        " until " code("kiban trust") " runs."
                    }
                }
            }
        }

        topic("grammars") {
            summary: "Opt-in dynamic Tree-sitter shared libraries, hash pins, custom profiles, and LSP trust",
            aliases: ["tree-sitter"],
            keywords: ["dynamic", "abi", "sha256"],

            section("Dynamic Tree-sitter grammars") {
                p {
                    "Declare local prebuilt shared libraries ("
                    code([".so", ".dylib", ".dll"])
                    ") in " code("grammars { ... }")
                    " inside " code(".kiban/init.luau")
                    " so " code(["kiban check", "kiban ast", "kiban test-rule", "kiban search", "kiban rewrite"])
                    ", and " code("kiban lsp")
                    " parse extra languages without growing the core binary."
                }
                ul {
                    li {
                        "Set " code("search_paths")
                        " and per-language " code("dynamic.<lang_id>")
                        " entries with " code("library")
                        " (file path, filename, or platform map such as "
                        code(["darwin_arm64", "linux_x64", "linux_arm64", "windows_x64"])
                        "), optional " code("symbol") ", " code("sha256")
                        " pin, " code("extensions") ", " code("filenames")
                        ", and profile lists ("
                        code(["statement_containers", "comment_prefixes", "delimiter_kinds", "ignore_node_kinds", "skip_node_kinds"])
                        ")."
                    }
                    li {
                        "Control missing-file and ABI checks with "
                        code(["on_missing", "on_abi_mismatch"])
                        " (" code(["ignore", "warn", "error"])
                        ") and " code("disable_dynamic") "."
                    }
                    li {
                        "Override from the CLI or environment with "
                        code(["--grammar-dir", "--no-dynamic-grammars", "--on-missing-grammar"])
                        " (" code(["KIBAN_GRAMMAR_DIR", "KIBAN_ON_MISSING_GRAMMAR"]) ")."
                    }
                    li {
                        "Manual CLI runs load declared grammars directly unless "
                        code("--no-dynamic-grammars")
                        " is set. Inside " code("kiban lsp")
                        ", untrusted repos skip all native loads until "
                        code("kiban trust") " runs."
                    }
                }
            }
        }
    }
}

/// Returns command metadata, safety hints, and error kinds for `kiban`.
pub(super) fn command_meta() -> Vec<CommandMeta> {
    let usage = ErrorKindDoc::new("usage", 2, "Invalid CLI arguments, profile, or selector");
    let runtime = ErrorKindDoc::new(
        "runtime",
        1,
        "Config, rule evaluation, hook, or I/O failure",
    );

    let mut metas = vec![
        CommandMeta::new(["check"])
            .hints(CommandHints::new().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["fix"])
            .hints(CommandHints::new().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["commit-msg"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["hook", "head"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().read_only().idempotent())
            .error(runtime.clone()),
        CommandMeta::new(["hook", "pushed"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().read_only().idempotent())
            .error(runtime.clone()),
        CommandMeta::new(["hook", "lockfile"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().read_only().idempotent())
            .error(runtime.clone()),
        CommandMeta::new(["ide", "setup"])
            .hints(CommandHints::new().idempotent())
            .error(runtime.clone()),
        CommandMeta::new(["lsp"])
            .expose(Exposure::default().hide_from_mcp())
            .error(runtime.clone()),
        CommandMeta::new(["mcp"])
            .expose(Exposure::default().hide_from_mcp())
            .error(runtime.clone()),
        CommandMeta::new(["plan"])
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone())
            .as_resource(),
        CommandMeta::new(["trust"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["check-size"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
    ];
    metas.extend(analysis_and_refactor_metas(&usage, &runtime));
    metas
}

fn analysis_and_refactor_metas(usage: &ErrorKindDoc, runtime: &ErrorKindDoc) -> Vec<CommandMeta> {
    vec![
        CommandMeta::new(["map"])
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["preflight"])
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["search"])
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["rewrite"])
            .hints(CommandHints::new().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["arch"])
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["arch", "dsm"])
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["refactor"])
            .hints(CommandHints::new().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["refactor", "extract-file"])
            .hints(CommandHints::new().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["ast"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["test-rule"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
        CommandMeta::new(["luau-api"])
            .expose(Exposure::default().hide_from_mcp())
            .hints(CommandHints::new().read_only().idempotent())
            .error(usage.clone())
            .error(runtime.clone()),
    ]
}
