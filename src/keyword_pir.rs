//! Contains utilities and structs to support performing Keyword PIR using cuckoo hashing and Spiral.

use crate::client::{KpirQuery, KpirResponse};
use crate::spiral_db_utils::{SpiralDb, get_spiral_kpir_params};
use rand::RngExt;
use rayon::{join, prelude::*};
use rustc_hash::FxHasher;
use spiral_rs::arith::log2;
use spiral_rs::params::Params;
use std::hash::Hasher;
use std::mem::{size_of, swap};
use std::sync::atomic::{AtomicUsize, Ordering};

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
pub type KpirBits = Vec<u8>;

impl CuckooKpirParams {
    /// Change the table layout while retaining the bucket format and fingerprint size.
    pub fn with_table_layout(mut self, table_size: usize, num_tables: usize) -> Self {
        assert!(table_size > 0 && num_tables > 0);
        self.table_size = table_size;
        self.num_tables = num_tables;
        self
    }

    /// Number of bits that will be stored in each keyword PIR entry
    pub fn kpir_entry_bits(&self) -> usize {
        self.height + self.cred_id_bits_to_include + PUBLIC_KEY_BITS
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

    pub fn stash_size(&self) -> usize {
        self.stash_size
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Returns the index of a specified bucket within the table
    #[inline(always)]
    fn bucket_idx(&self, table: usize, bucket: usize) -> usize {
        self.table_size * table + bucket
    }

    /// Returns the index of an item within the table (used for indexing the atomic usize array)
    #[inline(always)]
    fn item_idx(&self, table: usize, bucket: usize, idx_within_bucket: usize) -> usize {
        self.table_size * self.bucket_size * table
            + self.bucket_size * bucket
            + idx_within_bucket
    }
}

// Added so Pirsona can be measured at the depth the Zcash nullifier-PIR
// deployment evaluates at (see zcash-pir/). Follows the height-20 shape with
// the table halved; these are our choice, not one the original parameter
// search produced.
const HEIGHT_19_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 55,
    table_size: 1 << 10,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 20,
    height: 19,
};

const HEIGHT_20_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 55,
    table_size: 1 << 11,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 20,
    height: 20,
};

const HEIGHT_21_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 54,
    table_size: 1 << 12,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 20,
    height: 21,
};

const HEIGHT_22_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 54,
    table_size: 1 << 13,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 20,
    height: 22,
};

const HEIGHT_23_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 54,
    table_size: 1 << 14,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 20,
    height: 23,
};

const HEIGHT_24_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 54,
    table_size: 1 << 15,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 20,
    height: 24,
};

const HEIGHT_25_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 214,
    table_size: 1 << 14,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 24,
    height: 25,
};

const HEIGHT_26_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 213,
    table_size: 1 << 15,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 24,
    height: 26,
};

const HEIGHT_27_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 212,
    table_size: 1 << 16,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 24,
    height: 27,
};

const HEIGHT_28_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 212,
    table_size: 1 << 17,
    max_attempts: 100,
    num_tables: 11,
    cred_id_bits_to_include: 24,
    height: 28,
};

pub fn get_original_cuckoo_params(height: usize) -> CuckooKpirParams {
    match height {
        19 => HEIGHT_19_CUCKOO_PARAMS,
        20 => HEIGHT_20_CUCKOO_PARAMS,
        21 => HEIGHT_21_CUCKOO_PARAMS,
        22 => HEIGHT_22_CUCKOO_PARAMS,
        23 => HEIGHT_23_CUCKOO_PARAMS,
        24 => HEIGHT_24_CUCKOO_PARAMS,
        25 => HEIGHT_25_CUCKOO_PARAMS,
        26 => HEIGHT_26_CUCKOO_PARAMS,
        27 => HEIGHT_27_CUCKOO_PARAMS,
        28 => HEIGHT_28_CUCKOO_PARAMS,
        _ => todo!(),
    }
}

pub const HEIGHT_19_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_19_CUCKOO_PARAMS.table_size * 2,
    num_tables: 6,
    ..HEIGHT_19_CUCKOO_PARAMS
};

pub const HEIGHT_20_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_20_CUCKOO_PARAMS.table_size * 1,
    num_tables: 11,
    ..HEIGHT_20_CUCKOO_PARAMS
};

pub const HEIGHT_21_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_21_CUCKOO_PARAMS.table_size * 1,
    num_tables: 11,
    ..HEIGHT_21_CUCKOO_PARAMS
};

pub const HEIGHT_22_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_22_CUCKOO_PARAMS.table_size * 2,
    num_tables: 6,
    ..HEIGHT_22_CUCKOO_PARAMS
};

pub const HEIGHT_23_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_23_CUCKOO_PARAMS.table_size * 1,
    num_tables: 11,
    ..HEIGHT_23_CUCKOO_PARAMS
};

pub const HEIGHT_24_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_24_CUCKOO_PARAMS.table_size * 1,
    num_tables: 11,
    ..HEIGHT_24_CUCKOO_PARAMS
};

pub const HEIGHT_25_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_25_CUCKOO_PARAMS.table_size * 2,
    num_tables: 6,
    ..HEIGHT_25_CUCKOO_PARAMS
};

pub const HEIGHT_26_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_26_CUCKOO_PARAMS.table_size * 1,
    num_tables: 11,
    ..HEIGHT_26_CUCKOO_PARAMS
};

pub const HEIGHT_27_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_27_CUCKOO_PARAMS.table_size * 1,
    num_tables: 11,
    ..HEIGHT_27_CUCKOO_PARAMS
};

pub const HEIGHT_28_CUCKOO_PARAMS_NETWORK: CuckooKpirParams = CuckooKpirParams {
    table_size: HEIGHT_28_CUCKOO_PARAMS.table_size * 1,
    num_tables: 11,
    ..HEIGHT_28_CUCKOO_PARAMS
};

/// Cuckoo layout selected for the protocol's KPIR database size.
pub fn get_cuckoo_params(height: usize) -> CuckooKpirParams {
    match height {
        19 => HEIGHT_19_CUCKOO_PARAMS_NETWORK,
        20 => HEIGHT_20_CUCKOO_PARAMS_NETWORK,
        21 => HEIGHT_21_CUCKOO_PARAMS_NETWORK,
        22 => HEIGHT_22_CUCKOO_PARAMS_NETWORK,
        23 => HEIGHT_23_CUCKOO_PARAMS_NETWORK,
        24 => HEIGHT_24_CUCKOO_PARAMS_NETWORK,
        25 => HEIGHT_25_CUCKOO_PARAMS_NETWORK,
        26 => HEIGHT_26_CUCKOO_PARAMS_NETWORK,
        27 => HEIGHT_27_CUCKOO_PARAMS_NETWORK,
        28 => HEIGHT_28_CUCKOO_PARAMS_NETWORK,
        _ => panic!("unsupported tree height"),
    }
}

/// Checks that a set of cuckoo and spiral parameters are compatible; that is:
/// - The cuckoo params generate a table large enough to store the necessary number of indices for a database of this height
/// - The number of items necessary for this height (this is different from the number of items the) is at least half the size of the cuckoo table
/// - The Spiral params store all elements of the KPIR tables, without much wasted space (tables make up >95% of the spiral database)
///     - Note that buckets must fit within the same PIR item
///     - Note that any two tables must be in separate PIR items
/// - The cuckoo parameters will result in the client having to check <0.05 extra items from the KPIR request, in expectation.
/// Panics if the parameters are incompatible.
pub fn compatible_params(cuckoo_params: &CuckooKpirParams, spiral_params: &Params) {
    // Checks cuckoo params are for a table that can fit enough items:
    let necessary_items = 1 << cuckoo_params.height;
    let items_in_table =
        cuckoo_params.table_size * cuckoo_params.num_tables * cuckoo_params.bucket_size
            + cuckoo_params.stash_size;
    assert!(
        necessary_items < items_in_table,
        "Tables cannot store enough items as {} < {}",
        items_in_table,
        necessary_items
    );
    println!("Load factor of cuckoo table will be {} / {}", necessary_items, items_in_table);
    assert!(
        necessary_items > items_in_table / 2,
        "Cuckoo table is unnecessarily large, only needs {} of {} items",
        necessary_items,
        items_in_table
    );

    // Information about spiral databases
    let logp = log2(spiral_params.pt_modulus) as usize;
    let pir_item_size_bits =
        spiral_params.instances * spiral_params.n * spiral_params.n * spiral_params.poly_len * logp;
    let db_size_bits = pir_item_size_bits * spiral_params.num_items();

    // Information about necessities for cuckoo hashing
    let bits_per_bucket = cuckoo_params.bits_per_bucket();
    let buckets_per_pir_item = pir_item_size_bits / bits_per_bucket;
    assert!(
        buckets_per_pir_item >= 1,
        "PIR items cannot fit a single bucket"
    );
    let item_utilization =
        ((bits_per_bucket * buckets_per_pir_item) as f64) / (pir_item_size_bits as f64);
    assert!(
        item_utilization > 0.95,
        "Utilization of pir items is {} / {} = {} < 0.95",
        bits_per_bucket * buckets_per_pir_item,
        pir_item_size_bits,
        item_utilization
    );

    let pir_items_needed = cuckoo_params.table_size / buckets_per_pir_item; // number of items needed to store all the buckets
    assert!(
        pir_items_needed <= spiral_params.num_items(),
        "Spiral database is too small; need {} > {} items to fit cuckoo table",
        pir_items_needed,
        spiral_params.num_items()
    );

    let utilized_bits = bits_per_bucket * cuckoo_params.table_size;
    let utilization = (utilized_bits as f64) / (db_size_bits as f64);
    assert!(
        utilization > 0.95,
        "Utilization is {}/{} = {} < 0.95",
        utilized_bits,
        db_size_bits,
        utilization
    );

    let client_kpir_items_retrieved =
        cuckoo_params.num_tables * cuckoo_params.bucket_size + cuckoo_params.stash_size;
    let extra_items_to_check = ((client_kpir_items_retrieved - 1) as f64)
        / (1 << cuckoo_params.cred_id_bits_to_include) as f64;
    assert!(
        extra_items_to_check < 0.05,
        "Checking too many items; {} / 1 << {} > 0.05",
        client_kpir_items_retrieved - 1,
        cuckoo_params.cred_id_bits_to_include
    );
}

//--------------------------------------
//--------Credential utilities----------
//--------------------------------------

/// Public key is actually only 32 bytes (x-coordinate) + 1 bit (sign of y-coordinate)
pub type PublicKey = [u8; 33];
pub const PUBLIC_KEY_BITS: usize = size_of::<PublicKey>() * 8 - 7;
pub type CredentialId = Vec<u8>;

#[derive(Clone, Debug)]
pub struct Credential {
    leaf_idx: usize,
    public_key: PublicKey,
    cred_id: CredentialId,
}

pub const CREDENTIAL_SIZE_BYTES: usize = size_of::<Credential>();
/// Size of a credential in usizes
pub const CREDENTIAL_USZ: usize = CREDENTIAL_SIZE_BYTES.div_ceil(size_of::<usize>());
/// Size of an atomic usize in usizes
pub const ATOMIC_USZ: usize = size_of::<AtomicUsize>().div_ceil(size_of::<usize>());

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
pub fn cuckoo_hash(hash_num: usize, id: &CredentialId, bound: usize) -> usize {
    assert!(bound > 0, "cuckoo hash bound must be non-zero");

    let mut hasher = FxHasher::default();
    hasher.write_usize(hash_num);
    hasher.write(id);
    let hash = hasher.finish();

    (hash % bound as u64) as usize
}

/// Returns the bits of cred_id that will be put in kpir_bits
pub fn cred_id_bits(cred_id: &CredentialId, params: &CuckooKpirParams) -> usize {
    debug_assert!(params.cred_id_bits_to_include < 64);
    cuckoo_hash(usize::MAX, cred_id, 1 << params.cred_id_bits_to_include)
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
    /// public key || cred_id bits || leaf_idx
    pub fn to_kpir_entry(&self, params: &CuckooKpirParams) -> KpirBits {
        let mut entry = vec![0u8; params.kpir_entry_bits().div_ceil(8)];
        let cred_bits = cred_id_bits(&self.cred_id, params);
        let public_key_offs = 0;
        let cred_bits_offs = PUBLIC_KEY_BITS;
        let leaf_idx_offs = cred_bits_offs + params.cred_id_bits_to_include;

        entry[..size_of::<PublicKey>() - 1]
            .copy_from_slice(&self.public_key[..size_of::<PublicKey>() - 1]);
        set_bits_in_entry(
            &mut entry,
            public_key_offs + (size_of::<PublicKey>() - 1) * 8,
            (self.public_key[size_of::<PublicKey>() - 1] & 1) as u64,
            1,
        );

        set_bits_in_entry(
            &mut entry,
            cred_bits_offs,
            cred_bits as u64,
            params.cred_id_bits_to_include,
        );
        set_bits_in_entry(
            &mut entry,
            leaf_idx_offs,
            self.leaf_idx as u64,
            params.height,
        );

        entry
    }

    /// Generates a random credential. Last byte of the public key will be 0 apart from the sign of the y-coordinate
    /// max_leaf_idx is an exclusive bound
    pub fn random<T: RngExt>(rng: &mut T, max_leaf_idx: usize) -> Self {
        let mut p_key: PublicKey = rng.random();
        let last_byte = size_of::<PublicKey>() - 1;
        p_key[last_byte] &= 1;

        Self {
            leaf_idx: fastrand::usize(0..max_leaf_idx),
            public_key: p_key,
            cred_id: Vec::from(rng.random::<[u8; 64]>())
        }
    }

    pub fn random_with_idx<T: RngExt>(rng: &mut T, leaf_idx: usize) -> Self {
        let mut p_key: PublicKey = rng.random();
        let last_byte = size_of::<PublicKey>() - 1;
        p_key[last_byte] &= 1;

        Self {
            leaf_idx: leaf_idx,
            public_key: p_key,
            cred_id: Vec::from(rng.random::<[u8; 64]>())
        }
    }

    pub fn leaf_idx(&self) -> usize {
        self.leaf_idx
    }

    pub fn cred_id(&self) -> &CredentialId {
        &self.cred_id
    }

    pub fn p_key(&self) -> &PublicKey {
        &self.public_key
    }
}

/// Unpacks the data generated from to_kpir_entry into a tuple of (leaf idx, credential id bits, public key)
pub fn from_kpir_entry(params: &CuckooKpirParams, entry: &[u8]) -> (usize, usize, PublicKey) {
    let mut public_key = [0u8; size_of::<PublicKey>()];
    public_key[..size_of::<PublicKey>() - 1].copy_from_slice(&entry[..size_of::<PublicKey>() - 1]);
    public_key[size_of::<PublicKey>() - 1] =
        get_bits_from_entry(entry, (size_of::<PublicKey>() - 1) * 8, 1) as u8;

    let cred_bits_offs = PUBLIC_KEY_BITS;
    let leaf_idx_offs = cred_bits_offs + params.cred_id_bits_to_include;

    let cred_bits = get_bits_from_entry(entry, cred_bits_offs, params.cred_id_bits_to_include) as usize;
    let leaf_idx = get_bits_from_entry(entry, leaf_idx_offs, params.height) as usize;

    (leaf_idx, cred_bits, public_key)
}

fn set_bits_in_entry(entry: &mut [u8], bit_offs: usize, value: u64, bit_len: usize) {
    for bit_idx in 0..bit_len {
        let bit = ((value >> bit_idx) & 1) as u8;
        let absolute_bit = bit_offs + bit_idx;
        let byte_idx = absolute_bit / 8;
        let bit_in_byte = absolute_bit % 8;
        let mask = 1 << bit_in_byte;

        if bit == 1 {
            entry[byte_idx] |= mask;
        } else {
            entry[byte_idx] &= !mask;
        }
    }
}

fn get_bits_from_entry(entry: &[u8], bit_offs: usize, bit_len: usize) -> u64 {
    let mut result = 0u64;
    for bit_idx in 0..bit_len {
        let absolute_bit = bit_offs + bit_idx;
        let byte_idx = absolute_bit / 8;
        let bit_in_byte = absolute_bit % 8;
        let bit = (entry[byte_idx] >> bit_in_byte) & 1;
        result |= (bit as u64) << bit_idx;
    }

    result
}

// If the atomic counter is more than this number above the maximum bucket size, the atomic counter will be reset down to the maximum bucket size (this is to prevent overflows)
const ATOMIC_RESET_THRESHOLD: usize = 1 << 20;

/// Tables are stored as [table][bucket][idx_in_bucket], where each entry is a Credential.
///  Each bucket also stores a counter for its current length
#[derive(Debug)]
pub struct CuckooHashTable {
    params: CuckooKpirParams, // Params can never be mutated
    tables: Vec<Option<Credential>>, // A custom indexing formula gets us the individual entries within each
    bucket_sizes: Vec<AtomicUsize>, // Stores current lengths of the buckets. Value in the atomic usize may be larger than the max bucket length; in this case the length is the max bucket length specified in params.
    stash: Vec<Credential>, // Will always check we don't insert more than stash_size credentials into the stash
}

#[derive(Debug)]
/// Used to keep track of which elements in the cuckoo hash table have been modified
///     This utility is used for keyword PIR, not within the cuckoo hash table itself
pub struct TableUpdate {
    table: usize,
    bucket: usize,
    idx_within_bucket: usize,
    new_value: KpirBits,
}

struct TablePointer (*mut Option<Credential>);
impl TablePointer {
    /// Updates the given entry at a table pointer.
    /// Doesn't do any bounds checking, and callee must ensure thread safety.
    unsafe fn update(&self, idx: usize, val: Option<Credential>) {
        unsafe {*self.0.add(idx) = val };
    }

    /// Retrieves the given entry at a table pointer. 
    /// Doesn't do any bounds checking, and callee must ensure thread safety.
    unsafe fn get(&self, idx: usize) -> Option<Credential> {
        let mut result = None;
        unsafe { swap(&mut result, &mut *self.0.wrapping_add(idx))}
        result
    }
}
unsafe impl Sync for TablePointer {}

pub type CuckooTable = [Option<Credential>];

impl CuckooHashTable {
    pub fn new(params: CuckooKpirParams) -> Self {
        Self {
            tables: (0..params.num_tables * params.table_size * params.bucket_size).map(|_| None.into()).collect(), // Creates a vec of None
            bucket_sizes: (0..params.num_tables * params.table_size).map(|_| AtomicUsize::new(0)).collect(), // Creates a vec of 0
            stash: Vec::with_capacity(params.stash_size),
            params,
        }
    }

    fn bucket_len(&self, table: usize, bucket: usize) -> usize {
        self.bucket_sizes[self.params.bucket_idx(table, bucket)].load(Ordering::Relaxed).min(self.params.bucket_size)
    }

    fn get_item_clone(&self, table: usize, bucket: usize, idx_within_bucket: usize) -> Option<Credential> {
        self.tables[self.params.item_idx(table, bucket, idx_within_bucket)].clone()
    }

    pub fn get_table_ref(&self, table: usize) -> &CuckooTable {
        let table_start = table * self.params.bucket_size * self.params.table_size;
        let table_end = table_start + self.params.bucket_size * self.params.table_size;
        &self.tables[table_start..table_end]
    }

    /// Attempts to insert cred into the table. Returns None if successful, and passes back the credential otherwise
    fn insert_attempt(table_ptr: &TablePointer, bucket_sizes: &Vec<AtomicUsize>, params: &CuckooKpirParams, cred: Credential) -> Option<Credential> {
        for table in 0..params.num_tables {
            let bucket = cuckoo_hash(table, &cred.cred_id, params.table_size);
            
            // Sets up access to the actual bucket items and length
            let bucket_idx = params.bucket_idx(table, bucket); 
            let idx_in_bucket = bucket_sizes[bucket_idx].fetch_add(1,Ordering::Relaxed);

            if idx_in_bucket < params.bucket_size {
                // Then we just insert the item into the bucket, and finish
                let idx = bucket_idx * params.bucket_size + idx_in_bucket;

                // Our atomic variable ensures that we never update the same index across different threads
                unsafe { table_ptr.update(idx, Some(cred)) };
                return None;
            }

            // Resets the bucket length counter to the length of the vector, to avoid integer overflows
            if idx_in_bucket > params.bucket_size + ATOMIC_RESET_THRESHOLD {
                bucket_sizes[bucket_idx].store(params.bucket_size, Ordering::Relaxed);
            }
        }
        Some(cred)
    }

    /// Generates a cuckoo hash table from a large number of credentials, consuming the collection which is provided
    /// This inserts as many credentials as possible in parallel
    pub fn from_creds<I>(params: CuckooKpirParams, items: I) -> Self
        where I: IntoParallelIterator<Item = Credential>,
            I::Iter:Send {
        let mut result = Self::new(params);
        let params = &result.params;
        let tables = TablePointer(result.tables.as_mut_ptr());
        
        // First, we attempt to insert all items in parallel. If an item cannot be inserted, we keep it for later 
        let mut remaining_items: Vec<Credential>  = items
            .into_par_iter()
            .filter_map(|cred| {
                Self::insert_attempt(&tables, &result.bucket_sizes, &params, cred)
            }).collect();

        remaining_items.drain(..).for_each(|cred| {result.insert(cred);});
        result
    }

    /// Returns the element of the table at the given credential ID
    pub fn get(&self, cred_id: &CredentialId) -> Option<Credential> {
        // First checks tables
        for table in 0..self.params.num_tables {
            let bucket = cuckoo_hash(table, cred_id, self.params.table_size);

            // Sets up access to the actual bucket items and length
            let bucket_idx = self.params.bucket_idx(table, bucket);
            let bucket_start = bucket_idx * self.params.bucket_size;
            let bucket_end = bucket_start + self.params.bucket_size;
            let bucket_items = &self.tables[bucket_start..bucket_end];
            let bucket_len = self.bucket_len(table, bucket);

            for i in 0..bucket_len {
                let item = bucket_items[i].as_ref().unwrap();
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

    /// Returns a list of the table entries that have been updated, so the associated Spiral databases can be modified
    /// This function is NOT thread-safe
    pub fn insert(&mut self, mut cred: Credential) -> Vec<TableUpdate> {
        let mut updates = Vec::new();

        // First, attempts to put the item in one of the tables.
        for _ in 0..self.params.max_attempts {
            for table in 0..self.params.num_tables {
                let bucket = cuckoo_hash(table, &cred.cred_id, self.params.table_size);
                
                // Sets up access to the actual bucket items and length
                let bucket_idx = self.params.bucket_idx(table, bucket);
                let bucket_start = bucket_idx * self.params.bucket_size;
                let bucket_end = bucket_start + self.params.bucket_size;
                let bucket_items = &mut self.tables[bucket_start..bucket_end];
                let idx = self.bucket_sizes[bucket_idx].fetch_add(1,Ordering::Relaxed);

                if idx < self.params.bucket_size {
                    // Then we just insert the item into the bucket, and finish
                    updates.push(TableUpdate {
                        table,
                        bucket,
                        idx_within_bucket: idx,
                        new_value: cred.to_kpir_entry(&self.params),
                    });
                    bucket_items[idx] = Some(cred);
                    return updates;
                }

                // Resets the bucket length counter to the length of the vector, to avoid integer overflows
                if idx > self.params.bucket_size + ATOMIC_RESET_THRESHOLD {
                    self.bucket_sizes[bucket_idx].store(self.params.bucket_size, Ordering::Relaxed);
                }
            }

            // If we have not returned, all tables were full, so we pick a random table from which to swap out an element
            let table = fastrand::usize(..self.params.num_tables);
            let bucket = cuckoo_hash(table, &cred.cred_id, self.params.table_size);
            let idx_within_bucket = fastrand::usize(..self.params.bucket_size);
            let item_idx = self.params.item_idx(table, bucket, idx_within_bucket);

            updates.push(TableUpdate {
                table,
                bucket,
                idx_within_bucket,
                new_value: cred.to_kpir_entry(&self.params),
            });
            swap(
                &mut cred,
                self.tables[item_idx].as_mut().unwrap()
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
    /// This function is NOT thread-safe
    pub fn remove(&mut self, id: &CredentialId) -> (Option<TableUpdate>, Option<Credential>) {
        // First iterates over tables to see if credential is in any of them
        for table in 0..self.params.num_tables {
            let bucket = cuckoo_hash(table, id, self.params.table_size);

            // Sets up access to the actual bucket items and length
            let bucket_idx = self.params.bucket_idx(table, bucket);
            let bucket_start = self.params.item_idx(table, bucket, 0);
            let bucket_end = bucket_start + self.params.bucket_size;
            let bucket_len = self.bucket_len(table, bucket);
            let bucket_items = &mut self.tables[bucket_start..bucket_end];

            for idx_within_bucket in 0..bucket_len {
                let item = bucket_items[idx_within_bucket].as_ref().unwrap();
                if &item.cred_id == id {
                    // Gets the removed value
                    let mut removed = None;
                    swap(&mut bucket_items[idx_within_bucket], &mut removed);

                    // Swaps the no-longer-existent value into the last bucket entry
                    bucket_items.swap(idx_within_bucket, bucket_len - 1);
                    self.bucket_sizes[bucket_idx].store(bucket_len - 1, Ordering::Relaxed); // Adjusts length counter

                    // Finds the part of the table that now needs to be updated in the KPIR database
                    let table_update = if idx_within_bucket == bucket_len - 1 {
                        None
                    } else {
                        Some(TableUpdate {
                            table,
                            bucket,
                            idx_within_bucket,
                            new_value: bucket_items[idx_within_bucket]
                                .as_ref()
                                .unwrap()
                                .to_kpir_entry(&self.params),
                        })
                    };

                    return (
                        table_update,
                        removed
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
        // Creates a new table into which to rehash things
        let mut new_table = CuckooHashTable::new(new_params);
        let new_params = &new_table.params;
        let new_tables = TablePointer(new_table.tables.as_mut_ptr());
        let old_params = &self.params;
        let old_tables = TablePointer(self.tables.as_mut_ptr());

        // First, we attempt to insert all items in parallel.
        // We parallelize over the buckets (but not within a bucket, for simplicity)
        // If an item cannot be inserted, we keep it for later
        let mut remaining_items: Vec<Credential>  = self.bucket_sizes
            .par_iter()
            .enumerate()
            .map(|(bucket_idx, bucket_atomic)| {
                let bucket_len = bucket_atomic.load(Ordering::Relaxed).min(old_params.bucket_size);

                // For each entry in the bucket, we collect the entries that weren't able to be inserted.
                let failed_insertions = (0..bucket_len).filter_map(|i| {
                    let table_idx = bucket_idx * old_params.bucket_size + i;
                    let cred = unsafe { old_tables.get(table_idx) }.unwrap();
                    Self::insert_attempt(&new_tables, &new_table.bucket_sizes, &new_params, cred)
                }).collect::<Vec<Credential>>();
                failed_insertions
            })
            .flatten()
            .collect();

        // Copies over the items in this table's stash
        let mut remaining_stash_items: Vec<Credential> = self.stash.par_drain(..).filter_map(
            |cred|{
                Self::insert_attempt(&new_tables, &new_table.bucket_sizes, &new_params, cred)
            }
        ).collect();

        remaining_items.drain(..).for_each(|cred| {new_table.insert(cred);});
        remaining_stash_items.drain(..).for_each(|cred| {new_table.insert(cred);});

        // Assigns new data to self
        *self = new_table;
    }

    pub fn stash(&self) -> &Vec<Credential> {
        &self.stash
    }

    pub fn tables(&self) -> &Vec<Option<Credential>> {
        &self.tables
    }

    /// Note: is NOT uniformly random over all items:
    /// - Has a ~25% chance of picking an item from the stash
    /// - Has a ~75% chance of picking an item from a table and bucket picked uniformly at random
    pub fn get_random_item(&self) -> Credential {
        let mut result: Option<Credential> = None;

        while result.is_none() {
            if fastrand::usize(0..4) == 0 {
                // Picks from the stash
                if self.stash.len() > 0 {
                    result = Some(self.stash[fastrand::usize(0..self.stash.len())].clone())
                }
            } else {
                let table = fastrand::usize(0..self.params.num_tables);
                let bucket = fastrand::usize(0..self.params.table_size);
                let bucket_len = self.bucket_len(table, bucket);
                
                if bucket_len > 0 {
                    let idx_in_bucket = fastrand::usize(0..bucket_len);
                    let item_idx = bucket_len * self.params.bucket_size + idx_in_bucket;
                    result = self.tables[item_idx].clone()
                }
            }
        }

        result.unwrap()
    }
}

pub struct KeywordPirDatabase {
    spiral_params: Params,
    cuckoo_map: CuckooHashTable,
    sub_databases: Vec<SpiralDb>,
}

impl KeywordPirDatabase {
    pub fn new(params: CuckooKpirParams) -> Self {
        let spiral_params = get_spiral_kpir_params(params.height);
        let mut result = KeywordPirDatabase {
            spiral_params,
            cuckoo_map: CuckooHashTable::new(params),
            sub_databases: vec![],
        };

        result.gen_sub_databases();
        result
    }

    /// Builds the cuckoo table in parallel, using input positions as leaf indices.
    pub fn from_creds(users: Vec<(CredentialId, PublicKey)>) -> Self {
        let height = (usize::BITS - (users.len() - 1).leading_zeros()) as usize;
        let cuckoo_params = get_cuckoo_params(height);
        let spiral_params = get_spiral_kpir_params(height);

        let credentials = users
            .into_par_iter()
            .enumerate()
            .map(|(leaf_idx, (cred_id, p_key))| Credential::new(leaf_idx, p_key, cred_id));
        let mut db = Self {
            spiral_params,
            cuckoo_map: CuckooHashTable::from_creds(cuckoo_params, credentials),
            sub_databases: Vec::new(),
        };

        db.gen_sub_databases();
        db
    }

    /// Generates a random database containing size credentials.
    pub fn random_db(size: usize) -> Self {
        let height = (usize::BITS - (size - 1).leading_zeros()) as usize;

        let cuckoo_params = get_cuckoo_params(height);
        let spiral_params = get_spiral_kpir_params(height);
        compatible_params(&cuckoo_params, &spiral_params);

        let credentials: Vec<_> = (0..size)
            .into_par_iter()
            .map_init(rand::rng, |rng, leaf_idx| {
                Credential::random_with_idx(rng, leaf_idx)
            })
            .collect();

        let cuckoo_map = CuckooHashTable::from_creds(cuckoo_params, credentials);
        let mut db = Self {
            spiral_params,
            cuckoo_map: cuckoo_map,
            sub_databases: Vec::new(),
        };

        db.gen_sub_databases();
        db
    }

    /// Generates the sub-databases based on the spiral parameters and the hash tables
    fn gen_sub_databases(&mut self) {
        self.sub_databases.clear();

        // Collects the updates by sub-database
        let num_tables = self.cuckoo_map.params.num_tables;
        let mut sub_databases: Vec<Option<SpiralDb>> = Vec::with_capacity(num_tables);
        for _ in 0..num_tables {
            sub_databases.push(None);
        }

        // Performs the updates for each sub-database in parallel
        sub_databases
            .par_iter_mut()
            .enumerate()
            .for_each(|(table, sub_db)| {
                *sub_db = Some(SpiralDb::from_kpir_table(
                    &self.spiral_params,
                    &self.cuckoo_map.params,
                    self.cuckoo_map.get_table_ref(table),
                ))
            });

        self.sub_databases = sub_databases.into_iter().map(Option::unwrap).collect();
    }

    /// Updates the Spiral PIR databases at the given list of updates.
    fn update_pir_databases(&mut self, updates: Vec<TableUpdate>) {
        // Collects the updates by the table in which they need to be performed.
        let mut updates_by_table: Vec<Vec<TableUpdate>> = (0..self.sub_databases.len())
            .map(|_| Vec::new())
            .collect();
        for update in updates {
            updates_by_table[update.table].push(update);
        }

        // Each table has its own Spiral database. Preserve update order within
        // a table because multiple entries may share a packed polynomial.
        self.sub_databases
            .par_iter_mut()
            .zip(updates_by_table)
            .for_each(|(sub_database, updates)| {
                for update in updates {
                    sub_database.set_kpir_item_at_idx(
                        &self.spiral_params,
                        &self.cuckoo_map.params,
                        update.bucket,
                        update.idx_within_bucket,
                        update.new_value,
                    );
                }
            });
    }

    /// Rescales the table based on the new height of the tree
    pub fn rehash_table(&mut self, new_height: usize) {
        let cuckoo_params = get_cuckoo_params(new_height);
        self.spiral_params = get_spiral_kpir_params(new_height);

        self.cuckoo_map.rehash_table(cuckoo_params);
        self.gen_sub_databases();
    }

    pub fn rehash_table_params(&mut self, cuckoo_params: CuckooKpirParams, spiral_params: Params) {
        self.cuckoo_map.rehash_table(cuckoo_params);
        self.spiral_params = spiral_params;
        self.gen_sub_databases();
    }

    /// Note: is NOT uniformly random over all items:
    /// - Has a 25% chance of picking an item from the stash
    /// - Has a 75% chance of picking an item from a table and bucket picked uniformly at random
    pub fn get_random_item(&self) -> Credential {
        self.cuckoo_map.get_random_item()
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
    pub fn process_query(&self, query: &KpirQuery) -> KpirResponse {
        let cuckoo_params = &self.cuckoo_map.params;

        assert_eq!(query.table_queries.len(), cuckoo_params.num_tables());

        let mut table_responses: Vec<Option<Vec<u8>>> =
            Vec::with_capacity(cuckoo_params.num_tables());
        for _ in 0..cuckoo_params.num_tables() {
            table_responses.push(None);
        }

        table_responses
            .par_iter_mut()
            .enumerate()
            .for_each(|(table, response)| {
                *response = Some(self.sub_databases[table].process_query(
                    &self.spiral_params,
                    &query.pub_params,
                    &query.table_queries[table],
                ));
            });

        let stash_response = self
            .cuckoo_map
            .stash()
            .iter()
            .map(|cred| cred.to_kpir_entry(cuckoo_params))
            .collect();

        KpirResponse {
            table_responses: table_responses.into_iter().map(Option::unwrap).collect(),
            stash_response,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::Client, keyword_pir::{Credential, CuckooHashTable, CuckooKpirParams, HEIGHT_20_CUCKOO_PARAMS}, profile_func
    };

    #[test]
    pub fn test_to_from_kpir_bits() {
        let mut rng = rand::rng();

        let cuckoo_params = HEIGHT_20_CUCKOO_PARAMS;
        let cred = Credential::random(&mut rng, 1000);

        let kpir_entry = cred.to_kpir_entry(&cuckoo_params);
        let (new_leaf_idx, cred_bits, public_key) = from_kpir_entry(&cuckoo_params, &kpir_entry);

        assert_eq!(cred_bits, cred_id_bits(&cred.cred_id, &cuckoo_params));
        assert_eq!(new_leaf_idx, cred.leaf_idx);
        assert_eq!(public_key, cred.public_key);
    }

    /// This test doesn't automatically check anything, but provides data for checking
    ///     the cuckoo hashing by hand
    #[test]
    pub fn test_cuckoo_table_operations() {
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

        println!("Original Cuckoo Table\n{:?}", table);

        // These are in equivalent to the original parameters
        let new_params = CuckooKpirParams {
            stash_size: 5,
            bucket_size: 2,
            table_size: 5,
            num_tables: 3,
            max_attempts: 10,
            cred_id_bits_to_include: 0, 
            height: 5,
        };
        table.rehash_table(new_params);
        println!("Rehashed Cuckoo Table\n{:?}", table);

        for i in 0..20 {
            table.remove(&vec![i as u8; 1]);
            println!("{} removed", i);

        }

        println!("Cuckoo Table with entries removed\n{:?}", table);
    }

    #[test]
    pub fn check_compatible_params() {
        for height in 19..=28 {
            compatible_params(&get_cuckoo_params(height), &get_spiral_kpir_params(height));
            println!("Parameters for height {} are compatible", height);
        }
    }

    #[test]
    fn test_from_creds_preserves_leaf_indices_and_retrieval() {
        // Height 19 is the smallest supported preset. Use a partial tree to
        // exercise a non-power-of-two input length and a partially filled item.
        let count = (1 << 18) + 7;
        let public_key = |idx: usize| {
            let mut key = [0; 33];
            key[..8].copy_from_slice(&(idx as u64).to_le_bytes());
            key[32] = (idx & 1) as u8;
            key
        };
        let users = (0..count)
            .map(|idx| ((idx as u64).to_le_bytes().to_vec(), public_key(idx)))
            .collect();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let db = pool.install(|| KeywordPirDatabase::from_creds(users));

        let mut seen = vec![false; count];
        for cred in db
            .cuckoo_map
            .tables()
            .iter()
            .flatten()
            .chain(db.cuckoo_map.stash())
        {
            let idx = cred.leaf_idx();
            assert!(idx < count);
            assert!(!seen[idx], "duplicate leaf index {idx}");
            seen[idx] = true;
            assert_eq!(cred.cred_id(), &(idx as u64).to_le_bytes());
            assert_eq!(*cred.p_key(), public_key(idx));
        }
        assert!(seen.into_iter().all(|present| present));

        for idx in [0, count / 2, count - 1] {
            let mut client = Client::init(&db.spiral_params, 19);
            let query = client.make_kpir_query((idx as u64).to_le_bytes().to_vec());
            let response = db.process_query(&query);
            assert!(client.process_kpir_response(response).contains(&(idx, public_key(idx))));
        }
    }

    /// Makes a random KPIR request and checks it evaluates correctly
    #[test]
    pub fn test_cuckoo_kpir_request() {
        let height = 20;
        let db = KeywordPirDatabase::random_db(1 << height);

        let spiral_params = get_spiral_kpir_params(height);
        let mut client = Client::init(&spiral_params, height);

        // Retrieves a random credential
        let table = fastrand::usize(0..db.cuckoo_map.params.num_tables);
        let bucket = fastrand::usize(0..db.cuckoo_map.params.table_size);
        let bucket_len = db.cuckoo_map.bucket_len(table, bucket);
        let idx_within_bucket = fastrand::usize(0..bucket_len);
        let desired_item = db.cuckoo_map.get_item_clone(table, bucket, idx_within_bucket).unwrap();

        // Performs PIR step
        let query = client.make_kpir_query(desired_item.cred_id.clone());
        let response = db.process_query(&query);
        let parsed_response = client.process_kpir_response(response);

        println!("number of potential matches: {}", parsed_response.len());
        println!("leaf indices of potential matches: {:?}", parsed_response.iter().map(|(idx, _)| *idx).collect::<Vec<usize>>());
        assert!(parsed_response.contains(&(desired_item.leaf_idx, *desired_item.p_key())));
    }

    use pprof::ProfilerGuard;
    use std::fs::File;

    #[test]
    pub fn profile_cuckoo_insertions() {
        let height = 24;
        
        let cuckoo_params = get_cuckoo_params(height);

        let items: Vec<_> = (0..1 << height)
            .into_par_iter()
            .map_init(rand::rng, |rng, leaf_idx| {
                Credential::random_with_idx(rng, leaf_idx)
            })
            .collect();

        profile_func!(format!("rehashing_c_{}", rayon::current_num_threads()), CuckooHashTable::from_creds(cuckoo_params, items));
    }
}
