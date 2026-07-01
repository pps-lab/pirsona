//! Benchmarks for the server's computation time. These include (for various database heights)
//! - Time to process a TreePIR Query
//! - Time to add a credential to the database (without rescaling)
//! - Time to remove a credential from the database
//! - Time to rescale database to be twice as large (not including coloring time; this is counted in the tree_pir benchmarks)

use criterion::{black_box, criterion_group, criterion_main, Criterion};

pub fn process_treepir_query(c: &mut Criterion) {
    todo!()
}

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
    name=server_benches;
    config = Criterion::default();
    targets = process_treepir_query, insert_credential, remove_credential, rescale_database
);
criterion_main!(server_benches);