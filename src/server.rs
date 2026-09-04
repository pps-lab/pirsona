//! The server for our protocol. Primarily implemented around the Database struct

use crate::client::{
    KpirQuery, KpirResponse, PubParamId, SerializedPubParams, TreePirQuery, TreePirResponse,
};
use crate::keyword_pir::{
    Credential, CredentialId, KeywordPirDatabase, PublicKey, get_cuckoo_params,
};
use crate::merkle_tree::MerklePath;
use crate::tree_pir::database::TreePirDatabase;
use rand::RngExt;
use rayon::prelude::*;
use spiral_rs::client::PublicParameters;
use std::collections::HashMap;
use std::ffi::OsStr;

pub struct Server {
    tree_db: TreePirDatabase,
    keyword_db: KeywordPirDatabase,
    cached_pub_params: HashMap<PubParamId, SerializedPubParams>,
}

impl Server {
    /// Initializes a server with the given height
    pub fn new(height: usize) -> Self {
        let tree_db = TreePirDatabase::new(height);
        let keyword_db = KeywordPirDatabase::new(get_cuckoo_params(height));
        Server {
            tree_db,
            keyword_db,
            cached_pub_params: HashMap::new(),
        }
    }

    /// Creates a database from the given list of user credentials.
    /// The leaves of the tree maintain the ordering of the provided vector
    pub fn from_creds(users: Vec<(CredentialId, PublicKey)>) -> Self {
        let public_keys = users.iter().map(|(_, key)| *key).collect();
        let (keyword_db, tree_db) = rayon::join(
            || KeywordPirDatabase::from_creds(users),
            || TreePirDatabase::from_keys(&public_keys),
        );

        Server {
            tree_db,
            keyword_db,
            cached_pub_params: HashMap::new(),
        }
    }

    /// Generates a random (NOT cryptographically random) database populated with random credentials
    pub fn random_db(size: usize) -> Self {
        let users = (0..size)
            .into_par_iter()
            .map_init(rand::rng, |rng, _| {
                let cred_id = Vec::from(rng.random::<[u8; 64]>());
                let mut public_key = rng.random::<PublicKey>();
                let last_byte = size_of::<PublicKey>() - 1;
                public_key[last_byte] &= 1;

                (cred_id, public_key)
            })
            .collect();

        Server::from_creds(users)
    }

    /// Adds a user to the database
    pub fn add_user(&mut self, cred_id: CredentialId, public_key: PublicKey) {
        let old_height = self.tree_db.get_height();
        let insertion_idx = self.tree_db.add_user(&public_key);
        let new_height = self.tree_db.get_height();

        if old_height != new_height {
            self.keyword_db.rehash_table(new_height);
        }

        self.keyword_db
            .insert_user(Credential::new(insertion_idx, public_key, cred_id));
    }

    /// Removes a user, given their credential ID. If the credential is not in the tree, does nothing.
    pub fn remove(&mut self, cred_id: &CredentialId) {
        let removal = self.keyword_db.remove_user(cred_id);
        if let Some(leaf_idx) = removal {
            self.tree_db.remove(leaf_idx);
        }
    }

    /// Retrieves a random element from the database.
    pub fn get_random_element(&self) -> Credential {
        self.keyword_db.get_random_item()
    }

    pub fn process_keyword_pir_request(&mut self, query: &KpirQuery) -> KpirResponse {
        self.cached_pub_params.insert(query.param_id, PublicParameters::serialize(&query.pub_params));
        self.keyword_db.process_query(query)
    }

    /// Processes a TreePIR query while leaving the clients' public keys in the database. 
    /// Used for testing and benchmarking, should NOT be used in production as it allows linking requests by 
    ///     the public parameter ID
    pub unsafe fn process_tree_pir_request_no_remove(&self, query: &TreePirQuery) -> TreePirResponse {
        let ser_pub_params: SerializedPubParams = self.cached_pub_params
            .get(&query.param_id)
            .expect("Could not find public parameters for the client")
            .clone();

        self.tree_db.process_tree_pir_query(query, ser_pub_params)
    }

    pub fn process_tree_pir_request(&mut self, query: &TreePirQuery) -> TreePirResponse {
        let ser_pub_params: SerializedPubParams = self.cached_pub_params
            .remove(&query.param_id)
            .expect("Could not find public parameters for the client");

        self.tree_db.process_tree_pir_query(query, ser_pub_params)
    }

    pub fn valid_tree_path(
        &self,
        path: &MerklePath,
        public_key: &PublicKey,
        leaf_idx: usize,
    ) -> bool {
        self.tree_db.valid_path(path, public_key, leaf_idx)
    }

    // TODO: serialized versions of processing queries

    // TODO: is it better to create functionality for serialization?
    pub fn from_file(_filepath: &OsStr) -> Self {
        todo!()
    }

    pub fn to_file(&self, _filepath: &OsStr) {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::Client,
        profile_func,
        spiral_db_utils::{get_spiral_kpir_params, get_spiral_treepir_params},
    };
    use pprof::ProfilerGuard;
    use std::fs::File;

    // -------------------------------------------
    // ------------------ Tests ------------------
    // -------------------------------------------

    /// Inserts 100 items into the server one-by-one, then checks that
    /// every 10th (for performance reasons) element can be retrieved correctly
    #[test]
    fn test_server_insertions() {
        let height = 20;
        let size = 100; // TODO: set this to 1000
        let mut users: Vec<(CredentialId, PublicKey)> = Vec::with_capacity(size);
        let mut rng = rand::rng();

        // Generates random credentials
        for _ in 0..size {
            let cred_id = Vec::from(rng.random::<[u8; 64]>());
            let public_key = rng.random::<PublicKey>();
            users.push((cred_id, public_key));
        }

        let mut server = Server::new(height);
        for user in &users {
            let (cred_id, public_key) = user;
            server.add_user(cred_id.clone(), public_key.clone());
        }

        println!("Finished adding users to the server");

        let height = 20;
        let kpir_params = get_spiral_kpir_params(height);
        let mut kpir_client = Client::init(&kpir_params, height);

        let treepir_params = get_spiral_treepir_params(height);
        let mut treepir_client = Client::init(&treepir_params, height);

        for (leaf_idx, (cred_id, public_key)) in users.iter().enumerate().step_by(10) {
            let kpir_query = kpir_client.make_kpir_query(cred_id.clone());
            let server_kpir_response = server.process_keyword_pir_request(&kpir_query);
            let potential_indices = kpir_client.process_kpir_response(server_kpir_response);
            assert!(
                potential_indices.contains(&(leaf_idx, *public_key)),
                "kpir failed to retrieve the correct leaf index for credential {}",
                leaf_idx
            );

            let treepir_query = treepir_client.make_treepir_query(leaf_idx);
            let server_treepir_response = server.process_tree_pir_request(&treepir_query);
            let potential_path = treepir_client.process_treepir_response(server_treepir_response);
            assert!(
                server
                    .tree_db
                    .valid_path(&potential_path, public_key, leaf_idx),
                "treepir failed to retrieve the correct Merkle path for credential {}",
                leaf_idx
            );

            println!("Item at index {} retrieved correctly", leaf_idx)
        }
    }

    #[test]
    fn test_database_rescaling() {
        // Creates a database with 2^20 users, then inserts a user and checks that database functionalities still work appropriately
        todo!()
    }

    #[test]
    fn test_end_to_end_protocol() {
        let height = 20;
        let mut server = Server::random_db(1 << height);
        let desired_item = server.get_random_element();

        let kpir_params = get_spiral_kpir_params(height);
        let mut client = Client::init(&kpir_params, height);
        let kpir_query = client.make_kpir_query(desired_item.cred_id().clone());
        let server_kpir_response = server.process_keyword_pir_request(&kpir_query);
        let potential_indices = client.process_kpir_response(server_kpir_response);
        println!("Retrieved {} potential indices", potential_indices.len());

        // NOTE: in actual deployment, not all potential indices should have to be retrieved; ECDSA verifications should be used to reduce the number of candidates.
        let result = potential_indices
            .iter()
            .map(|(idx, public_key)| {
                let query = client.make_treepir_query(*idx);
                // In actual code, should use the version without no_remove
                let server_treepir_response = unsafe {server.process_tree_pir_request_no_remove(&query)};
                let potential_path =
                    client.process_treepir_response(server_treepir_response);
                server.tree_db.valid_path(&potential_path, public_key, *idx)
            })
            .any(|valid| valid);

        assert!(result);
    }

    #[test]
    fn find_server_network_costs() {
        // Spiral rounds each response up to a whole 64-bit word. This is the
        // size calculation used by spiral_rs::server::encode.
        fn spiral_response_bytes(params: &spiral_rs::params::Params) -> usize {
            let q1_bits = spiral_rs::arith::log2_ceil(4 * params.pt_modulus) as usize;
            let response_bits = params.instances
                * (params.q2_bits as usize * params.n * params.poly_len
                    + q1_bits * params.n * params.n * params.poly_len);
            response_bits.div_ceil(64) * size_of::<u64>()
        }

        for height in [20, 22, 24, 26, 28] {
            let params = get_spiral_treepir_params(height);
            let cuckoo_params = get_cuckoo_params(height);
            let spiral_query_bytes = params.query_bytes();
            let spiral_response_bytes = spiral_response_bytes(&params);
            let param_id_bytes = size_of::<PubParamId>();

            // The public parameters travel with the initial KPIR request. The
            // "additional query" figures below exclude them, but include the
            // public-parameter identifier present in both request types.
            let public_parameter_bytes = params.setup_bytes();
            let kpir_query_bytes = param_id_bytes + cuckoo_params.num_tables() * spiral_query_bytes;
            let treepir_query_bytes = param_id_bytes + height * spiral_query_bytes;

            let stash_entry_bytes = cuckoo_params.kpir_entry_bits().div_ceil(8);
            let kpir_response_bytes = cuckoo_params.num_tables() * spiral_response_bytes
                + cuckoo_params.stash_size() * stash_entry_bytes;
            let treepir_response_bytes = height * spiral_response_bytes;

            println!("height {height}:");
            println!("  public parameters: {public_parameter_bytes} bytes");
            println!("  KPIR additional queries: {kpir_query_bytes} bytes");
            println!("  KPIR response (maximum): {kpir_response_bytes} bytes");
            println!("  TreePIR additional queries: {treepir_query_bytes} bytes");
            println!("  TreePIR response: {treepir_response_bytes} bytes");
        }
    }

    // -----------------------------------------------
    // ------------------ Profiling ------------------
    // -----------------------------------------------

    #[test]
    fn profile_db_mutations() {
        let height = 20;
        let mut db = Server::random_db((1 << height) - 1);

        // let to_remove = db.index_mappings.iter().map(|(id, _)| id.clone()).next().unwrap();
        // profile_func!("db_removal", db.remove(&to_remove));

        profile_func!("db_insertion", db.add_user(vec![0], [0; 33]));

        // NOTE: this is a rescaling up to height h+1
        // profile_func!("db_rescaling", {db.add_user(vec![1], [1; 32]);});
    }
}
