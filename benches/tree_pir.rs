use zk_passkeys::tree_pir::server::*;
use criterion::{black_box, criterion_group, criterion_main, Criterion};

pub fn server_side_coloring_comparison(c: &mut Criterion) {
    // Benchmarks on databases of various sizes
    for h in (20..27).step_by(2) {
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
}

criterion_group!(benches, server_side_coloring_comparison);
criterion_main!(benches);