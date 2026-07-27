//! Benchmarks for the core client and server-side algorithms presented by TreePIR

use rayon::array::IntoIter;
use zk_passkeys::tree_pir::server::*;
use zk_passkeys::tree_pir::client::get_sub_indices;
use criterion::{black_box, criterion_group, criterion_main, Criterion};

const TEST_RANGE: [usize; 6]  = [20, 22, 24, 26, 28, 30];

pub fn server_side_coloring(c: &mut Criterion) {
    // Benchmarks server-side coloring on databases of various sizes
    for h in TEST_RANGE {
        c.bench_function(
            format!("Server Coloring Height {}", h).as_str(), 
            |b| b.iter(|| get_tree_coloring(black_box(h)))
        );
    }
}

/// Note: Function should has the slowest performance on the rightmost leaf, so we only benchmark that.
pub fn client_side_coloring(c: &mut Criterion){
    for h in TEST_RANGE {
        c.bench_function(
            format!("Client-Side Coloring Height {}", h).as_str(), 
            |b| b.iter(|| get_sub_indices(black_box(h),black_box((1 << h) - 1) )));
    }
}

criterion_group!(
    name=tree_pir_benches;
    config = Criterion::default();
    targets = server_side_coloring, client_side_coloring
);
criterion_main!(tree_pir_benches);