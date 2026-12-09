//! Benchmarks one Spiral query against one sub-database, per tree height: every height has one
//! Spiral parameter set, shared by its keyword-PIR and TreePIR sub-databases.

use criterion::{Criterion, criterion_group, criterion_main};
use spiral_rs::client::Client as SpiralClient;
use zk_passkeys::config::PirConfig;
use zk_passkeys::spiral_db::SpiralDb;

const TEST_HEIGHTS: [u8; 10] = [19, 20, 21, 22, 23, 24, 25, 26, 27, 28];

fn spiral_db_simulation(c: &mut Criterion) {
    for height in TEST_HEIGHTS {
        let cfg = PirConfig::for_height(height).unwrap();
        let params = &cfg.spiral;
        let sub_db = SpiralDb::empty(params);

        let mut group = c.benchmark_group(format!("spiral_sub_database_h_{height}"));

        group.bench_function("client_setup", |b| {
            b.iter(|| {
                let mut client = SpiralClient::init(params);
                client.generate_keys();
            });
        });

        let mut client = SpiralClient::init(params);
        let public_params = client.generate_keys();

        group.bench_function("query_gen", |b| {
            b.iter(|| client.generate_query(0));
        });

        let query = client.generate_query(0);

        group.bench_function("server_eval", |b| b.iter(|| sub_db.answer(params, &public_params, &query)));

        let response = sub_db.answer(params, &public_params, &query);

        group.bench_function("decode", |b| {
            b.iter(|| client.decode_response(&response));
        });
    }
}

criterion_group!(
    name=spiral_benches;
    config = Criterion::default();
    targets = spiral_db_simulation
);
criterion_main!(spiral_benches);
