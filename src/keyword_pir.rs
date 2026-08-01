//! Contains utilities and structs to support performing Keyword PIR using cuckoo hashing and Spiral.

use spiral_rs::{client::{PublicParameters, Query}, params::Params};
use crate::{server::CredentialId, spiral_db_utils::SpiralDb};

/// Public key is actually only 32 bytes (x-coordinate) + 1 bit (sign of y-coordinate)
pub type PublicKey = [u8; 33];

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

#[derive(Debug)]
pub struct CuckooKpirParams {
    stash_size: usize,
    bucket_size: usize,
    table_size: usize,
    num_tables: usize,
    max_attempts: usize, // Maximum number of replacement attempts before 
    cred_id_bits_to_include: usize,
    height: usize
}

impl CuckooKpirParams {
    /// Number of bits that will be stored in each keyword PIR entry
    /// Assumes elliptic curve points are stored in 
    pub fn kpir_entry_bits(&self) -> usize {
        self.height + self.cred_id_bits_to_include + 32 * 8 + 1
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

/// Checks that a set of cuckoo and spiral parameters are compatible.
/// Panics if the parameters are incompatible.
fn compatible_params(cuckoo_params: &CuckooKpirParams, spiral_params: &Params) {
    let elems_required = ;
    todo!()
}




/// Performes the hash_num-th cuckoo hash of id, which sends id to some number in [0, bound)
pub fn cuckoo_hash(hash_num: usize, id: CredentialId, bound: usize) -> usize {
    todo!()
}

/// Bits that need to be put into a KPIR database
type KpirBits = Vec<u8>;
/// A single bucket of entries in a cuckoo hashing table
type KpirBucket = Vec<Option<Credential>>;
/// A single table within a cuckoo hashing database
type KpirTable = Vec<KpirBucket>;

impl Credential {
    /// Packs the necessary data of the credential, as 
    /// p_key x-coordinate || sign of y-coordinate || leaf_idx ||  
    pub fn to_kpir_entry(&self, params: CuckooKpirParams) -> KpirBits {
        let mut result = vec![0u8; params.kpir_entry_bits()];



        result
    }

    pub fn from_kpir_entry(params: CuckooKpirParams) -> (usize, PublicKey) {
        todo!()
    }
}

/// TODO: serialization and deserialization
struct KpirQuery<'a> {
    table_queries: Vec<Query<'a>>,
    pub_params: PublicParameters<'a> //TODO: reuse parameters passed over from TreePIR
}

/// TODO: serialization and deserialization
pub struct KpirResponse {
    table_responses: Vec<Vec<u8>>,
    stash_response: Vec<u8>
}


pub struct CuckooHashTable {
    params: CuckooKpirParams, // Params can never be mutated
    tables: Vec<KpirTable>,
    stash: Vec<Credential> // Will always check we don't insert more than stash_size credentials into the stash
}

impl CuckooHashTable {
    pub fn new(params: CuckooKpirParams) -> Self {
        let tables: Vec<KpirTable> = vec![
            vec![
                vec![None; params.bucket_size]; 
                params.table_size
            ]; params.num_tables
        ];

        let stash = Vec::with_capacity(params.stash_size);
        Self { params, tables, stash }
    }

    pub fn insert(cred: Credential) {
        todo!()
    }

    pub fn remove(id: CredentialId) {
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

    pub fn process_query(&self, query: KpirQuery) -> KpirResponse {
        todo!()
    }

    pub fn process_serialized_query(&self, query: Vec<u8>) -> Vec<u8> {
        todo!()
    }
}


#[cfg(test)]
mod tests {
    
}