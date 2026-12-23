//! Shared deterministic benchmark corpora for `kiban-bench`.

use std::collections::BTreeMap;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;

use indoc::{formatdoc, indoc};
use kiban_core::cache::{CacheMode, DuplicateFragment, EvalCache};
use kiban_core::diagnostic::Span;
use kiban_core::plan::Plan;
use kiban_duplicates::{DuplicateConfig, detect_duplicates, extract_fragments};
use kiban_engine::engine::{CheckOptions, run_check};
use kiban_engine::files::FileScope;
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;
use tempfile::TempDir;

fn parse_source(lang: Language, source: &[u8]) -> Option<kiban_syntax::Tree> {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).ok()?;
    parser.parse(source, None)
}

/// Parsed multi-language source file ready for clone extraction.
#[derive(Debug)]
pub struct ParsedSource {
    /// Virtual repository-relative file path.
    pub path: String,
    /// Detected language grammar.
    pub lang: Language,
    /// UTF-8 source bytes.
    pub source: Vec<u8>,
    /// Pre-parsed Tree-sitter syntax tree.
    pub tree: kiban_syntax::Tree,
}

/// Multi-file corpus for `kiban-duplicates` benchmarks.
#[derive(Debug)]
pub struct DuplicatesCorpus {
    /// Pre-parsed source files across Rust, TypeScript, Go, and Luau.
    pub files: Vec<ParsedSource>,
    /// Default clone-detection configuration.
    pub config: DuplicateConfig,
}

/// Temporary repository + pre-evaluated plan for `kiban-engine` benchmarks.
#[derive(Debug)]
pub struct EngineCorpus {
    /// Owns the temporary workspace directory until teardown.
    pub dir: TempDir,
    /// Evaluated Luau plan for the workspace.
    pub plan: Plan,
    /// Path to the local incremental cache file.
    pub cache_file: PathBuf,
}

/// Builds a 16-file multi-language parsed corpus for clone-detection benches.
///
/// # Panics
///
/// Panics if a static fixture fails to parse.
#[must_use]
pub fn setup_duplicates_corpus() -> DuplicatesCorpus {
    let samples: [(&str, Language, &str); 4] = [
        (
            "rs",
            Language::Rust,
            indoc! {"
                pub fn process_items(values: &[u32], limit: usize) -> Vec<u32> {
                    let mut out = Vec::new();
                    for &item in values {
                        if item == 0 {
                            continue;
                        }
                        out.push(item.saturating_mul(3).saturating_add(1));
                        if out.len() >= limit {
                            break;
                        }
                    }
                    out
                }
            "},
        ),
        (
            "ts",
            Language::TypeScript,
            indoc! {"
                export function filterItems(items: string[], maxLen: number): string[] {
                  const out: string[] = [];
                  for (const raw of items) {
                    const clean = raw.trim().toLowerCase();
                    if (clean.length === 0) continue;
                    out.push(clean);
                    if (out.length >= maxLen) break;
                  }
                  return out;
                }
            "},
        ),
        (
            "go",
            Language::Go,
            indoc! {"
                package bench

                func SumValues(items []int, factor int) int {
                    total := 0
                    for _, item := range items {
                        if item > 0 {
                            total += item * factor
                        }
                    }
                    return total
                }
            "},
        ),
        (
            "luau",
            Language::Luau,
            indoc! {r#"
                local function collect(items, limit)
                    local out = {}
                    for _, item in ipairs(items) do
                        if item ~= "" then
                            table.insert(out, item)
                        end
                        if #out >= limit then
                            break
                        end
                    end
                    return out
                end
            "#},
        ),
    ];

    let mut files = Vec::with_capacity(16);
    for copy in 0..4_usize {
        for (ext, lang, template) in samples {
            let text = formatdoc! {"
                {template}
                // variant {copy}
            "};
            let source = text.into_bytes();
            let Some(tree) = parse_source(lang, &source) else {
                panic!("failed to parse static {ext} benchmark fixture");
            };
            files.push(ParsedSource {
                path: format!("src/mod_{copy}.{ext}"),
                lang,
                source,
                tree,
            });
        }
    }

    DuplicatesCorpus {
        files,
        config: DuplicateConfig::default(),
    }
}

/// Runs full extraction and cross-file duplicate indexing over `corpus`.
#[must_use]
pub fn run_duplicates(corpus: &DuplicatesCorpus) -> usize {
    let extracted: Vec<(&str, Vec<_>)> = corpus
        .files
        .iter()
        .map(|file| {
            let frags = extract_fragments(
                &file.path,
                file.lang,
                &file.tree,
                &file.source,
                &corpus.config,
            );
            (file.path.as_str(), frags)
        })
        .collect();
    let borrowed: Vec<(&str, &[_])> = extracted
        .iter()
        .map(|(path, frags)| (*path, frags.as_slice()))
        .collect();
    let diags = detect_duplicates(&borrowed, &corpus.config, &BTreeMap::new());
    black_box(diags.len())
}

/// Selects whether engine benchmarks seed and query the evaluation cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheState {
    /// Disable evaluation caching.
    Cold,
    /// Seed and reuse the local evaluation cache.
    Warm,
}

/// Seeds a multi-file Rust workspace for cold or warm `run_check` benchmarks.
///
/// # Panics
///
/// Panics if the temporary workspace cannot be seeded or evaluated.
#[must_use]
pub fn setup_engine_corpus(cache: CacheState) -> EngineCorpus {
    let dir = TempDir::new().unwrap_or_else(|err| panic!("tempdir: {err}"));
    let repo = dir.path().join("repo");
    let src_dir = repo.join("src");
    fs::create_dir_all(&src_dir).unwrap_or_else(|err| panic!("mkdir: {err}"));
    fs::write(repo.join("kiban.luau"), r#"use { "@std/rust" }"#)
        .unwrap_or_else(|err| panic!("write kiban.luau: {err}"));

    for idx in 0..12_usize {
        let body = formatdoc! {"
            pub fn compute_{idx}(input: &[u32]) -> u32 {{
                input.iter().copied().fold({idx}_u32, u32::saturating_add)
            }}
        "};
        fs::write(src_dir.join(format!("part_{idx}.rs")), body)
            .unwrap_or_else(|err| panic!("write source: {err}"));
    }

    let plan = Plan {
        packs: vec!["@std/rust".to_owned()],
        ..Plan::default()
    };
    let cache_file = dir.path().join("eval.json");

    if cache == CacheState::Warm {
        let report = run_check(
            &repo,
            &plan,
            &CheckOptions {
                scope: FileScope::All,
                cache_mode: CacheMode::Enabled,
                cache_file: Some(cache_file.clone()),
                remote_cache: None,
                selectors: Vec::new(),
                ..CheckOptions::default()
            },
        )
        .unwrap_or_else(|err| panic!("warm seed run_check: {err}"));
        black_box(report.diagnostics.len());
    }

    EngineCorpus {
        dir,
        plan,
        cache_file,
    }
}

/// Runs `kiban_engine::engine::run_check` over `corpus` in cold or warm mode.
///
/// # Panics
///
/// Panics if `run_check` returns an error.
#[must_use]
pub fn run_engine_check(corpus: &EngineCorpus, cache: CacheState) -> usize {
    let repo = corpus.dir.path().join("repo");
    let use_cache = cache == CacheState::Warm;
    let report = run_check(
        &repo,
        &corpus.plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: if use_cache { CacheMode::Enabled } else { CacheMode::Disabled },
            cache_file: use_cache.then(|| corpus.cache_file.clone()),
            remote_cache: None,
            selectors: Vec::new(),
            ..CheckOptions::default()
        },
    )
    .unwrap_or_else(|err| panic!("run_check: {err}"));
    black_box(report.diagnostics.len())
}

/// Pre-built fragments for pure-Rust heap runs.
#[derive(Debug)]
pub struct FragmentIndexCorpus {
    /// Synthetic file fragments ready for clone checks.
    pub files: Vec<(String, Vec<DuplicateFragment>)>,
    /// Default clone check config.
    pub config: DuplicateConfig,
}

/// Builds 16 files of synthetic fragments without C grammars.
#[must_use]
pub fn setup_fragment_index_corpus() -> FragmentIndexCorpus {
    let files = (0..16_usize)
        .map(|file_idx| {
            let frags = (0..6_usize)
                .map(|frag_idx| DuplicateFragment {
                    language: "rust".to_owned(),
                    digest: format!("digest-{:02}", (file_idx + frag_idx) % 8),
                    span: Span {
                        line: frag_idx * 10 + 1,
                        column: 1,
                        end_line: frag_idx * 10 + 8,
                        end_column: 1,
                        byte_start: 0,
                        byte_end: 0,
                    },
                    tokens: 40,
                    lines: 8,
                    tier: 1,
                    scope: None,
                    is_exported: false,
                    ast_shape: 0,
                    subtree_hashes: Vec::new(),
                    stmt_hashes: Vec::new(),
                })
                .collect();
            (format!("src/mod_{file_idx}.rs"), frags)
        })
        .collect();
    FragmentIndexCorpus {
        files,
        config: DuplicateConfig::default(),
    }
}

/// Indexes synthetic fragments into duplicate diagnostics.
#[must_use]
pub fn run_fragment_index(corpus: &FragmentIndexCorpus) -> usize {
    let borrowed: Vec<(&str, &[DuplicateFragment])> = corpus
        .files
        .iter()
        .map(|(path, frags)| (path.as_str(), frags.as_slice()))
        .collect();
    let diags = detect_duplicates(&borrowed, &corpus.config, &BTreeMap::new());
    black_box(diags.len())
}

/// Builds a populated evaluation cache for heap profiling.
#[must_use]
pub fn setup_eval_cache() -> EvalCache {
    let mut cache = EvalCache::new("bench-digest-0001");
    for idx in 0..32_usize {
        cache.record(
            format!("src/file_{idx}.rs"),
            format!("blake-{idx:04}"),
            Vec::new(),
        );
    }
    cache
}

/// Round-trips `cache` through signed JSON encoding and decoding.
///
/// # Panics
///
/// Panics if encoding or decoding fails.
#[must_use]
pub fn run_eval_cache_roundtrip(cache: &EvalCache) -> usize {
    let encoded = cache
        .encode_authenticated("bench-secret-key")
        .unwrap_or_else(|err| panic!("encode: {err}"));
    let decoded =
        EvalCache::decode_authenticated(&encoded, "bench-digest-0001", "bench-secret-key")
            .unwrap_or_else(|| panic!("decode failed"));
    black_box(usize::from(
        decoded.lookup("src/file_0.rs", "blake-0000").is_some(),
    ))
}
