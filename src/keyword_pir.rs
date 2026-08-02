//! Contains utilities and structs to support performing Keyword PIR using cuckoo hashing and Spiral.

use spiral_rs::{client::{PublicParameters, Query}, params::Params};
use crate::{spiral_db_utils::SpiralDb};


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
    height: usize
}

impl CuckooKpirParams {
    /// Number of bits that will be stored in each keyword PIR entry 
    pub fn kpir_entry_bits(&self) -> usize {
        self.height + self.cred_id_bits_to_include
    }
}

const HEIGHT_20_CUCKOO_PARAMS: CuckooKpirParams = CuckooKpirParams {
    stash_size: 0,
    bucket_size: 49,
    table_size: 1000,
    max_attempts: 100,
    num_tables: 4,
    cred_id_bits_to_include: 5,
    height: 20
};

/// Checks that a set of cuckoo and spiral parameters are compatible; that is:
/// - The Spiral params are for databases large enough (0.5 < load factor < 0.95) to store all elements in a table
/// Panics if the parameters are incompatible.
fn compatible_params(cuckoo_params: &CuckooKpirParams, spiral_params: &Params) {
    // let elems_required = ;
    todo!()
}

/// Public key is actually only 32 bytes (x-coordinate) + 1 bit (sign of y-coordinate)
pub type PublicKey = [u8; 33];


//-----------------------------------------
//--------Credential ID utilities----------
//-----------------------------------------

pub type CredentialId = Vec<u8>;

#[derive(Clone, Debug)]
pub struct Credential {
    leaf_idx: usize,
    public_key: PublicKey,
    cred_id: CredentialId
}

impl Default for Credential {
    fn default() -> Self {
        Self { leaf_idx: Default::default(), public_key: [0; size_of::<PublicKey>()], cred_id: Default::default() }
    }
}

/// Performs the hash_num-th cuckoo hash of id, which sends id to some number in [0, bound)
pub fn cuckoo_hash(hash_num: usize, id: &CredentialId, bound: usize) -> usize {
    todo!()
}

impl Credential {
    pub fn new(leaf_idx: usize, public_key: PublicKey, cred_id: CredentialId) -> Self {
        Credential {leaf_idx, public_key, cred_id}
    }

    /// Returns the bits of cred_id that will be put in kpir_bits
    pub fn cred_id_bits(&self, params: &CuckooKpirParams) ->  usize{
        assert!(params.cred_id_bits_to_include < 64);
        cuckoo_hash(usize::MAX, &self.cred_id, 1 << params.cred_id_bits_to_include)
    }

    /// Packs the necessary data of the credential, as 
    /// leaf_idx || some bits of the credential ID
    pub fn to_kpir_entry(&self, params: &CuckooKpirParams) -> KpirBits {
        let mut result = vec![0u8; params.kpir_entry_bits().div_ceil(8)];

        todo!();

        result
    }

    /// Unpacks the data generated from to_kpir_entry
    pub fn from_kpir_entry(params: &CuckooKpirParams, entry: KpirBits) -> (usize, usize) {
        todo!()
    }
}


/// TODO: serialization and deserialization
pub struct KpirQuery<'a> {
    table_queries: Vec<Query<'a>>,
    pub_params: PublicParameters<'a> //TODO: reuse parameters passed over from TreePIR
}

/// TODO: serialization and deserialization
pub struct KpirResponse {
    table_responses: Vec<Vec<u8>>,
    stash_response: Vec<u8>
}

/// Bits that need to be put into the Spiral version of a KPIR database
type KpirBits = Vec<u8>;
/// A single bucket of entries in a cuckoo hashing table
type KpirBucket = Vec<Credential>;
/// A single table within a cuckoo hashing database
type KpirTable = Vec<KpirBucket>;

pub struct CuckooHashTable {
    params: CuckooKpirParams, // Params can never be mutated
    tables: Vec<KpirTable>,
    stash: Vec<Credential> // Will always check we don't insert more than stash_size credentials into the stash
}

/// Used to keep track of which elements in the cuckoo hash table have been modified
pub struct TableUpdate {
    table: usize,
    bucket: usize,
    item: usize // Index within the bucket
}

impl CuckooHashTable {
    pub fn new(params: CuckooKpirParams) -> Self {
        let tables: Vec<KpirTable> = vec![
            vec![
                Vec::with_capacity(params.bucket_size); 
                params.table_size
            ]; params.num_tables
        ];

        let stash = Vec::with_capacity(params.stash_size);
        Self { params, tables, stash }
    }

    /// Returns a list of the table entries that have been updated, so the associated spiral databases can be modified
    pub fn insert(&mut self, cred: Credential) -> Vec<TableUpdate> {
        todo!()
    }

    /// Returns (index of modified table entry, removed credential)
    /// If the item is in the stash or cannot be found, the index of the modified table entry is None
    /// If the item cannot be found, the removed credential is None
    pub fn remove(&mut self, id: CredentialId) -> (Option<TableUpdate>, Option<Credential>) {
        todo!()
    }
}
pub struct KeywordPirDatabase {
    spiral_params: Params,
    cuckoo_map: CuckooHashTable,
    databases: SpiralDb<{size_of::<Credential>()}>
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

    /// Rescales the table based on the new height of the tree
    pub fn rescale_table(&mut self, new_height: usize) {
        todo!()
    }

    pub fn insert_user(&mut self, cred: Credential) {
        todo!()
        // Do I want to report whether the insertion was successful?
    }

    /// If cred_id corresponds to a user, returns the leaf index at which that user was found. 
    /// Otherwise, does nothing and returns None
    pub fn remove_user(&mut self, cred_id: &CredentialId) -> Option<usize> {
        todo!()
    }

    pub fn process_query(&self, query: KpirQuery) -> KpirResponse {
        todo!()
    }

    pub fn process_serialized_query(&self, query: Vec<u8>) -> Vec<u8> {
        todo!()
    }
}


#[cfg(test)]
mod tests {
    use rand::RngExt;
    use crate::{keyword_pir::{Credential, HEIGHT_20_CUCKOO_PARAMS}};


    #[test]
    pub fn test_to_from_kpir_bits() {
        let mut rng = rand::rng();

        let cuckoo_params = HEIGHT_20_CUCKOO_PARAMS;
        let cred = Credential{
            cred_id: Vec::from(rng.random::<[u8; 100]>()), 
            leaf_idx: rng.random::<u64>() as usize,
            public_key: rng.random()
        };

        let kpir_entry = cred.to_kpir_entry(&cuckoo_params);
        let (new_leaf_idx, cred_bits) = Credential::from_kpir_entry(&cuckoo_params, kpir_entry);

        assert_eq!(cred_bits, cred.cred_id_bits(&cuckoo_params));

        let mask = (1 << cuckoo_params.cred_id_bits_to_include) - 1;
        assert_eq!(new_leaf_idx, cred.leaf_idx & mask);
    }
}