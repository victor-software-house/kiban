//! Callgrind instruction and cache benchmarks for `kiban`.

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use kiban_bench::{
    CacheState, DuplicatesCorpus, EngineCorpus, run_duplicates, run_engine_check,
    setup_duplicates_corpus, setup_engine_corpus,
};

fn drop_duplicates(result: (DuplicatesCorpus, usize)) {
    drop(black_box(result));
}

fn drop_engine(result: (EngineCorpus, usize)) {
    drop(black_box(result));
}

#[library_benchmark(setup = setup_duplicates_corpus, teardown = drop_duplicates)]
fn duplicates_extract_and_index(corpus: DuplicatesCorpus) -> (DuplicatesCorpus, usize) {
    let count = black_box(run_duplicates(black_box(&corpus)));
    (corpus, count)
}

#[library_benchmark(setup = setup_engine_corpus, teardown = drop_engine)]
#[bench::cold(CacheState::Cold)]
#[bench::warm(CacheState::Warm)]
fn engine_check(corpus: EngineCorpus) -> (EngineCorpus, usize) {
    let cache = if corpus.cache_file.is_file() { CacheState::Warm } else { CacheState::Cold };
    let count = black_box(run_engine_check(black_box(&corpus), cache));
    (corpus, count)
}

library_benchmark_group!(
    name = kiban_duplicates,
    benchmarks = duplicates_extract_and_index
);
library_benchmark_group!(name = kiban_engine, benchmarks = engine_check);

main!(library_benchmark_groups = [kiban_duplicates, kiban_engine]);
