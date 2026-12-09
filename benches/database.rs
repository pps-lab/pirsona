//! Benchmarks for time it takes to maintain the database. These include (for various database heights)
//! - Time to add a credential to the database (without rescaling)
//! - Time to remove a credential from the database
//! - Time to rescale database to be twice as large (not including coloring time; this is counted in the tree_pir benchmarks)

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use rand::RngExt;
use rayon::prelude::*;
use zk_passkeys::server::{Server};
use zk_passkeys::keyword_pir::{Credential, CredentialId, CuckooHashTable, PublicKey, get_cuckoo_params};

// Height 19 is included so Pirsona can be compared against the Zcash
// nullifier-PIR deployment at the depth it evaluates at (see zcash-pir/).
const MUTATION_TEST_RANGE: [usize; 6] = [19, 20, 22, 24, 26, 28];
const RESCALING_SMALL_TEST_RANGE: [usize; 3] = [20, 22, 24];
const RESCALING_LARGE_TEST_RANGE: [usize; 2] = [26, 28];

/// Heights to sweep, overridable so a run can be narrowed without editing.
///
/// This matters more here than a name filter does. Every height in the list
/// pays its setup cost inside the loop body, before Criterion's filter is
/// consulted: `remove_credential` builds a full 2^h database and
/// `rescale_database` builds two. Restricting the list is the only way to
/// avoid that work.
///
/// ```text
/// PIR_MUTATION_HEIGHTS="19 20 22 24 26 28" PIR_RESCALING_HEIGHTS="" \
///     cargo bench --bench database
/// ```
///
/// An empty value means no heights, which skips a group entirely.
fn heights_from_env(var: &str, default: &[usize]) -> Vec<usize> {
    match std::env::var(var) {
        Ok(spec) => spec
            .split_whitespace()
            .map(|h| {
                h.parse()
                    .unwrap_or_else(|_| panic!("{var} must be whitespace-separated integers"))
            })
            .collect(),
        Err(_) => default.to_vec(),
    }
}

fn mutation_heights() -> Vec<usize> {
    heights_from_env("PIR_MUTATION_HEIGHTS", &MUTATION_TEST_RANGE)
}

/// Removal has its own knob because it is the expensive half of the group:
/// insertion starts from an empty tree, removal builds a full 2^h database
/// first. An insertion-only sweep sets this to empty.
fn removal_heights() -> Vec<usize> {
    heights_from_env("PIR_REMOVAL_HEIGHTS", &MUTATION_TEST_RANGE)
}

fn rescaling_heights_small() -> Vec<usize> {
    heights_from_env("PIR_RESCALING_HEIGHTS_SMALL", &RESCALING_SMALL_TEST_RANGE)
}

fn rescaling_heights_large() -> Vec<usize> {
    heights_from_env("PIR_RESCALING_HEIGHTS_LARGE", &RESCALING_LARGE_TEST_RANGE)

}

/// Inserting a credential, without rescaling.
/// Assumes the size of the database is large enough that criterion won't insert more items than can fit in the database
pub fn insert_credential(c: &mut Criterion) {
    for height in mutation_heights() {
        println!("Benchmarking insertions for height {}", height);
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
    for height in removal_heights() {
        println!("Benchmarking removals for height {}", height);
        let max_idx = 1 << height;
        
        let mut users: Vec<(CredentialId, PublicKey)> = (0..max_idx)
            .into_par_iter()
            .map_init(rand::rng, |rng, _| {
                (Vec::from(rng.random::<[u8; 64]>()), rng.random())
            })
            .collect();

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

/// Measures the cost of rescaling to a database with the given height
pub fn rescale_database(c: &mut Criterion, height: usize) {
    let max_idx = 1 << (height-1);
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

pub fn rescale_database_small(c: &mut Criterion) {
    for height in rescaling_heights_small() {
        rescale_database(c, height);
    }
}

/// Uses less trials for database
pub fn rescale_database_large(c: &mut Criterion) {
    for height in rescaling_heights_large() {
        rescale_database(c, height);
    }
}

/// Measures the cost of rehashing a cuckoo table corresponding to a database with a given height
pub fn hash_table(c: &mut Criterion) {
    let cores = rayon::current_num_threads();

    for height in [20, 22, 24, 26, 28] {
        c.bench_function(&format!("hashing_h_{height}_c_{cores}"), |b| {
            b.iter_batched(|| {
                let cuckoo_params = get_cuckoo_params(height);

                let credentials: Vec<_> = (0..1 << (height - 1))
                    .into_par_iter()
                    .map_init(rand::rng, |rng, leaf_idx| {
                        Credential::random_with_idx(rng, leaf_idx)
                    })
                    .collect();

                (cuckoo_params, credentials)
            }, |(cuckoo_params, credentials)|{CuckooHashTable::from_creds(cuckoo_params, credentials);}, BatchSize::PerIteration);
        });
    }
}

pub fn hash_individual_insert(c: &mut Criterion) {
    for height in [20, 22, 24, 26, 28] {
        c.bench_function(&format!("old hashing height {height}"), |b| {
            b.iter_batched(|| {
                let cuckoo_params = get_cuckoo_params(height);

                let credentials: Vec<_> = (0..1 << (height - 1))
                    .into_par_iter()
                    .map_init(rand::rng, |rng, leaf_idx| {
                        Credential::random_with_idx(rng, leaf_idx)
                    })
                    .collect();

                (cuckoo_params, credentials)
            }, |(cuckoo_params, mut credentials)|{
                let mut table = CuckooHashTable::new(cuckoo_params);

                for cred in credentials.drain(..) {
                    table.insert(cred);
                }
            }, BatchSize::PerIteration);
        });
    }
}

// Mutation benches (a few ms each)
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
    name=mutation_benches;
    config = twenty_runs();
    targets = insert_credential, remove_credential, rescale_database_small
);

// Creating the new databases (slow)
criterion_group!(
    name=expensive_benches;
    config = twenty_runs();
    targets = hash_table, hash_individual_insert, rescale_database_large
);

criterion_main!(expensive_benches, mutation_benches);