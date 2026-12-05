//! Heap checks for `kiban` under Valgrind.

use std::hint::black_box;

use gungraun::{LibraryBenchmarkConfig, Tool, library_benchmark, library_benchmark_group, main};
use kiban_bench::{
    FragmentIndexCorpus, run_eval_cache_roundtrip, run_fragment_index, setup_eval_cache,
    setup_fragment_index_corpus,
};
use kiban_core::cache::EvalCache;

fn drop_fragments(result: (FragmentIndexCorpus, usize)) {
    drop(black_box(result));
}

fn drop_cache(result: (EvalCache, usize)) {
    drop(black_box(result));
}

#[library_benchmark(setup = setup_fragment_index_corpus, teardown = drop_fragments)]
fn duplicate_index_heap(corpus: FragmentIndexCorpus) -> (FragmentIndexCorpus, usize) {
    let count = black_box(run_fragment_index(black_box(&corpus)));
    (corpus, count)
}

#[library_benchmark(setup = setup_eval_cache, teardown = drop_cache)]
fn eval_cache_roundtrip_heap(cache: EvalCache) -> (EvalCache, usize) {
    let count = black_box(run_eval_cache_roundtrip(black_box(&cache)));
    (cache, count)
}

library_benchmark_group!(
    name = kiban_dhat_group,
    benchmarks = [duplicate_index_heap, eval_cache_roundtrip_heap]
);

main!(
    config = LibraryBenchmarkConfig::default().default_tool(Tool::DHAT),
    library_benchmark_groups = kiban_dhat_group
);
