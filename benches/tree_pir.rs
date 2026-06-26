use zk_passkeys::tree_pir::server::*;
use zk_passkeys::tree_pir::client::get_sub_indices;
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use pprof::criterion::{Output, PProfProfiler};

pub fn server_side_coloring_comparison(c: &mut Criterion) {
    // Benchmarks on databases of various sizes
    for h in (10..21).step_by(2) {
        // Compares the two implementations of TreePIR's indexing
        let mut group = c.benchmark_group(format!("Server Coloring Comparison Height {}", h));

        group.bench_function(
            "with sorting",
             |b| b.iter(|| get_tree_coloring_original(black_box(h)))
        );

        group.bench_function(
            "with optimized sorting step", 
            |b| b.iter(|| get_tree_coloring(black_box(h)))
        );
        
        group.finish();
    }
}

/// Note: Function should has the slowest performance on the rightmost leaf, so we only benchmark that.
pub fn client_side_coloring(c: &mut Criterion){
    for h in (10..31).step_by(2) {
        c.bench_function(
            format!("Client-Side Coloring Height {}", h).as_str(), 
            |b| b.iter(|| get_sub_indices(black_box(h),black_box((1 << h) - 1) )));
    }
}

criterion_group!(
    name=benches;
    config = Criterion::default()
        .with_profiler(PProfProfiler::new(100000, Output::Flamegraph(None)));
    targets = server_side_coloring_comparison, client_side_coloring
);
criterion_main!(benches);