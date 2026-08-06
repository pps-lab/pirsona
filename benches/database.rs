//! Benchmarks for time it takes to maintain the database. These include (for various database heights)
//! - Time to add a credential to the database (without rescaling)
//! - Time to remove a credential from the database
//! - Time to rescale database to be twice as large (not including coloring time; this is counted in the tree_pir benchmarks)

use std::time::{Duration, Instant};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use rand::RngExt;
use zk_passkeys::server::{Server};
use zk_passkeys::keyword_pir::{CredentialId, PublicKey};

const TEST_RANGE: [usize; 1] = [20];

/// Inserting a credential, without rescaling.
/// Assumes the size of the database is large enough that criterion won't insert more items than can fit in the database
pub fn insert_credential(c: &mut Criterion) {
    for height in TEST_RANGE {
        let mut server: Server = Server::new(height);
        let mut rng = rand::rng();

        c.bench_function(&format!("database insertion height {}", height), |b| {
            b.iter_batched(|| {
                let cred_id: CredentialId = Vec::from(rng.random::<[u8; 64]>());
                let public_key: PublicKey = rng.random();
                (cred_id, public_key)
            },
            |(cred_id, public_key)|  server.add_user(cred_id, public_key),
            BatchSize::SmallInput
            )
        });
    }
}

pub fn remove_credential(c: &mut Criterion) {
    for height in TEST_RANGE {
        let max_idx = 1 << height;
        
        let mut rng = rand::rng();
        let mut users :Vec<(CredentialId, PublicKey)> = Vec::with_capacity(max_idx);
        for _ in 0..max_idx {
            users.push((
                Vec::from(rng.random::<[u8; 64]>()),
                rng.random()
            ));
        }

        let mut server = Server::from_creds(users.clone());

        c.bench_function(&format!("database removal height {}", height), |b| {
            b.iter_batched(
                 || {
                    let idx = fastrand::usize(0..users.len());
                    let (cred_id, _) = users.swap_remove(idx);
                    cred_id
                }, 
                |cred_id| {
                    server.remove(&cred_id);
                }, BatchSize::PerIteration);
        });

    }
}

pub fn rescale_database(c: &mut Criterion) {
    for height in TEST_RANGE {
        let max_idx = 1 << height;
        let mut rng = rand::rng();

        c.bench_function(&format!("database rescaling height {}", height), |b| {
            b.iter_batched(
                || {
                    let db = Server::random_db(max_idx);
                    let public_key: PublicKey = rng.random();
                    let cred_id: CredentialId = Vec::from(rng.random::<[u8; 64]>());
                    (db, public_key, cred_id)
                },
                |(mut db, public_key, cred_id)| {
                    db.add_user(cred_id, public_key);
                },
                criterion::BatchSize::PerIteration,
            )
        });
    }
}

criterion_group!(
    name=mutation_benches;
    config = Criterion::default();
    targets = insert_credential, remove_credential
);

// Creating the new databases takes long enough that we perform fewer iterations
criterion_group!(
    name=rescaling_bench;
    config = Criterion::default().sample_size(10);
    targets = rescale_database
);

criterion_main!(mutation_benches, rescaling_bench);
