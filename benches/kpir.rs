//! Benchmarks for keyword PIR requests:
//! - Time to rehash a KPIR table
//! - Time to create and process a Keyword PIR Query, and to decode its response
//! - Time to create and process a Keyword PIR query on a singular sub-table of a database (TODO)
//! - Time to insert/remove from a KPIR database (TODO)

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use rand::RngExt;
use zk_passkeys::client::Client;
use zk_passkeys::keyword_pir::{CredentialId, KeywordPirDatabase};
use zk_passkeys::spiral_db_utils::get_spiral_kpir_params;

const TEST_RANGE: [usize; 1] = [20];

/// Benchmarks the time it takes to rehash and re-NTT form a KPIR database.
fn rehash_kpir_table(c: &mut Criterion) {
    for height in TEST_RANGE {
        let max_idx = 1 << height;

        let mut db = KeywordPirDatabase::random_db(max_idx);

        c.bench_function(&format!("KPIR rehash table height {}", height), |b| {
            b.iter(|| db.rehash_table(height))
        });
    }
}

/// An end-to-end benchmark of the time it takes to make and respond to a Keyword PIR query.
fn keyword_query(c: &mut Criterion) {
    for height in TEST_RANGE {
        let max_idx = 1 << height;
        let db = KeywordPirDatabase::random_db(max_idx);
        let params = get_spiral_kpir_params(height);

        let mut client = Client::init(&params, height);
        let mut group = c.benchmark_group(format!("KPIR query for height {}", height));

        group.bench_function("query_gen", |b| {
            b.iter_batched(
                || Vec::from(rand::rng().random::<[u8; 64]>()),
                |cred_id: CredentialId| client.make_kpir_query(black_box(cred_id)),
                BatchSize::SmallInput,
            )
        });

        group.bench_function("server_eval", |b| {
            b.iter_batched(
                || {
                    let cred_id = Vec::from(rand::rng().random::<[u8; 64]>());
                    client.make_kpir_query(cred_id)
                },
                |query| db.process_query(black_box(&query)),
                BatchSize::LargeInput,
            )
        });

        let cred_id = Vec::from(rand::rng().random::<[u8; 64]>());
        let query = client.make_kpir_query(cred_id);
        let response = db.process_query(&query);
        group.bench_function("decode", |b| {
            b.iter_batched(
                || response.clone(),
                |response| {
                    client.process_kpir_response(response)
                },
                BatchSize::LargeInput
            )
        });
    }
}


criterion_group!(
    name=kpir_benches;
    config = Criterion::default();
    targets = keyword_query
    // targets = rehash_kpir_table, keyword_query
);
criterion_main!(kpir_benches);
