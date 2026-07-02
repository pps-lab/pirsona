// #[cfg(feature = "server")]
use std::collections::HashMap;
use std::ffi::OsStr;
use crate::tree_pir::{TreeColoring, server::get_tree_coloring};
use crate::merkle_tree::MerkleTree;
use std::thread;
use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::{client::{Query, PublicParameters}, server::process_query, params::Params, util::{CFG_20_256, params_from_json}};
use crate::client::{TreePirQuery, TreePirResponse, PirResponse};
use rand::{self, RngExt};
use crate::spiral_db_utils::{get_spiral_params, make_empty_db, set_hash_at_idx};


type CredentialID = Vec<u8>;

//TODO: update these when I integrate Spiral with the rest of the database
struct PIRPlaintext; 
struct KeywordPIRRequest;
struct KeywordPIRResponse;

#[derive(Clone, Debug)]
struct Credential {
    tree_leaf_index: usize,
    public_key: [u8; 32]
}

pub struct Database {
    tree: MerkleTree,
    tree_coloring: TreeColoring,
    index_mappings: HashMap<CredentialID, Credential>,

    // Spiral Parameters
    spiral_params: Params,
    sub_databases: Vec<AlignedMemory64> // First index is the color of the sub-database, second index is sub-database index
}

impl Database {
    /// Initializes an empty database with capacity for up to 2^15 users. 
    /// Below 2^15 users simply sending the entire Merkle tree to every user has smaller communication costs than our protocol, so
    ///     we ignore that use case 
    pub fn new() -> Self {
        todo!()
    }

    // Sets up the sub databases given a valid Merkle tree, tree coloring, and spiral parameters
    fn gen_sub_databases(&mut self){
        self.sub_databases = Vec::with_capacity(self.tree.get_height());
        for _ in 0..self.tree.get_height() {
            self.sub_databases.push(make_empty_db(&self.spiral_params));
        }

        let tree_vec: &Vec<[u8; 32]> = self.tree.get_tree_vec();

        for i in 1..tree_vec.len() {
            let color = self.tree_coloring[i-1].color;
            let idx = self.tree_coloring[i-1].idx;

            set_hash_at_idx(&self.spiral_params, &mut self.sub_databases[color], tree_vec[i], idx);  
        }
    }

    // Generates a random (NOT cryptographically random) database populated with random credentials
    pub fn random_db(size: usize) -> Self{
        let mut public_keys: Vec<[u8; 32]> = Vec::with_capacity(size);
        let mut index_mappings: HashMap<CredentialID, Credential> = HashMap::new();
        
        let mut rng = rand::rng();

        // Generates random credentials
        for i in 0..size{
            let cred_id =  Vec::from(rng.random::<[u8; 64]>());
            let cred = Credential{
                tree_leaf_index: i,
                public_key: rng.random()
            };

            public_keys.push(cred.public_key);
            index_mappings.insert(cred_id, cred);
        }

        let tree = MerkleTree::from_leaves(public_keys); // Sets up Merkle tree
        let tree_coloring = get_tree_coloring(tree.get_height()); // TreePIR coloring
        let spiral_params = get_spiral_params(tree.get_height()); // Spiral Initialization

        let mut db = Database {
            tree,
            tree_coloring,
            index_mappings,
            spiral_params,
            sub_databases: Vec::new()
        };
        db.gen_sub_databases();

        db
    }

    pub fn add_user (_user_creds: Credential) {
        todo!()

        // TODO: remember to add in a conversion from a Merkle Hash to a PIR Plaintext here
        // Remember to update ancestral hashes as well. Is it better to integrate this functionality within the Merkle Tree?
        // Remember to re-do server-side colorings when doubling database size
    }

    pub fn remove (_leaf_idx: usize){
        todo!()

        // TODO: Do I need to update the sub-databases as well? 
        // Remember to update ancestral hashes as well. Is it better to integrate this functionality within the Merkle Tree?
    }

    // TODO: is it better to create functionality for serialization?
    pub fn from_file(_filepath: &OsStr) -> Self {
        todo!()
    }

    pub fn to_file(&self, _filepath: &OsStr) {
        todo!()
    }


    pub fn process_keyword_pir_request (_request: KeywordPIRRequest) -> KeywordPIRResponse {
        todo!()
    }

    fn process_sub_db_query(&self, sub_db_idx: usize, query: &Query, client_params: &PublicParameters) ->  PirResponse {
        process_query(&self.spiral_params, client_params, query, self.sub_databases[sub_db_idx].as_slice())
    }

    pub fn process_tree_pir_query (&self, request: TreePirQuery) -> TreePirResponse {
        let height = self.tree.get_height();
        assert_eq!(height, request.sub_db_queries.len());

        let mut result: TreePirResponse = vec![vec![]; height]; // Initializes response with dummy values
        let pub_params = &request.pub_params;

        thread::scope(|s| {
            for (i, slot) in result.iter_mut().enumerate() {
                let query = &request.sub_db_queries[i];
                s.spawn(move || {
                    *slot = self.process_sub_db_query(i, query, pub_params);
                });
            }
        });

        result
    }
}

#[cfg(test)]
mod tests {
    use crate::client::*;
    use super::*;
    use crate::spiral_db_utils::get_spiral_params;

    #[test]
    fn test_treepir_query() {
        let height= 15; // Database Height
        let db = Database::random_db(1 << height);

        // Picks an arbitrary database element
        let (item, cred) = db.index_mappings.iter().next().unwrap();

        // Client Setup
        let params = get_spiral_params(height);
        let mut client = Client::init(&params, height);

        let query = client.make_treepir_query(cred.tree_leaf_index);

        // Processes query
        let response = db.process_tree_pir_query(query);

        // Processes response
        let merkle_path = client.parse_treepir_response(response);
        
        assert!(db.tree.valid_path(merkle_path, item, cred.tree_leaf_index))
    }

    #[test]
    fn profile_process_treepir_query() {
        todo!()
    }

    #[test]
    fn test_end_to_end_protocol() {
        todo!()
    }
}