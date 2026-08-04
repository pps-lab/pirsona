//! Contains utilities and structs to support performing Keyword PIR using cuckoo hashing and Spiral.

use crate::client::{KpirQuery, KpirResponse};
use crate::spiral_db_utils::{SpiralDb, get_spiral_params};
use rustc_hash::FxHasher;
use spiral_rs::arith::log2;
use spiral_rs::{params::Params};
use std::hash::{Hash, Hasher};
use std::mem::{size_of, swap};
use rayon::prelude::*;

//-----------------------------------------
//--------Cuckoo Hashing Parameters--------
//-----------------------------------------

#[derive(Debug)]
pub struct CuckooKpirParams {
    stash_size: usize,
    bucket_size: usize,
    table_size: usize,
    num_tables: usize,
    max_attempts: usize, // Maximum number of replacement attempts before
    cred_id_bits_to_include: usize, // In the code below we assume this is at most 64
    height: usize,
}

/// Bits that need to be put into the Spiral version of a KPIR database
pub type KpirBits = u64;

impl CuckooKpirParams {
    /// Number of bits that will be stored in each keyword PIR entry
    pub fn kpir_entry_bits(&self) -> usize {
        self.height + self.cred_id_bits_to_include
    }

    pub fn bits_per_bucket(&self) -> usize {
        self.bucket_size * self.kpir_entry_bits()
    }

    pub fn bucket_size(&self) -> usize {
        self.bucket_size
    }

    pub fn num_tables(&self) -> usize {
        self.num_tables
    }

    pub fn table_size(&self) -> usize {
        self.table_size
    }
}

const HEIGHT_20_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 49,
    table_size: 1000,
    max_attempts: 100,
    num_tables: 4,
    cred_id_bits_to_include: 5,
    height: 20,
};

pub fn get_cuckoo_params(height: usize) -> CuckooKpirParams {
    match height {
        20 => HEIGHT_20_CUCKOO_PARAMS,
        _ => todo!(),
    }
}

/// Checks that a set of cuckoo and spiral parameters are compatible; that is:
/// - The Spiral params store all elements of the KPIR tables, without much wasted space (tables make up >90% of the spiral database)
///     - Note that buckets must fit within the same PIR item
///     - Note that any two tables must be in separate PIR items
/// - KPIR entries can fit in <=64 bits
/// Panics if the parameters are incompatible.
pub fn compatible_params(cuckoo_params: &CuckooKpirParams, spiral_params: &Params) {
    // Information about spiral databases
    let logp = log2(spiral_params.pt_modulus) as usize;
    let pir_item_size_bits =
        spiral_params.instances * spiral_params.n * spiral_params.n * spiral_params.poly_len * logp;
    let db_size_bits = pir_item_size_bits * spiral_params.num_items();

    // Information about necessities for cuckoo hashing
    let bucket_size_bits = cuckoo_params.kpir_entry_bits() * cuckoo_params.bucket_size;
    let buckets_per_item = pir_item_size_bits / bucket_size_bits;
    let pir_items_per_table =
        (spiral_params.num_items() * buckets_per_item).div_ceil(cuckoo_params.table_size);
    let items_needed = pir_items_per_table * cuckoo_params.num_tables;

    assert!(
        items_needed <= spiral_params.num_items(),
        "Spiral database is too small; {} > {}",
        items_needed,
        spiral_params.num_items()
    );

    let utilized_bits = bucket_size_bits * cuckoo_params.table_size * cuckoo_params.num_tables;
    let utilization = (utilized_bits as f64) / (db_size_bits as f64);
    assert!(
        utilization > 0.9,
        "Utilization is {}/{} = {} < 0.9",
        utilized_bits,
        db_size_bits,
        utilization
    );

    assert!(cuckoo_params.kpir_entry_bits() <= 64);
}

//--------------------------------------
//--------Credential utilities----------
//--------------------------------------

/// Public key is actually only 32 bytes (x-coordinate) + 1 bit (sign of y-coordinate)
pub type PublicKey = [u8; 33];
pub type CredentialId = Vec<u8>;

#[derive(Clone, Debug)]
pub struct Credential {
    leaf_idx: usize,
    public_key: PublicKey,
    cred_id: CredentialId,
}

impl Default for Credential {
    fn default() -> Self {
        Self {
            leaf_idx: Default::default(),
            public_key: [0; size_of::<PublicKey>()],
            cred_id: Default::default(),
        }
    }
}

/// Performs the hash_num-th cuckoo hash of id, which sends id to some number in [0, bound).
/// Hash is slightly biased but this doesn't cause issues in practice
pub fn cuckoo_hash(hash_num: usize, id: &CredentialId, bound: usize) -> usize {
    let mut hasher = FxHasher::default();
    hasher.write_usize(hash_num);
    hasher.write(id);
    let hash = hasher.finish();

    (hash % bound as u64) as usize
}

/// Returns the bits of cred_id that will be put in kpir_bits
pub fn cred_id_bits(cred_id: &CredentialId, params: &CuckooKpirParams) -> usize {
    assert!(params.cred_id_bits_to_include < 64);
    cuckoo_hash(
        usize::MAX,
        cred_id,
        1 << params.cred_id_bits_to_include,
    )
}

impl Credential {
    pub fn new(leaf_idx: usize, public_key: PublicKey, cred_id: CredentialId) -> Self {
        Credential {
            leaf_idx,
            public_key,
            cred_id,
        }
    }

    /// Packs the necessary data of the credential, as
    /// leaf_idx || some bits of the credential ID
    pub fn to_kpir_entry(&self, params: &CuckooKpirParams) -> KpirBits {
        let cred_bits = cred_id_bits(&self.cred_id, params) as KpirBits;
        let leaf_bits_len = params.height;
        let leaf_mask = if leaf_bits_len == 64 {
            KpirBits::MAX
        } else {
            (1u64 << leaf_bits_len) - 1
        };

        assert!(self.leaf_idx as u64 <= leaf_mask);

        ((self.leaf_idx as KpirBits) << params.cred_id_bits_to_include) | cred_bits
    }
}

/// Unpacks the data generated from to_kpir_entry into a tuple of (leaf idx, credential id bits)
pub fn from_kpir_entry(params: &CuckooKpirParams, entry: KpirBits) -> (usize, usize) {
    let cred_bits_mask = if params.cred_id_bits_to_include == 64 {
        KpirBits::MAX
    } else {
        (1u64 << params.cred_id_bits_to_include) - 1
    };

    let cred_bits = (entry & cred_bits_mask) as usize;
    let leaf_idx = (entry >> params.cred_id_bits_to_include) as usize;

    (leaf_idx, cred_bits)
}

/// A single bucket of entries in a cuckoo hashing table
pub type KpirBucket = Vec<Credential>;
/// A single table within a cuckoo hashing database
pub type KpirTable = Vec<KpirBucket>;

#[derive(Debug)]
pub struct CuckooHashTable {
    params: CuckooKpirParams, // Params can never be mutated
    tables: Vec<KpirTable>,
    stash: Vec<Credential>, // Will always check we don't insert more than stash_size credentials into the stash
}

#[derive(Debug)]
/// Used to keep track of which elements in the cuckoo hash table have been modified
pub struct TableUpdate {
    table: usize,
    bucket: usize,
    idx_within_bucket: usize,
    new_value: KpirBits,
}

impl CuckooHashTable {
    pub fn new(params: CuckooKpirParams) -> Self {
        let tables: Vec<KpirTable> =
            vec![
                vec![Vec::with_capacity(params.bucket_size); params.table_size];
                params.num_tables
            ];

        let stash = Vec::with_capacity(params.stash_size);
        Self {
            params,
            tables,
            stash,
        }
    }

    /// Returns the element of the table at the given credential ID
    pub fn get(&self, cred_id: &CredentialId) -> Option<Credential> {
        // First checks tables
        for table in 0..self.params.num_tables {
            let bucket = cuckoo_hash(table, cred_id, self.params.table_size);
            let bucket_vec = &self.tables[table][bucket];

            for item in bucket_vec {
                if &item.cred_id == cred_id {
                    return Some(item.clone());
                }
            }
        }

        // Then checks the stash
        for item in &self.stash {
            if &item.cred_id == cred_id {
                return Some(item.clone());
            }
        }

        None
    }

    /// Returns a list of the table entries that have been updated, so the associated spiral databases can be modified
    pub fn insert(&mut self, mut cred: Credential) -> Vec<TableUpdate> {
        let mut updates = Vec::new();

        // First, attempts to put the item in one of the tables.
        for _ in 0..self.params.max_attempts {
            for table in 0..self.params.num_tables {
                let bucket = cuckoo_hash(table, &cred.cred_id, self.params.table_size);
                let bucket_vec = &mut self.tables[table][bucket];

                if bucket_vec.len() < self.params.bucket_size {
                    // Then we just insert the item into the bucket, and finish
                    updates.push(TableUpdate {
                        table,
                        bucket,
                        idx_within_bucket: bucket_vec.len(),
                        new_value: cred.to_kpir_entry(&self.params),
                    });
                    bucket_vec.push(cred);
                    return updates;
                }
            }

            // If we have not returned, all tables were full, so we pick a random table from which to swap out an element
            let table = fastrand::usize(..self.params.num_tables);
            let bucket = cuckoo_hash(table, &cred.cred_id, self.params.table_size);
            let idx_within_bucket = fastrand::usize(..self.params.bucket_size);
            updates.push(TableUpdate {
                table,
                bucket,
                idx_within_bucket,
                new_value: cred.to_kpir_entry(&self.params),
            });
            swap(
                &mut cred,
                &mut self.tables[table][bucket][idx_within_bucket],
            );
        }

        // If we exceed max attempts, we add the item to the stash.
        // If there isn't any space, something has gone horribly wrong :)
        if self.stash.len() >= self.params.stash_size {
            panic!("Cuckoo hashing table failed")
        }

        self.stash.push(cred);
        return updates;
    }

    /// Returns (index of modified table entry, removed credential)
    /// If the item is in the stash or cannot be found, the index of the modified table entry (the TableUpdate) is None
    /// If the item cannot be found, the removed credential is None
    pub fn remove(&mut self, id: &CredentialId) -> (Option<TableUpdate>, Option<Credential>) {
        // First iterates over tables to see if credential is in any of them
        for table in 0..self.params.num_tables {
            let bucket = cuckoo_hash(table, id, self.params.table_size);

            for idx_within_bucket in 0..self.tables[table][bucket].len() {
                let item = &self.tables[table][bucket][idx_within_bucket];
                if &item.cred_id == id {
                    let item = self.tables[table][bucket].swap_remove(idx_within_bucket);
                    return (
                        Some(TableUpdate {
                            table,
                            bucket,
                            idx_within_bucket,
                            new_value: item.to_kpir_entry(&self.params),
                        }),
                        Some(item),
                    );
                }
            }
        }

        // Then, iterates over the stash to check for credentials
        for stash_idx in 0..self.stash.len() {
            let item = &self.stash[stash_idx];
            if &item.cred_id == id {
                let item = self.stash.swap_remove(stash_idx);
                return (None, Some(item));
            }
        }

        (None, None)
    }

    /// Makes a new table with the new parameters, and re-inserts all elements of the current table into the new table
    pub fn rehash_table(&mut self, new_params: CuckooKpirParams) {
        let mut new_table = CuckooHashTable::new(new_params);

        // Moves table values
        for table in 0..self.params.num_tables {
            for bucket in 0..self.params.table_size {
                self.tables[table][bucket].drain(..).for_each(|cred| {
                    new_table.insert(cred);
                });
            }
        }

        // Moves stash values
        self.stash.drain(..).for_each(|cred| {
            new_table.insert(cred);
        });

        // Assigns new data to self
        self.params = new_table.params;
        self.tables = new_table.tables;
        self.stash = new_table.stash;
    }

    pub fn stash(&self) -> &Vec<Credential> {
        &self.stash
    }

    pub fn tables(&self) -> &Vec<KpirTable> {
        &self.tables
    }
}
pub struct KeywordPirDatabase {
    spiral_params: Params,
    cuckoo_map: CuckooHashTable,
    sub_databases: Vec<SpiralDb>,
}

impl KeywordPirDatabase {
    pub fn new() -> Self {
        todo!()
    }

    /// Generates a random database containing size credentials.
    pub fn random_db(size: usize) -> Self {
        todo!()
    }

    pub fn load_factor(&self) -> f64 {
        todo!()
    }

    /// Generates the sub-databases based on the spiral parameters and the hash tables
    fn gen_sub_databases(&mut self) {
        // Generates the sub-databases in parallel
        let num_tables = self.cuckoo_map.params.num_tables;
        let mut sub_databases: Vec<Option<SpiralDb>> =
            Vec::with_capacity(num_tables);
        for _ in 0..num_tables {
            sub_databases.push(None);
        }

        sub_databases
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, sub_db)| {
                *sub_db = Some(SpiralDb::from_kpir_table(
                    &self.spiral_params,
                    &self.cuckoo_map.params,
                    &self.cuckoo_map.tables[i]
                ))
            });

        self.sub_databases = sub_databases.into_iter().map(Option::unwrap).collect();
    }

    /// Updates the Spiral PIR databases at the given list of updates.
    fn update_pir_databases(&mut self, updates: Vec<TableUpdate>) {
        // TODO: parallelize
        for update in updates {
            self.sub_databases[update.table].set_kpir_item(
                &self.spiral_params,
                &self.cuckoo_map.params, 
                update.bucket,
                update.idx_within_bucket,
                update.new_value
            );
        }
        todo!()
    }

    /// Rescales the table based on the new height of the tree
    pub fn rehash_table(&mut self, new_height: usize) {
        let cuckoo_params = get_cuckoo_params(new_height);
        self.spiral_params = get_spiral_params(new_height);
        compatible_params(&cuckoo_params, &self.spiral_params);

        self.cuckoo_map.rehash_table(cuckoo_params);
        self.gen_sub_databases();
    }

    /// Inserts a user into the hash table, and updates the PIR databases
    pub fn insert_user(&mut self, cred: Credential) {
        let updates = self.cuckoo_map.insert(cred);
        self.update_pir_databases(updates);
    }

    /// If cred_id corresponds to a user, returns the leaf index at which that user was found.
    /// Otherwise, does nothing and returns None
    pub fn remove_user(&mut self, cred_id: &CredentialId) -> Option<usize> {
        let (update_opt, cred_opt) = self.cuckoo_map.remove(cred_id);

        if let Some(update) = update_opt {
            self.update_pir_databases(vec![update]);
        }

        if let Some(cred) = cred_opt {
            Some(cred.leaf_idx)
        } else {
            None
        }
    }

    /// Processes a KPIR query
    pub fn process_query(&self, query: KpirQuery) -> KpirResponse {
        todo!()
    }

    pub fn process_serialized_query(&self, query: Vec<u8>) -> Vec<u8> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use crate::keyword_pir::{
        Credential, CuckooHashTable, CuckooKpirParams, HEIGHT_20_CUCKOO_PARAMS,
    };
    use rand::RngExt;
    use super::*;

    #[test]
    pub fn test_to_from_kpir_bits() {
        let mut rng = rand::rng();

        let cuckoo_params = HEIGHT_20_CUCKOO_PARAMS;
        let cred = Credential {
            cred_id: Vec::from(rng.random::<[u8; 100]>()),
            leaf_idx: fastrand::usize(..1000),
            public_key: rng.random(),
        };

        let kpir_entry = cred.to_kpir_entry(&cuckoo_params);
        let (new_leaf_idx, cred_bits) = from_kpir_entry(&cuckoo_params, kpir_entry);

        assert_eq!(cred_bits, cred_id_bits(&cred.cred_id, &cuckoo_params));
        assert_eq!(new_leaf_idx, cred.leaf_idx);
    }

    #[test]
    pub fn test_cuckoo_table_insertions() {
        let params = CuckooKpirParams {
            stash_size: 5,
            bucket_size: 2,
            table_size: 5,
            num_tables: 3,
            max_attempts: 10,
            cred_id_bits_to_include: 0,
            height: 5,
        };

        let mut table = CuckooHashTable::new(params);

        for i in 0..30 {
            table.insert(Credential {
                leaf_idx: i,
                public_key: [i as u8; 33],
                cred_id: vec![i as u8; 1],
            });
        }

        println!("{:?}", table);
    }
}
