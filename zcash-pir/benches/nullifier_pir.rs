//! Per-phase retrieval latency for the Zcash nullifier-PIR architecture.
//!
//! Group naming mirrors `benches/full_protocol.rs` in the root crate
//! (`full_protocol_h_{h}_c_{cores}`) so the two sets of Criterion results line
//! up in the same table.
//!
//! The architectural contrast this measures: Pirsona needs two sequential PIR
//! round trips — keyword PIR to locate the leaf, then TreePIR for the path.
//! Zcash needs one, because the tree is sorted by the lookup key and its top
//! layers are public, so the row is found by plaintext binary search. The cost
//! it pays instead is `subtree_rebuild`: the client hashes an entire subtree
//! back out of the block it retrieved.
//!
//! `tier0_search` is reported but excluded from the steady-state total: the
//! Tier 0 payload is cacheable, so a returning client pays only for the query.

use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion};

use zcash_pir::comms::{comms_raw, optimal_split};
use zcash_pir::export::{find_leaf_in_row, parse_tier1_row, rebuild_subtree_path};
use zcash_pir::imt::{canonicalize, find_punctured_range_for_value};
use zcash_pir::snapshot::{Occupancy, Snapshot};
use zcash_pir::ypir::{
    db_cols, encode_row, params_for_split, Tier1Client, Tier1Server, Word, DEPLOYED_POLY_LEN,
};

const DEFAULT_HEIGHTS: [usize; 5] = [19, 20, 22, 24, 26];

fn heights() -> Vec<usize> {
    match std::env::var("ZCASH_PIR_HEIGHTS") {
        Ok(spec) => spec
            .split_whitespace()
            .map(|h| h.parse().expect("ZCASH_PIR_HEIGHTS must be whitespace-separated integers"))
            .collect(),
        Err(_) => DEFAULT_HEIGHTS.to_vec(),
    }
}

fn retrieval(c: &mut Criterion) {
    let cores = rayon::current_num_threads();

    for height in heights() {
        let split = optimal_split(height, DEPLOYED_POLY_LEN);
        let snapshot = Snapshot::build(split, Occupancy::full(&split));
        let params = params_for_split(&split, DEPLOYED_POLY_LEN);

        // Pick a value that is genuinely absent but provably covered.
        let rng = fastrand::Rng::new();
        let probe = loop {
            let mut candidate = [0u8; 32];
            rng.clone().fill(&mut candidate);
            canonicalize(&mut candidate);
            if snapshot.nullifiers.binary_search(&candidate).is_err()
                && find_punctured_range_for_value(&snapshot.ranges, &candidate).is_some()
            {
                break candidate;
            }
        };
        let row = snapshot
            .tier0
            .row_for_value(&probe)
            .expect("a row covers the probe");

        let cols = db_cols(&params);
        let words: Vec<Word> = snapshot
            .tier1
            .iter()
            .flat_map(|r| encode_row(r, &params))
            .collect();
        assert_eq!(words.len(), snapshot.tier1.len() * cols);

        let server = Tier1Server::load(&params, words.into_iter());
        let offline = server.precompute(None);
        let client = Tier1Client::new(&params);

        let mut group = c.benchmark_group(format!("zcash_pir_h_{height}_c_{cores}"));

        // Step 2: plaintext binary search. No PIR, no server involvement.
        group.bench_function("tier0_search", |b| {
            b.iter(|| snapshot.tier0.row_for_value(black_box(&probe)))
        });

        group.bench_function("ypir_query_gen", |b| {
            b.iter(|| client.query(black_box(row)))
        });

        let query = client.query(row);
        group.bench_function("ypir_server_eval", |b| {
            b.iter(|| {
                server.answer(
                    black_box(query.packed.as_slice()),
                    &offline,
                    query.pack_pub_params.as_slice(),
                    None,
                )
            })
        });

        let response = server.answer(
            query.packed.as_slice(),
            &offline,
            query.pack_pub_params.as_slice(),
            None,
        );
        group.bench_function("ypir_decode", |b| {
            b.iter(|| client.recover_bytes(&query, black_box(&response)))
        });

        // Step 7: the client rebuilds the subtree out of the block it fetched.
        // This is the compute the architecture trades a round trip for.
        let recovered = client.recover_bytes(&query, &response);
        let row_ranges = parse_tier1_row(&recovered, &split);
        let leaf_in_row =
            find_leaf_in_row(&row_ranges, &probe).expect("the decoded row covers the probe");
        group.bench_function("subtree_rebuild", |b| {
            b.iter_batched(
                || row_ranges.clone(),
                |ranges| rebuild_subtree_path(&ranges, leaf_in_row, &split),
                BatchSize::SmallInput,
            )
        });

        group.finish();

        let comms = comms_raw(&split, &params);
        println!(
            "height {height} split {}+{}: tier0 {} B, query {} B, response {} B, steady {} B",
            split.tier0_layers,
            split.tier1_layers,
            comms.tier0_broadcast,
            comms.upload(),
            comms.response,
            comms.steady_state()
        );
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
    name = retrieval_benches;
    config = twenty_runs();
    targets = retrieval
);
criterion_main!(retrieval_benches);
