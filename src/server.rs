//! The server for our protocol. Primarily implemented around the Database struct

use crate::keyword_pir::{Credential, CredentialId, PublicKey};
use crate::merkle_tree::{MERKLE_LEAF_DEFAULT_HASH_VALUE, MerkleHash, MerkleTree};
use crate::spiral_db_utils::{SpiralDb};
use crate::tree_pir::{TreeColoring};
use rand::{self};
use spiral_rs::{
    client::{PublicParameters, Query},
    params::Params,
};
use std::collections::HashMap;
use std::ffi::OsStr;


pub struct Database {
    tree: MerkleTree,
    tree_coloring: TreeColoring,
    index_mappings: HashMap<CredentialId, Credential>,

    // Spiral Parameters
    spiral_params: Params,
    sub_databases: Vec<SpiralDb<{size_of::<MerkleHash>()}>>, // First index is the color of the sub-database, second index is sub-database index
}

impl Database {
    /// Creates a database from the given list of user credentials.
    /// The leaves of the tree maintain the ordering of the provided vector
    pub fn from_creds(mut users: Vec<(CredentialId, PublicKey)>) -> Self {
        // Generates credentials struct
        todo!()
        // let mut index_mappings: HashMap<CredentialId, Credential> = HashMap::new();

        // for i in (0..users.len()).rev() {
        //     let (cred_id, pub_key) = users.pop().unwrap();
        //     let cred = Credential {
        //         tree_leaf_idx: i,
        //         public_key: pub_key,
        //     };

        //     index_mappings.insert(cred_id, cred);
        // }
    }

    /// Generates a random (NOT cryptographically random) database populated with random credentials
    pub fn random_db(size: usize) -> Self {
        todo!()
        // let mut users: Vec<(CredentialId, PublicKey)> = Vec::with_capacity(size);
        // let mut rng = rand::rng();

        // // Generates random credentials
        // for _ in 0..size {
        //     let cred_id = Vec::from(rng.random::<[u8; 64]>());
        //     let public_key = rng.random::<PublicKey>();
        //     users.push((cred_id, public_key));
        // }

        // Database::from_creds(users)
    }



    /// Adds a user to the database
    pub fn add_user(&mut self, cred_id: CredentialId, public_key: PublicKey) {
        todo!()

        // // println!("insertion leaf index is {}", tree_leaf_idx);
        // self.index_mappings.insert(
        //     cred_id,
        //     Credential {
        //         tree_leaf_idx,
        //         public_key,
        //     },
        // );
    }

    /// Removes a user, given their credential ID. If the credential is not in the tree, does nothing.
    pub fn remove(&mut self, cred_id: &CredentialId) {
        todo!()
        // let dict_item = self.index_mappings.get(cred_id);

        // if dict_item.is_none() {
        //     return;
        // }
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

    pub fn process_keyword_pir_request() {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use super::*;
    use crate::spiral_db_utils::get_spiral_params;
    use crate::{client::*, merkle_hash, profile_func};
    use pprof::ProfilerGuard;
    use sha2::{Digest, Sha256};
    use spiral_rs::client::Client as SpiralClient;


    // -------------------------------------------
    // ------------------ Tests ------------------
    // -------------------------------------------


    #[test]
    fn find_network_costs() {
        for height in [20, 22, 24, 26] {
            let params = get_spiral_params(height);
            let mut spiral_client = SpiralClient::init(&params);
            let public_params = spiral_client.generate_keys();

            let query_bytes = public_params.serialize().len() + params.query_bytes() * height;
            println!(
                "public parameters for height {} require {} bytes",
                height,
                public_params.serialize().len()
            );
            println!(
                "sub-database queries for height {} require {} bytes",
                height,
                params.query_bytes() * height
            );
            println!("query for height {} requires {} bytes", height, query_bytes);

            let query = spiral_client.generate_query(0);
            let sub_db: SpiralDb<{size_of::<MerkleHash>()}> = SpiralDb::from_items(&params, &vec![]);
            let response = sub_db.process_query(&params, &public_params, &query);

            let response_bytes = response.len() * height;
            println!(
                "response for height {} requires {} bytes",
                height, response_bytes
            );
            println!(
                "total network costs for height {} are {} bytes",
                height,
                query_bytes + response_bytes
            );
        }
    }


    #[test]
    fn test_database_rescaling() {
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
    fn test_end_to_end_protocol() {
        todo!()
    }

    // -----------------------------------------------
    // ------------------ Profiling ------------------
    // -----------------------------------------------

    #[test]
    fn profile_db_mutations() {
        let height = 20;
        let mut db = Database::random_db((1 << height) - 1);

        // let to_remove = db.index_mappings.iter().map(|(id, _)| id.clone()).next().unwrap();
        // profile_func!("db_removal", db.remove(&to_remove));

        profile_func!("db_insertion", db.add_user(vec![0], [0; 33]));

        // NOTE: this is a rescaling up to height h+1
        // profile_func!("db_rescaling", {db.add_user(vec![1], [1; 32]);});
    }
}
