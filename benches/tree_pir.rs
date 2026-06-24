use zk_passkeys::tree_pir::server::*;
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use pprof::criterion::{Output, PProfProfiler};

pub fn server_side_coloring_comparison(c: &mut Criterion) {
    // Benchmarks on databases of various sizes
    for h in (10..21).step_by(2) {
        // Compares the two implementations of TreePIR's indexing
        let mut group = c.benchmark_group(format!("server coloring comparison for height {}", h));

        group.bench_function(
            "with sorting",
             |b| b.iter(|| get_coloring_original(black_box(h)))
        );

        group.bench_function(
            "with optimized sorting step", 
            |b| b.iter(|| get_coloring(black_box(h)))
        );
        
        group.finish();
    }
    // c.bench_function("Server-side coloring testing", |b| b.iter(|| get_coloring_original(black_box(16))));
}

criterion_group!(
    name=benches;
    config = Criterion::default()
        .with_profiler(PProfProfiler::new(100000, Output::Flamegraph(None)));
    targets = server_side_coloring_comparison
);
criterion_main!(benches);