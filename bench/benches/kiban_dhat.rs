//! Valgrind DHAT heap benchmarks for `kiban`.

use std::hint::black_box;

use gungraun::{LibraryBenchmarkConfig, Tool, library_benchmark, library_benchmark_group, main};
use kiban_bench::{
    DuplicatesCorpus, EngineCorpus, run_duplicates, run_engine_check, setup_duplicates_corpus,
    setup_engine_corpus,
};

fn drop_duplicates(result: (DuplicatesCorpus, usize)) {
    drop(black_box(result));
}

fn drop_engine(result: (EngineCorpus, usize)) {
    drop(black_box(result));
}

#[library_benchmark(setup = setup_duplicates_corpus, teardown = drop_duplicates)]
fn duplicates_heap(corpus: DuplicatesCorpus) -> (DuplicatesCorpus, usize) {
    let count = black_box(run_duplicates(black_box(&corpus)));
    (corpus, count)
}

#[library_benchmark(setup = setup_engine_corpus, teardown = drop_engine)]
#[bench::warm(true)]
fn engine_warm_heap(corpus: EngineCorpus) -> (EngineCorpus, usize) {
    let count = black_box(run_engine_check(black_box(&corpus), true));
    (corpus, count)
}

library_benchmark_group!(
    name = kiban_dhat_group,
    benchmarks = [duplicates_heap, engine_warm_heap]
);

main!(
    config = LibraryBenchmarkConfig::default().default_tool(Tool::DHAT),
    library_benchmark_groups = kiban_dhat_group
);
