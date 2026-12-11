//! Benchmarks each phase of one presence check's retrieval: the client's Spiral key generation,
//! then the keyword-PIR round (credential id to leaf index and public key) and the TreePIR round
//! (leaf index to Merkle path), each split into the client's query, the server's evaluation and
//! the client's decoding. The database is a full tree of 2^height credentials: one with a real
//! P-256 key, which the check retrieves, and a synthetic fill for the rest.
//!
//! The server side is timed as the service runs it, from request bytes to response bytes. The
//! keyword round carries the client's public parameters and includes deserializing them; the
//! TreePIR round reuses them.

// The allocator of the PIR service (e2e/pir/server/src/main.rs). An evaluation allocates large
// temporary buffers on every core; glibc's malloc returns them to the system and faults fresh
// pages in on the next query, which made the evaluation at 2^28 slower than the service, and by
// a varying amount.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use p256::ecdsa::SigningKey;
use pirsona::client::Client;
use pirsona::config::PirConfig;
use pirsona::database::{Entry, PirDatabase, SyntheticFill};
use pirsona::merkle::{DenseMerkleTree, leaf_hash};
use pirsona::{synthetic, wire};

const TEST_HEIGHT_RANGE: [u8; 5] = [20, 22, 24, 26, 28];

/// Heights to benchmark. Defaults to `TEST_HEIGHT_RANGE`; override with e.g.
/// `PIR_BENCH_HEIGHTS="24 26"`.
fn bench_heights() -> Vec<u8> {
    match std::env::var("PIR_BENCH_HEIGHTS") {
        Ok(spec) => {
            let heights: Vec<u8> = spec.split_whitespace().filter_map(|h| h.trim().parse().ok()).collect();
            assert!(!heights.is_empty(), "PIR_BENCH_HEIGHTS was set to {spec:?} but parsed to no heights");
            heights
        }
        Err(_) => TEST_HEIGHT_RANGE.to_vec(),
    }
}

fn end_to_end_protocol(c: &mut Criterion) {
    let cores = rayon::current_num_threads();

    for height in bench_heights() {
        let cfg = PirConfig::for_height(height).expect("no parameters for this height");

        // The credential the check retrieves, at a random leaf of an otherwise synthetic tree.
        let key = SigningKey::from_bytes(&[7u8; 32].into()).unwrap().verifying_key().to_encoded_point(false);
        let (x, y): ([u8; 32], [u8; 32]) = (key.x().unwrap()[..].try_into().unwrap(), key.y().unwrap()[..].try_into().unwrap());
        let leaf = fastrand::u32(..cfg.leaves());
        let cred_id = b"the credential the benchmark retrieves".to_vec();
        let wanted = Entry { leaf_index: leaf, credential_id: cred_id.clone(), key: Some((x, y)) };
        let fill = SyntheticFill { target: cfg.leaves() as u64, seed: synthetic::DEFAULT_SEED };
        let db = PirDatabase::from_entries_with_fill(cfg, [wanted], Some(fill)).unwrap();
        assert_eq!(db.leaf_count(), cfg.leaves() as usize);

        let mut group = c.benchmark_group(format!("full_protocol_h_{height}_c_{cores}"));

        group.bench_function("pub_param_generation", |b| {
            b.iter(|| Client::new(height).unwrap());
        });

        group.bench_function("kpir_query_generation", |b| {
            b.iter_batched(
                || Client::new(height).unwrap(),
                |mut client| client.lookup_request(black_box(&cred_id), true),
                BatchSize::LargeInput,
            )
        });

        // Reuse one query for server evaluation so query generation is not timed again.
        let mut client = Client::new(height).unwrap();
        let kpir_query = client.lookup_request(&cred_id, true);
        let evaluate_kpir = |request: &[u8]| {
            let request = wire::decode_lookup_request(cfg, request).unwrap();
            let pub_params = db.deserialize_pub_params(request.pub_params.as_ref().unwrap());
            wire::encode_lookup_response(height, &db.lookup(&pub_params, &request), cfg.cuckoo.entry_bytes())
        };
        group.bench_function("kpir_server_evaluation", |b| b.iter(|| black_box(evaluate_kpir(black_box(&kpir_query)))));

        let kpir_response = evaluate_kpir(&kpir_query);
        group.bench_function("kpir_response_processing", |b| {
            b.iter(|| black_box(client.finish_lookup(black_box(&kpir_response)).unwrap()))
        });

        // The real client picks its candidate by verifying the passkey signature; here the key
        // is known.
        let candidates = client.finish_lookup(&kpir_response).unwrap();
        let found = candidates
            .into_iter()
            .find(|c| c.leaf == leaf && (c.x, c.y) == (x, y))
            .expect("the keyword round did not return the requested credential");

        group.bench_function("treepir_query_generation", |b| {
            b.iter(|| client.path_request(black_box(found.leaf), false).unwrap())
        });

        // The service keeps a client's public parameters from the keyword round to this one.
        let pub_params = {
            let request = wire::decode_lookup_request(cfg, &kpir_query).unwrap();
            db.deserialize_pub_params(request.pub_params.as_ref().unwrap())
        };
        let treepir_query = client.path_request(found.leaf, false).unwrap();
        let evaluate_treepir = |request: &[u8]| {
            let request = wire::decode_path_request(cfg, request).unwrap();
            wire::encode_path_response(height, &db.path(&pub_params, &request))
        };
        group.bench_function("treepir_server_evaluation", |b| {
            b.iter(|| black_box(evaluate_treepir(black_box(&treepir_query))))
        });

        let treepir_response = evaluate_treepir(&treepir_query);
        group.bench_function("treepir_response_processing", |b| {
            b.iter(|| black_box(client.finish_path(black_box(&treepir_response)).unwrap()))
        });

        let path = client.finish_path(&treepir_response).unwrap();
        let leaf_hash = leaf_hash(&x, &y).unwrap();
        assert_eq!(path.root, db.root());
        assert_eq!(DenseMerkleTree::root_from_path(height, leaf, &leaf_hash, &path.elements), db.root());
        group.finish();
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
    name = server_benches;
    config = twenty_runs();
    targets = end_to_end_protocol
);
criterion_main!(server_benches);
