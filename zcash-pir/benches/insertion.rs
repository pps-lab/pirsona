//! **Primary result**: what one insertion costs the Zcash nullifier-PIR
//! architecture, against Pirsona's incremental `Server::add_user`.
//!
//! The ZIP draft lists incremental updates as a non-requirement and the shipped
//! code has no insert path, so admitting a single nullifier means rebuilding
//! the snapshot: re-sort, re-derive every punctured range, recommit every leaf,
//! rebuild the tree, re-export both tiers, and re-run the YPIR precomputation.
//! Each of those stages is timed separately here so the breakdown is visible.
//!
//! `row_local_update` is the counterfactual: the cost if only the rows an
//! insertion actually touches were rebuilt. It is a lower bound, not an
//! implementation — see `snapshot::row_local_update` for what it excludes.

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};

use zcash_pir::comms::optimal_split;
use zcash_pir::export::{export_tier0, export_tier1};
use zcash_pir::imt::precompute_empty_hashes;
use zcash_pir::snapshot::{row_local_update, Occupancy, Snapshot};
use zcash_pir::tiers::{TierSplit, CIRCUIT_DEPTH};
use zcash_pir::ypir::{
    encode_row, params_for_split, Tier1Server, Word, DEPLOYED_POLY_LEN,
};

/// Tree heights to sweep.
///
/// Defaults to what fits on a workstation. The full paper sweep is
/// `19 20 22 24 26 28`; depth 26 needs roughly 24 GB and depth 28 roughly
/// 96 GB, so run those on the large instance. Override without editing:
///
/// ```text
/// ZCASH_PIR_HEIGHTS="19 20 22 24 26 28" cargo bench --bench insertion
/// ```
const DEFAULT_HEIGHTS: [usize; 3] = [19, 20, 22];

fn heights() -> Vec<usize> {
    match std::env::var("ZCASH_PIR_HEIGHTS") {
        Ok(spec) => spec
            .split_whitespace()
            .map(|h| h.parse().expect("ZCASH_PIR_HEIGHTS must be whitespace-separated integers"))
            .collect(),
        Err(_) => DEFAULT_HEIGHTS.to_vec(),
    }
}

/// Times each stage of the rebuild an insertion forces.
fn rebuild_stages(c: &mut Criterion) {
    for height in heights() {
        let split = optimal_split(height, DEPLOYED_POLY_LEN);
        let occupancy = Occupancy::full(&split);
        bench_stages(c, split, occupancy, &format!("height {height}"));
    }
}

/// The deployed depth-19 tree at its real occupancy.
///
/// Ironwood holds ~31,000 nullifiers against a 524,288-leaf capacity. Stages
/// that scale with occupancy collapse; stages that scale with capacity do not.
/// Reporting only one of these numbers would mislead in either direction.
fn deployed_occupancy(c: &mut Criterion) {
    let split = TierSplit::derive(19, 12);
    bench_stages(c, split, Occupancy::ironwood(), "height 19 ironwood");
}

fn bench_stages(c: &mut Criterion, split: TierSplit, occupancy: Occupancy, label: &str) {
    let empty = precompute_empty_hashes(CIRCUIT_DEPTH);
    let nullifiers = Snapshot::nullifiers_for(occupancy);
    let ranges = Snapshot::stage_ranges(&nullifiers);
    let leaves = Snapshot::stage_leaves(&ranges);
    let (_root, levels) = Snapshot::stage_levels(leaves.clone(), &empty, &split);

    let mut group = c.benchmark_group(format!("zcash pir rebuild {label}"));

    group.bench_function("ranges_rebuild", |b| {
        b.iter(|| Snapshot::stage_ranges(&nullifiers))
    });

    group.bench_function("ranges_commit", |b| {
        b.iter(|| Snapshot::stage_leaves(&ranges))
    });

    // `stage_levels` consumes its leaves, so criterion clones them untimed.
    group.bench_function("tree_rebuild", |b| {
        b.iter_batched(
            || leaves.clone(),
            |leaves| Snapshot::stage_levels(leaves, &empty, &split),
            BatchSize::LargeInput,
        )
    });

    group.bench_function("tier0_export", |b| {
        b.iter(|| export_tier0(&levels, &ranges, &empty, &split))
    });

    group.bench_function("tier1_export", |b| {
        b.iter(|| export_tier1(&ranges, &split))
    });

    group.finish();
}

/// The YPIR offline precomputation: `H = A * DB` plus the packing
/// precomputation. This is the dominant term, and it scales with the Tier 1
/// database size, which is capacity-driven and so does not benefit from a
/// sparsely populated tree.
fn ypir_setup(c: &mut Criterion) {
    for height in heights() {
        let split = optimal_split(height, DEPLOYED_POLY_LEN);
        let params = params_for_split(&split, DEPLOYED_POLY_LEN);

        let mut group = c.benchmark_group(format!("zcash pir ypir height {height}"));

        // Encoding rows into 14-bit plaintext words is part of loading a new
        // snapshot, so it is reported separately rather than hidden.
        let ranges = Snapshot::stage_ranges(&Snapshot::nullifiers_for(Occupancy::full(&split)));
        let tier1 = export_tier1(&ranges, &split);
        group.bench_function("tier1_encode", |b| {
            b.iter(|| {
                tier1
                    .iter()
                    .map(|row| encode_row(row, &params))
                    .collect::<Vec<Vec<Word>>>()
            })
        });
        drop(tier1);

        let server = Tier1Server::load_random(&params);
        group.bench_function("setup", |b| b.iter(|| server.precompute(None)));
        group.finish();

        // Loaded databases are large; release before the next height.
        drop(server);
    }
}

/// The counterfactual lower bound: rebuild only what an insertion touches.
fn minimal_update(c: &mut Criterion) {
    for height in heights() {
        let split = optimal_split(height, DEPLOYED_POLY_LEN);
        let snapshot = Snapshot::build(split, Occupancy::full(&split));

        c.bench_function(&format!("zcash pir row_local_update height {height}"), |b| {
            b.iter(|| row_local_update(&snapshot, fastrand::usize(0..snapshot.ranges.len())))
        });
    }
}

/// Every benchmark is timed exactly SAMPLES times, once per sample (after one untimed warm-up
/// run): with targets this short, criterion takes flat sampling with one iteration per sample,
/// instead of its default of 55 to 210 iterations for a slow benchmark.
const SAMPLES: usize = 20;
fn twenty_runs() -> Criterion {
    Criterion::default()
        .sample_size(SAMPLES)
        .warm_up_time(std::time::Duration::from_millis(1))
        .measurement_time(std::time::Duration::from_millis(1))
}

criterion_group!(
    name = insertion_benches;
    config = twenty_runs();
    targets = rebuild_stages, deployed_occupancy, minimal_update, ypir_setup
);
criterion_main!(insertion_benches);
