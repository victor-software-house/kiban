//! Counts heap calls on hot paths during tests.
//!
//! Runs on macOS and Linux with no Valgrind tool.
//! A small wrapper around [`System`] counts each call.

#![allow(
    missing_docs,
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "harness = false allocation gate prints concise pass/fail diagnostics"
)]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    collections::BTreeMap,
    env,
    hint::black_box,
    process::ExitCode,
};

use kiban::{
    core::{
        cache::{DuplicateFragment, EvalCache},
        diagnostic::Span,
    },
    syntax::lang::Language,
};
use kiban_duplicates::{DuplicateConfig, detect_duplicates, profile_for};

struct CountingAllocator;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

#[expect(
    unsafe_code,
    reason = "delegates GlobalAlloc straight to std::alloc::System while counting on the current thread"
)]
// Safety: forwards each call straight to `System` with no change to layout or
// memory rules.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING.with(|active| {
            if active.get() {
                ALLOCATIONS.with(|count| count.set(count.get().saturating_add(1)));
            }
        });
        // Safety: forwards unchanged layout directly to the system allocator.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // Safety: forwards unchanged pointer and layout directly to System.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        COUNTING.with(|active| {
            if active.get() {
                ALLOCATIONS.with(|count| count.set(count.get().saturating_add(1)));
            }
        });
        // Safety: forwards unchanged pointer, layout, and new_size directly to
        // System.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn count_allocs<T>(f: impl FnOnce() -> T) -> (usize, T) {
    ALLOCATIONS.with(|count| count.set(0));
    COUNTING.with(|active| active.set(true));
    let out = f();
    COUNTING.with(|active| active.set(false));
    let n = ALLOCATIONS.with(Cell::get);
    (n, out)
}

fn check_warm_cache_lookup_allocates_nothing() -> Result<(), String> {
    let mut cache = EvalCache::new("alloc-digest");
    cache.record_full(
        "src/lib.rs".to_owned(),
        "hash-1".to_owned(),
        Vec::new(),
        None,
        None,
    );

    let (allocs, view) = count_allocs(|| black_box(cache.lookup_full("src/lib.rs", "hash-1")));
    match (view, allocs) {
        (None, _) => Err("expected warm EvalCache::lookup_full hit".to_owned()),
        (Some(_), 0) => Ok(()),
        (Some(_), n) => Err(format!(
            "warm EvalCache::lookup_full allocated {n} times (expected 0)"
        )),
    }
}

fn check_profile_lookup_allocates_nothing() -> Result<(), String> {
    let languages = [
        Language::Rust,
        Language::TypeScript,
        Language::Tsx,
        Language::Go,
        Language::Python,
        Language::Swift,
        Language::Bash,
        Language::Nix,
        Language::Luau,
        Language::Toml,
        Language::Yaml,
    ];
    let (allocs, found) = count_allocs(|| {
        languages
            .iter()
            .filter(|&&lang| black_box(profile_for(lang)).is_some())
            .count()
    });
    match (found, allocs) {
        (n, _) if n != 9 => Err(format!("expected 9 code language profiles, found {n}")),
        (_, 0) => Ok(()),
        (_, n) => Err(format!("profile_for allocated {n} times (expected 0)")),
    }
}

fn check_duplicate_index_bounded_allocations() -> Result<(), String> {
    let config = DuplicateConfig::default();
    let baseline = BTreeMap::new();
    let owned: Vec<(String, Vec<DuplicateFragment>)> = (0..50_usize)
        .map(|i| {
            let frags = (0..4_usize)
                .map(|j| DuplicateFragment {
                    language: "rust".to_owned(),
                    digest: format!("uniq-{i:04}-{j:04}"),
                    span: Span {
                        line: j * 10 + 1,
                        column: 1,
                        end_line: j * 10 + 8,
                        end_column: 1,
                        byte_start: 0,
                        byte_end: 0,
                    },
                    tokens: 30,
                    lines: 8,
                    tier: 1,
                    scope: None,
                    is_exported: false,
                    ast_shape: 0,
                    subtree_hashes: Vec::new(),
                    stmt_hashes: Vec::new(),
                    stmt_weights: Vec::new(),
                })
                .collect();
            (format!("src/file_{i}.rs"), frags)
        })
        .collect();
    let borrowed: Vec<(&str, &[DuplicateFragment])> = owned
        .iter()
        .map(|(path, frags)| (path.as_str(), frags.as_slice()))
        .collect();

    let (allocs, diags) = count_allocs(|| detect_duplicates(&borrowed, &config, &baseline));
    let max_allocs = 64;
    if !diags.is_empty() {
        Err(format!(
            "expected 0 diagnostics on unique corpus, got {}",
            diags.len()
        ))
    } else if allocs > max_allocs {
        Err(format!(
            "detect_duplicates on 200 unique fragments made {allocs} allocations (budget {max_allocs})"
        ))
    } else {
        Ok(())
    }
}

type AllocCheck = (&'static str, fn() -> Result<(), String>);

fn run_harness(checks: &[AllocCheck]) -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let list = args.iter().any(|arg| arg == "--list");
    let ignored = args.iter().any(|arg| arg == "--ignored");
    let exact = args.iter().any(|arg| arg == "--exact");
    let mut filters: Vec<&str> = Vec::new();
    let mut skip_next = false;
    for arg in &args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(
            arg.as_str(),
            "--format" | "--color" | "--test-threads" | "--logfile" | "--skip"
        ) {
            skip_next = true;
            continue;
        }
        if !arg.starts_with('-') {
            filters.push(arg.as_str());
        }
    }
    let selected = |name: &str| {
        filters.is_empty()
            || filters
                .iter()
                .any(|f| if exact { name == *f } else { name.contains(f) })
    };
    match (list, ignored) {
        (true, false) => {
            for (name, _) in checks {
                if selected(name) {
                    println!("{name}: test");
                }
            }
            ExitCode::SUCCESS
        }
        (true | false, true) => ExitCode::SUCCESS,
        (false, false) => {
            let mut failed = false;
            for &(name, check) in checks {
                if !selected(name) {
                    continue;
                }
                match check() {
                    Ok(()) => println!("ok {name}"),
                    Err(msg) => {
                        eprintln!("FAIL {name}: {msg}");
                        failed = true;
                    }
                }
            }
            if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
    }
}

fn main() -> ExitCode {
    let checks: [AllocCheck; 3] = [
        (
            "warm_cache_lookup_zero_alloc",
            check_warm_cache_lookup_allocates_nothing,
        ),
        (
            "profile_lookup_zero_alloc",
            check_profile_lookup_allocates_nothing,
        ),
        (
            "duplicate_index_bounded_alloc",
            check_duplicate_index_bounded_allocations,
        ),
    ];
    run_harness(&checks)
}
