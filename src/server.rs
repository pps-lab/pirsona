
use std::collections::HashMap;
use std::ffi::OsStr;
use crate::tree_pir::{SubDbIdx, TreeColoring};
use crate::merkle_tree::MerkleTree;

type CredentialID = Vec<u8>;

//TODO: update these when I integrate Spiral with the rest of the database
struct PIRPlaintext; 
struct KeywordPIRRequest;
struct KeywordPIRResponse;
struct PIRRequest;
struct PIRResponse;

struct Credential {
    id: CredentialID,
    tree_leaf_index: usize,
    public_key: [u64; 4]
}

struct Database {
    tree: MerkleTree,
    tree_coloring: TreeColoring,
    index_mappings: HashMap<CredentialID, Credential>,    
    sub_databases: Vec<Vec<PIRPlaintext>> // First index is the color of the sub-database, second index is sub-database index
}

impl Database {
    pub fn add_user (user_creds: Credential) {
        todo!()

        // TODO: remember to add in a conversion from a Merkle Hash to a PIR Plaintext here
        // Remember to update ancestral hashes as well. Is it better to integrate this functionality within the Merkle Tree?
        // Remember to re-do server-side colorings when doubling database size
    }

    pub fn remove (leaf_idx: usize){
        todo!()

        // TODO: Do I need to update the sub-databases as well? 
        // Remember to update ancestral hashes as well. Is it better to integrate this functionality within the Merkle Tree?
    }

    pub fn from_file(filepath: &OsStr) -> Self {
        todo!()
    }

    pub fn to_file(&self, filepath: &OsStr) {
        todo!()
    }


    pub fn process_keyword_pir_request (request: KeywordPIRRequest) -> KeywordPIRResponse {
        todo!()
    }

    pub fn process_tree_pir_request (request: PIRRequest) -> PIRResponse {
        todo!()
    }
}