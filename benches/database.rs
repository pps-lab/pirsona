//! Benchmarks for time it takes to maintain the database. These include (for various database heights)
//! - Time to add a credential to a full database with one free leaf (without rescaling)
//! - Time to remove a credential from a full database
//! - Time to rescale a full database to one twice as large (one tree level higher)
//! - Time to hash the credentials of a rescaled database into its new cuckoo table, the
//!   sequential part of rescaling

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::cell::RefCell;
use std::collections::HashSet;
use pirsona::config::PirConfig;
use pirsona::cuckoo::CuckooTable;
use pirsona::database::{Entry, PirDatabase, SyntheticFill};
use pirsona::synthetic;

// Height 19 is included so Pirsona can be compared against the Zcash
// nullifier-PIR deployment at the depth it evaluates at (see zcash-pir/).
const MUTATION_TEST_RANGE: [u8; 6] = [19, 20, 22, 24, 26, 28];
const RESCALING_SMALL_TEST_RANGE: [u8; 3] = [20, 22, 24];
const RESCALING_LARGE_TEST_RANGE: [u8; 2] = [26, 28];

/// Heights to sweep, overridable so a run can be narrowed without editing.
///
/// This matters more here than a name filter does. Every height in the list
/// pays its setup cost inside the loop body, before Criterion's filter is
/// consulted: `mutate_credentials` builds a full 2^h database and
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

/// Removal has its own knob so a sweep can time insertion alone (set this to empty). Both run on
/// one full 2^h database per height, built once for the two of them.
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

/// A database with every leaf of a tree of this height occupied. The generated credentials stand
/// in for real ones, so the database keeps no second tree over the real credentials alone (a
/// filled database otherwise updates it on every insertion of a real credential, which a database
/// of real credentials does not have).
fn full_database(height: u8) -> PirDatabase {
    let cfg = config(height);
    let fill = SyntheticFill { target: cfg.leaves() as u64, seed: synthetic::DEFAULT_SEED };
    PirDatabase::from_entries_with_fill(cfg, std::iter::empty(), Some(fill)).unwrap().without_real_tree()
}

/// Inserting and removing a credential, on one full database per height.
///
/// Insertion: a random leaf of the full database is freed (not timed) and a new credential is
/// inserted there, so every insertion goes into a database holding 2^h - 1 credentials, with the
/// keyword table at the load it has when the tree is full. No rescaling. The database is full
/// again afterwards.
///
/// Removal: a random credential of the full database is removed; no leaf is removed twice.
pub fn mutate_credentials(c: &mut Criterion) {
    let (insertion, removal) = (mutation_heights(), removal_heights());
    let mut heights: Vec<u8> = insertion.iter().chain(&removal).copied().collect();
    heights.sort_unstable();
    heights.dedup();

    for height in heights {
        println!("Building a full database of height {}", height);
        let mut db = full_database(height);
        let leaves = db.cfg().leaves();

        if insertion.contains(&height) {
            println!("Benchmarking insertions for height {}", height);
            // The setup and the timed routine both change the database, one after the other.
            let cell = RefCell::new(&mut db);
            c.bench_function(&format!("database insertion height {}", height), |b| {
                b.iter_batched(
                    || {
                        let leaf = fastrand::u32(..leaves);
                        assert!(cell.borrow_mut().remove(leaf).unwrap());
                        random_entry(leaf)
                    },
                    |entry| cell.borrow_mut().upsert(entry).unwrap(),
                    BatchSize::PerIteration,
                )
            });
        }

        if removal.contains(&height) {
            println!("Benchmarking removals for height {}", height);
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
    targets = mutate_credentials, rescale_database_small
);

// Creating the new databases (slow)
criterion_group!(
    name=expensive_benches;
    config = twenty_runs();
    targets = hash_table, rescale_database_large
);

criterion_main!(expensive_benches, mutation_benches);