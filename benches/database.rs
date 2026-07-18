//! Benchmarks for time it takes to maintain the database. These include (for various database heights)
//! - Time to add a credential to the database (without rescaling)
//! - Time to remove a credential from the database
//! - Time to rescale database to be twice as large (not including coloring time; this is counted in the tree_pir benchmarks)

use std::{collections::btree_set::Intersection, time::{Duration, Instant}};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use rand::RngExt;
use zk_passkeys::server::{Credential, Database, PublicKey};

/// Inserting a credential, without rescaling
pub fn insert_credential(c: &mut Criterion) {
    for height in 20..=20 {
        let max_idx = 1 << height;
        let mut db = Database::random_db(max_idx);
        let mut rng = rand::rng();

        c.bench_function(&format!("database insertion height {}", height), |b| 
            b.iter_custom(|iters| {
                let mut setup_time = Duration::ZERO;
                let total_time = Instant::now();

                for _ in 0..iters{
                    let setup_timer = Instant::now();

                    let (cred_id, _) = db.get_cred_mappings().iter().next().unwrap();
                    db.remove(&cred_id.clone());

                    let new_cred_id= Vec::from(rng.random::<[u8; 64]>());
                    let pub_key = rng.random::<PublicKey>();
                    setup_time += setup_timer.elapsed();

                    db.add_user(new_cred_id.clone(), pub_key.clone());
                }

                total_time.elapsed() - setup_time
            }
        ));
    }
    todo!()
}

pub fn remove_credential(c: &mut Criterion) {
    
}

pub fn rescale_database(c: &mut Criterion) {
    todo!()
}

criterion_group!(
    name=database_benches;
    config = Criterion::default();
    targets = insert_credential, remove_credential, rescale_database
);
criterion_main!(database_benches);