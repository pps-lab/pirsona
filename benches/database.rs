//! Benchmarks for time it takes to maintain the database. These include (for various database heights)
//! - Time to add a credential to the database (without rescaling)
//! - Time to remove a credential from the database
//! - Time to rescale database to be twice as large (not including coloring time; this is counted in the tree_pir benchmarks)

use criterion::{criterion_group, criterion_main, Criterion};

/// Inserting a credential, without rescaling
pub fn insert_credential(c: &mut Criterion) {
    todo!()
}

pub fn remove_credential(c: &mut Criterion) {
    todo!()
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