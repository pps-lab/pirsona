//! Benchmarks for time it takes to maintain the database. These include (for various database heights)
//! - Time to add a credential to the database (without rescaling)
//! - Time to remove a credential from the database
//! - Time to rescale a full database to one twice as large (one tree level higher)
//! - Time to hash the credentials of a rescaled database into its new cuckoo table, the
//!   sequential part of rescaling

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::collections::HashSet;
use zk_passkeys::config::PirConfig;
use zk_passkeys::cuckoo::CuckooTable;
use zk_passkeys::database::{Entry, PirDatabase, SyntheticFill};
use zk_passkeys::synthetic;

// Height 19 is included so Pirsona can be compared against the Zcash
// nullifier-PIR deployment at the depth it evaluates at (see zcash-pir/).
const MUTATION_TEST_RANGE: [u8; 6] = [19, 20, 22, 24, 26, 28];
const RESCALING_SMALL_TEST_RANGE: [u8; 3] = [20, 22, 24];
const RESCALING_LARGE_TEST_RANGE: [u8; 2] = [26, 28];

/// Heights to sweep, overridable so a run can be narrowed without editing.
///
/// This matters more here than a name filter does. Every height in the list
/// pays its setup cost inside the loop body, before Criterion's filter is
/// consulted: `remove_credential` builds a full 2^h database and
/// `rescale_database` builds a full 2^(h-1) one per sample. Restricting the list is the only way to
/// avoid that work.
///
/// ```text
/// PIR_MUTATION_HEIGHTS="19 20 22 24 26 28" PIR_RESCALING_HEIGHTS="" \
///     cargo bench --bench database
/// ```
///
/// An empty value means no heights, which skips a group entirely.
fn heights_from_env(var: &str, default: &[u8]) -> Vec<u8> {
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

fn mutation_heights() -> Vec<u8> {
    heights_from_env("PIR_MUTATION_HEIGHTS", &MUTATION_TEST_RANGE)
}

/// Removal has its own knob because it is the expensive half of the group:
/// insertion starts from an empty tree, removal builds a full 2^h database
/// first. An insertion-only sweep sets this to empty.
fn removal_heights() -> Vec<u8> {
    heights_from_env("PIR_REMOVAL_HEIGHTS", &MUTATION_TEST_RANGE)
}

fn rescaling_heights_small() -> Vec<u8> {
    heights_from_env("PIR_RESCALING_HEIGHTS_SMALL", &RESCALING_SMALL_TEST_RANGE)
}

fn rescaling_heights_large() -> Vec<u8> {
    heights_from_env("PIR_RESCALING_HEIGHTS_LARGE", &RESCALING_LARGE_TEST_RANGE)
}

fn config(height: u8) -> &'static PirConfig {
    PirConfig::for_height(height).unwrap_or_else(|_| panic!("no parameters for height {height}"))
}

/// A credential with a random id and key for a leaf. The coordinates are random field elements
/// rather than a curve point, which is all the tree and the keyword table look at.
fn random_entry(leaf_index: u32) -> Entry {
    let mut credential_id = vec![0u8; 64];
    let (mut x, mut y) = ([0u8; 32], [0u8; 32]);
    fastrand::fill(&mut credential_id);
    fastrand::fill(&mut x[1..]);
    fastrand::fill(&mut y[1..]);
    Entry { leaf_index, credential_id, key: Some((x, y)) }
}

/// A database with every leaf of a tree of this height occupied.
fn full_database(height: u8) -> PirDatabase {
    let cfg = config(height);
    let fill = SyntheticFill { target: cfg.leaves() as u64, seed: synthetic::DEFAULT_SEED };
    PirDatabase::from_entries_with_fill(cfg, std::iter::empty(), Some(fill)).unwrap()
}

/// Inserting a credential, without rescaling.
/// Assumes the size of the database is large enough that criterion won't insert more items than can fit in the database
pub fn insert_credential(c: &mut Criterion) {
    for height in mutation_heights() {
        println!("Benchmarking insertions for height {}", height);
        let mut db = PirDatabase::empty(config(height));
        let mut next_leaf = 0;

        c.bench_function(&format!("database insertion height {}", height), |b| {
            b.iter_batched(
                || {
                    next_leaf += 1;
                    random_entry(next_leaf - 1)
                },
                |entry| db.upsert(entry).unwrap(),
                BatchSize::SmallInput,
            )
        });
    }
}

pub fn remove_credential(c: &mut Criterion) {
    for height in removal_heights() {
        println!("Benchmarking removals for height {}", height);
        let mut db = full_database(height);
        let leaves = db.cfg().leaves();
        let mut removed = HashSet::new();

        c.bench_function(&format!("database removal height {}", height), |b| {
            b.iter_batched(
                || loop {
                    let leaf = fastrand::u32(..leaves);
                    if removed.insert(leaf) {
                        break leaf;
                    }
                },
                |leaf| assert!(db.remove(leaf).unwrap()),
                BatchSize::PerIteration,
            );
        });
    }
}

/// Measures the cost of rescaling to a database with the given height: a full database one
/// level lower grows by a level. Freeing the grown database is not timed.
pub fn rescale_database(c: &mut Criterion, height: u8) {
    c.bench_function(&format!("database rescaling height {}", height), |b| {
        b.iter_batched(
            || full_database(height - 1),
            |mut db| {
                db.grow().unwrap();
                db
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

/// Measures the cost of hashing the credentials of a full tree one level lower into the cuckoo
/// table of the given height, as rescaling to that height does. Sweeps the rescaling heights.
pub fn hash_table(c: &mut Criterion) {
    let cores = rayon::current_num_threads();
    let mut heights = rescaling_heights_small();
    heights.extend(rescaling_heights_large());

    for height in heights {
        let mut old = CuckooTable::new(config(height - 1).cuckoo);
        old.enable_synthetic(synthetic::DEFAULT_SEED);
        for leaf in 0..1u32 << (height - 1) {
            old.insert_synthetic(leaf, None).unwrap();
        }
        c.bench_function(&format!("hashing_h_{height}_c_{cores}"), |b| {
            b.iter(|| old.rehashed(config(height).cuckoo).unwrap());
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
    targets = hash_table, rescale_database_large
);

criterion_main!(expensive_benches, mutation_benches);