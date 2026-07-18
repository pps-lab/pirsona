// #[cfg(feature = "server")]
use std::collections::HashMap;
use std::ffi::OsStr;
use crate::tree_indexing::{arr_idx, node_idx, swapped_idx};
use crate::tree_pir::{TreeColoring, server::get_tree_coloring};
use crate::merkle_tree::{MERKLE_LEAF_DEFAULT_HASH_VALUE, MerkleHash, MerkleTree};
use rayon::prelude::*;
use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::{client::{Query, PublicParameters}, server::process_query, params::Params};
use crate::client::{TreePirQuery, TreePirResponse, PirResponse};
use rand::{self, RngExt};
use crate::spiral_db_utils::{get_spiral_params, make_db_with_hashes, set_hash_at_idx};


pub type CredentialId = Vec<u8>;
pub type PublicKey = [u8; 32];

#[derive(Clone, Debug)]
pub struct Credential {
    tree_leaf_idx: usize,
    public_key: PublicKey
}

//TODO: update these when I integrate Spiral with the rest of the database
pub struct KeywordPirRequest;
pub struct KeywordPirResponse;

pub struct Database {
    tree: MerkleTree,
    tree_coloring: TreeColoring,
    index_mappings: HashMap<CredentialId, Credential>,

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

    /// Sets up the sub databases given a valid Merkle tree, tree coloring, and spiral parameters
    fn gen_sub_databases(&mut self){
        self.sub_databases = Vec::with_capacity(self.tree.get_height());

        let tree_vec: &Vec<[u8; 32]> = self.tree.get_tree_vec();
        let height = self.tree.get_height();
        let max_sub_db_size = tree_vec.len().div_ceil(height);

        // Sets up the hashes that need to be packed into each sub-database
        let mut sub_database_hashes: Vec<Vec<MerkleHash>> = vec![vec![MERKLE_LEAF_DEFAULT_HASH_VALUE; max_sub_db_size]; height];

        for i in 1..tree_vec.len() {
            let color = self.tree_coloring[i-1].color;
            let idx = self.tree_coloring[i-1].idx;

            sub_database_hashes[color][idx] = tree_vec[i];
        }

        // Generates the sub-databases in parallel
        let mut sub_databases: Vec<Option<AlignedMemory64>> = Vec::with_capacity(height);
        for _ in 0..height {sub_databases.push(None);}

        sub_databases.par_iter_mut().enumerate().for_each(
            |(i, sub_db)| 
            *sub_db = Some(make_db_with_hashes(&self.spiral_params, &sub_database_hashes[i]))
        );

        self.sub_databases = sub_databases.into_iter().map(Option::unwrap).collect();
    }

    /// Creates a database from the given list of user credentials. 
    /// The leaves of the tree maintain the ordering of the provided vector
    pub fn from_creds(mut users: Vec<(CredentialId, PublicKey)>) -> Self {
        // Generates credentials struct
        let mut index_mappings: HashMap<CredentialId, Credential> = HashMap::new();
        let public_keys: Vec<[u8; 32]> = users.iter().map(|(_, key)| key.clone()).collect();

        for i in (0..users.len()).rev() {
            let (cred_id, pub_key) = users.pop().unwrap();
            let cred = Credential {
                tree_leaf_idx: i,
                public_key: pub_key
            };

            index_mappings.insert(cred_id, cred);
        }

        let tree = MerkleTree::from_leaves(&public_keys); // Sets up Merkle tree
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

    /// Generates a random (NOT cryptographically random) database populated with random credentials
    pub fn random_db(size: usize) -> Self {
        let mut users: Vec<(CredentialId, PublicKey)> = Vec::with_capacity(size);
        let mut rng = rand::rng();

        // Generates random credentials
        for _ in 0..size {
            let cred_id =  Vec::from(rng.random::<[u8; 64]>());
            let public_key =  rng.random::<PublicKey>();
            users.push((cred_id, public_key));
        }

        Database::from_creds(users)
    }

    // Updates the hashes of all ancestors of the given leaf index (including the leaf)
    fn update_ancestor_hashes(&mut self, tree_leaf_idx: usize) {
        let tree = self.tree.get_tree_vec();
        let height = self.tree.get_height();
        
        // Runs the updates in parallel. First makes a list of the necessary updates
        let mut updates: Vec<Option<(MerkleHash, usize)>>  = Vec::with_capacity(height); // Index 0 = color 0, etc.
        for _ in 0 .. height {updates.push(None);}

        let mut node_idx = node_idx(tree_leaf_idx, height); // We'll constantly update the hash at this node
        for _ in 0..height {
            let color = self.tree_coloring[node_idx - 2].color;
            let sub_db_idx = self.tree_coloring[node_idx - 2].idx;

            updates[color] = Some((tree[arr_idx(node_idx)], sub_db_idx)); 
            node_idx >>= 1;
        }

        // Actually updates the sub-databases
        self.sub_databases.par_iter_mut().enumerate().for_each(
            |(color, sub_db)| {
            let (hash, sub_db_idx) = updates[color].unwrap();
            set_hash_at_idx(
                &self.spiral_params,
                sub_db,
                hash,
                sub_db_idx
            );
        });
    }

    /// Adds a user to the database
    pub fn add_user (&mut self, cred_id: CredentialId, public_key: PublicKey) {
        let old_height = self.tree.get_height();
        let tree_leaf_idx = self.tree.insert(&public_key);

        println!("insertion leaf index is {}", tree_leaf_idx);
        self.index_mappings.insert(cred_id, Credential {tree_leaf_idx, public_key});

        let new_height = self.tree.get_height();
        if old_height < new_height { // Rescales the rest of the database
            self.tree_coloring = get_tree_coloring(new_height);
            self.spiral_params = get_spiral_params(new_height);
            self.gen_sub_databases();
        } else { // Otherwise, just updates the necessary hashes of the PIR database
            self.update_ancestor_hashes(tree_leaf_idx);
        }
    }

    /// Removes a user, given their credential ID. If the credential is not in the tree, does nothing.
    pub fn remove (&mut self, cred_id: &CredentialId){
        let dict_item = self.index_mappings.get(cred_id);

        if dict_item.is_none() {return;}

        let leaf_idx = dict_item.unwrap().tree_leaf_idx;
        self.tree.remove(leaf_idx);
        self.update_ancestor_hashes(leaf_idx);
    }

    pub fn get_cred_mappings(&self) -> &HashMap<CredentialId, Credential> {
        &self.index_mappings
    }

    // TODO: is it better to create functionality for serialization?
    pub fn from_file(_filepath: &OsStr) -> Self {
        todo!()
    }

    pub fn to_file(&self, _filepath: &OsStr) {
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

        result.par_iter_mut().enumerate().for_each(|(i, x)|
            *x = self.process_sub_db_query(i, &request.sub_db_queries[i], pub_params)
        );

        result
    }

    pub fn process_keyword_pir_request (_request: KeywordPirRequest) -> KeywordPirResponse {
        todo!()
    }
}

impl PartialEq for Database {
    fn eq(&self, other: &Self) -> bool {
        if self.tree != other.tree {return false;}
        println!("Trees same");
        if self.tree_coloring != other.tree_coloring {return false;}
        println!("Colorings same");

        // Compares sub-databases
        if self.sub_databases.len() != other.sub_databases.len() {return false;}
        println!("num sub-databases is the same");

        // NOTE: sub-databases differ at some point, need to figure out exactly where
        for i in 0..self.sub_databases.len() {
            if self.sub_databases[i].len() != other.sub_databases[i].len() {return false;}
            println!("Lengths are the same");

            for j in 0..self.sub_databases[i].len() {
                if self.sub_databases[i][j] != other.sub_databases[i][j] {
                    println!("Sub-database {} differs at index {}", i, j);
                    return false;
                }
            }
            // if self.sub_databases[i].as_slice() != other.sub_databases[i].as_slice() {return false;}
            println!("databases at idx {} are the same", i);
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use crate::{client::*, merkle_hash};
    use pprof::ProfilerGuard;
    use sha2::{Digest, Sha256};
    use super::*;
    use crate::spiral_db_utils::get_spiral_params;

    /// Returns the node index of a hash within the database. Used for debugging
    fn index_of(db: &Database, hash: &MerkleHash) -> Option<usize> {
        match db.tree.get_tree_vec().iter().position(|&x| x == *hash) {
            Some(x) => Some(x+1),
            None => None
        }
    }

    // -------------------------------------------
    // ------------------ Tests ------------------
    // -------------------------------------------

    #[test]
    fn test_treepir_query() {
        let height= 20; // Database Height
        let db = Database::random_db(1 << height);

        // Picks an arbitrary database element
        let (_, cred) = db.index_mappings.iter().next().unwrap();

        // Client Setup
        let params = get_spiral_params(height);
        let mut client = Client::init(&params, height);

        let query = client.make_treepir_query(cred.tree_leaf_idx);

        println!("Serialized query size is: {} bytes", query.serialize().len());

        // Processes query
        let response = db.process_tree_pir_query(query);

        let mut response_bytes = 0;
        for sub_resp in &response {
            response_bytes += sub_resp.len();
        }
        println!("Serialized respoonse size is: {} bytes", response_bytes);

        // Processes response
        let merkle_path = client.parse_treepir_response(response);
        
        assert!(db.tree.valid_path(merkle_path, &cred.public_key, cred.tree_leaf_idx));
    }

    #[test]
    fn test_user_insertions_removals () {
        let height = 20;
        let size = (1 << height) - 10;
        let mut rng = rand::rng();

        // Generates random credentials
        let mut users: Vec<(CredentialId, PublicKey)> = Vec::with_capacity(size);
        for _ in 0..size {
            let cred_id =  Vec::from(rng.random::<[u8; 64]>());
            let public_key =  rng.random::<PublicKey>();
            users.push((cred_id, public_key));
        }

        let mut db = Database::from_creds(users.clone());
        
        // Inserts more credentials
        for _ in 0..1 {
            let cred_id =  Vec::from(rng.random::<[u8; 64]>());
            let public_key =  rng.random::<PublicKey>();
            
            db.add_user(cred_id.clone(), public_key.clone());
            users.push((cred_id, public_key));
        }

        let correct_db = Database::from_creds(users.clone());
        assert!(db == correct_db);

        println!("Initial insertions successful");

        // Removes some credentials
        let creds_to_remove: Vec<(CredentialId, usize)> = db.index_mappings
            .iter()
            .take(10)
            .map(|(id, cred)| (id.clone(), cred.tree_leaf_idx))
            .collect();
        
        for (cred_id, idx) in &creds_to_remove {
            db.remove(&cred_id);

            users[*idx] = (
                Vec::from(rng.random::<[u8; 64]>()), 
                MERKLE_LEAF_DEFAULT_HASH_VALUE
            );
        }

        let correct_db = Database::from_creds(users.clone());
        assert!(db == correct_db);

        // Inserts some more credentials
        let new_p_keys: [PublicKey; 10] = rng.random();
        let removed_indices: Vec<usize> = creds_to_remove
            .iter()
            .map(|(_, idx)| *idx)
            .collect();

        for i in 0..10 {
            db.add_user(users[removed_indices[i]].0.clone(), new_p_keys[i]);
        }

        // Checks those credentials were inserted in one of the 10 valid indices
        for p_key in new_p_keys {
            let key_leaf_idx = index_of(&db, &merkle_hash!(&p_key)).unwrap();
            assert!(removed_indices.contains(&key_leaf_idx));
        }

        let correct_db = Database::from_creds(users);
        assert!(db == correct_db);
    }

    #[test]
    fn test_database_rescaling () {
        todo!()
    }

    #[test]
    fn test_keyword_pir_query() {
        todo!()
    }

    #[test]
    fn profile_keyword_pir_query() {
        todo!()
    }

    #[test]
    fn test_zk_proof() {
        todo!()
    }

    #[test]
    fn profile_zk_proof() {
        todo!()
    }

    #[test]
    fn test_end_to_end_protocol() {
        todo!()
    }

    // -----------------------------------------------
    // ------------------ Profiling ------------------
    // -----------------------------------------------

    macro_rules! profile_func {
        ($s:literal, $c:expr) => {
        
            // Starts profiler
            let guard = ProfilerGuard::new(1000).expect("Fatal: OS blocked the profiler!");
            
            $c

            println!("Building report...");
            if let Ok(report) = guard.report().build() {
                let file = File::create(format!("{}.svg", $s)).unwrap();
                report.flamegraph(file).unwrap();
                println!("Success!");
            } else {
                println!("Error: Profiler ran, but failed to build the report.");
            }
        };
    }

    /// Actually profiles the random_db function; to find rescaling time should look at the specific time taken by the gen_sub_databases function
    #[test]
    fn profile_db_rescaling() {
        let height = 20;
        profile_func!("db_rescaling", {let _ = Database::random_db(1 << height);});
    }

    #[test]
    fn profile_process_treepir_query() {
        let height= 20; // Database Height
        let db = Database::random_db(1 << height);

        // Picks an arbitrary database element
        let (_, cred) = db.index_mappings.iter().next().unwrap();

        // Client Setup
        let params = get_spiral_params(height);
        let mut client = Client::init(&params, height);

        let query = client.make_treepir_query(cred.tree_leaf_idx);

        // Processes query
        profile_func!("process_treepir_query", {
            let response = db.process_tree_pir_query(query);
        });
    }


}