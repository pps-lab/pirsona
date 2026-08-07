//! The server for our protocol. Primarily implemented around the Database struct

use crate::client::{KpirQuery, KpirResponse, TreePirQuery, TreePirResponse};
use crate::keyword_pir::{
    Credential, CredentialId, KeywordPirDatabase, PublicKey, get_cuckoo_params,
};
use crate::tree_pir::database::TreePirDatabase;
use rand::RngExt;
use std::ffi::OsStr;

pub struct Server {
    tree_db: TreePirDatabase,
    keyword_db: KeywordPirDatabase, // TODO: add in a vector of cached public parameters to reduce network costs
}

impl Server {
    /// Initializes a server with the given height
    pub fn new(height: usize) -> Self {
        let tree_db = TreePirDatabase::new(height);
        let keyword_db = KeywordPirDatabase::new(get_cuckoo_params(height));
        Server {
            tree_db,
            keyword_db,
        }
    }

    /// Creates a database from the given list of user credentials.
    /// The leaves of the tree maintain the ordering of the provided vector
    pub fn from_creds(users: Vec<(CredentialId, PublicKey)>) -> Self {
        // Generates credentials struct

        let keyword_db = KeywordPirDatabase::from_creds(users.clone());
        let tree_db = TreePirDatabase::from_keys(&users.iter().map(|(_, key)| *key).collect());

        Server {
            tree_db,
            keyword_db,
        }
    }

    /// Generates a random (NOT cryptographically random) database populated with random credentials
    pub fn random_db(size: usize) -> Self {
        let mut users: Vec<(CredentialId, PublicKey)> = Vec::with_capacity(size);
        let mut rng = rand::rng();

        // Generates random credentials
        for _ in 0..size {
            let cred_id = Vec::from(rng.random::<[u8; 64]>());
            let mut public_key = rng.random::<PublicKey>();
            let last_byte = size_of::<PublicKey>() - 1;
            public_key[last_byte] &= 1;
            
            users.push((cred_id, public_key));
        }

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

    pub fn process_tree_pir_request(&self, query: TreePirQuery) -> TreePirResponse {
        self.tree_db.process_tree_pir_query(query)
    }

    pub fn process_keyword_pir_request(&self, query: KpirQuery) -> KpirResponse {
        self.keyword_db.process_query(query)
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
        spiral_db_utils::{get_spiral_kpir_params, get_spiral_treepir_params}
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
            let server_kpir_response = server.process_keyword_pir_request(kpir_query);
            let potential_indices = kpir_client.process_kpir_response(server_kpir_response);
            assert!(
                potential_indices.contains(&(leaf_idx, *public_key)),
                "kpir failed to retrieve the correct leaf index for credential {}",
                leaf_idx
            );

            let treepir_query = treepir_client.make_treepir_query(leaf_idx);
            let server_treepir_response = server.process_tree_pir_request(treepir_query);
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
        let server = Server::random_db(1 << height);
        let desired_item = server.get_random_element();

        let kpir_params = get_spiral_kpir_params(height);
        let mut kpir_client = Client::init(&kpir_params, height);
        let kpir_query = kpir_client.make_kpir_query(desired_item.cred_id().clone());
        let server_kpir_response = server.process_keyword_pir_request(kpir_query);
        let potential_indices = kpir_client.process_kpir_response(server_kpir_response);
        println!("Retrieved {} potential indices", potential_indices.len());

        let treepir_params = get_spiral_treepir_params(height);
        let mut treepir_client = Client::init(&treepir_params, height);

        let result = potential_indices
            .iter()
            .map(|(idx, public_key)| {
                let query = treepir_client.make_treepir_query(*idx);
                let server_treepir_response = server.process_tree_pir_request(query);
                let potential_path =
                    treepir_client.process_treepir_response(server_treepir_response);
                server
                    .tree_db
                    .valid_path(&potential_path, public_key, *idx)
            })
            .any(|valid| valid);

        assert!(result);
    }

    #[test]
    fn find_network_costs() {
        todo!()
        // for height in [20, 22, 24, 26] {
        //     let params = get_spiral_params(height);
        //     let mut spiral_client = SpiralClient::init(&params);
        //     let public_params = spiral_client.generate_keys();

        //     let query_bytes = public_params.serialize().len() + params.query_bytes() * height;
        //     println!(
        //         "public parameters for height {} require {} bytes",
        //         height,
        //         public_params.serialize().len()
        //     );
        //     println!(
        //         "sub-database queries for height {} require {} bytes",
        //         height,
        //         params.query_bytes() * height
        //     );
        //     println!("query for height {} requires {} bytes", height, query_bytes);

        //     let query = spiral_client.generate_query(0);
        //     let sub_db: SpiralDb<{ size_of::<MerkleHash>() }> =
        //         SpiralDb::from_items(&params, &vec![]);
        //     let response = sub_db.process_query(&params, &public_params, &query);

        //     let response_bytes = response.len() * height;
        //     println!(
        //         "response for height {} requires {} bytes",
        //         height, response_bytes
        //     );
        //     println!(
        //         "total network costs for height {} are {} bytes",
        //         height,
        //         query_bytes + response_bytes
        //     );
        // }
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
