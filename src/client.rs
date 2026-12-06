use crate::keyword_pir::{CredentialId, KpirBits, cred_id_bits};
use crate::keyword_pir::{cuckoo_hash, from_kpir_entry, get_cuckoo_params};
use crate::merkle_tree::{MerkleHash, MerklePath};
use crate::spiral_db_utils::{
    extract_bucket_from_response, extract_hash_from_response, get_query_idx,
};
use crate::tree_pir::SubDbIdx;
use crate::tree_pir::client_coloring::get_sub_indices;
use rand::RngExt;
use rayon::prelude::*;
use spiral_rs::client::{Client as SpiralClient, PublicParameters, Query as SpiralQuery};
use spiral_rs::params::Params;
use std::mem::size_of;

pub type PubParamId = [u8; 200];
pub type SerializedPubParams = Vec<u8>;

pub struct TreePirQuery<'a> {
    pub param_id: PubParamId,
    pub sub_db_queries: Vec<SpiralQuery<'a>>,
}

impl<'a> TreePirQuery<'a> {
    pub fn new(param_id: PubParamId) -> Self {
        TreePirQuery {
            param_id,
            sub_db_queries: vec![]
        }
    }

    pub fn serialize(&self) -> Vec<u8> {
        let mut result = Vec::new();
        result.extend(self.param_id);

        for sub_query in &self.sub_db_queries {
            result.extend(sub_query.serialize());
        }

        result
    }

    pub fn deserialize(params: &'a Params, height: usize, mut data: &[u8]) -> Self {
        let param_id: PubParamId = data[0..size_of::<PubParamId>()].try_into().expect("Error deserializing param_id");
        data = &data[size_of::<PubParamId>()..];

        let mut sub_db_queries: Vec<SpiralQuery<'a>> = Vec::with_capacity(height);

        for _ in 0..height {
            sub_db_queries.push(SpiralQuery::deserialize(
                params,
                &data[..params.query_bytes()],
            ));
            data = &data[params.query_bytes()..]; // Advances the slide of data
        }
        TreePirQuery {
            param_id,
            sub_db_queries
        }
    }
}

pub type PirResponse = Vec<u8>;
pub type TreePirResponse = Vec<PirResponse>;

pub struct KpirQuery<'a> {
    pub param_id: PubParamId,
    pub table_queries: Vec<SpiralQuery<'a>>,
    pub pub_params: PublicParameters<'a>,
}

#[derive(Clone)]
pub struct KpirResponse {
    pub table_responses: Vec<Vec<u8>>,
    pub stash_response: Vec<KpirBits>,
}

pub struct Client<'a> {
    params: &'a Params,
    spiral_client: SpiralClient<'a>,
    tree_params: &'a Params,
    tree_client: SpiralClient<'a>,
    pub_param_id: PubParamId,
    pub_params: Option<PublicParameters<'a>>,

    height: usize,
    credential_id: Option<CredentialId>,
    query_leaf_idx: Option<usize>,
    sub_db_indices: Option<Vec<SubDbIdx>>,
}

impl<'a> Client<'a> {
    pub fn init(params: &'a Params, height: usize) -> Self {
        let (tree_params, kpir_params, setup_params) = crate::spiral_db_utils::protocol_params(height);
        assert!(params == tree_params || params == kpir_params,
            "client parameters must match a selected protocol shape");
        let seed: [u8; 32] = rand::rng().random();
        let pub_params = SpiralClient::init(setup_params).generate_keys_from_seed(seed);
        let mut spiral_client = SpiralClient::init(kpir_params);
        spiral_client.generate_secret_keys_from_seed(seed);
        let mut tree_client = SpiralClient::init(tree_params);
        tree_client.generate_secret_keys_from_seed(seed);
        let mut rng = rand::rng();
        let pub_param_id: PubParamId = rng.random(); // Generates a random ID for the client

        Client {
            params: kpir_params,
            spiral_client,
            tree_params,
            tree_client,
            pub_param_id,
            pub_params: Some(pub_params),

            height,
            credential_id: None,
            query_leaf_idx: None,
            sub_db_indices: None,
        }
    }

    pub fn make_treepir_query(&mut self, leaf_idx: usize) -> TreePirQuery<'a> {
        self.query_leaf_idx = Some(leaf_idx);
        self.sub_db_indices = Some(get_sub_indices(self.height, leaf_idx));

        let mut query: TreePirQuery = TreePirQuery::new(self.pub_param_id);

        let mut sorted_indices = vec![0; self.height];
        for sub_db_idx in self.sub_db_indices.as_ref().unwrap() {
            sorted_indices[sub_db_idx.color] = sub_db_idx.idx;
        }

        // We create this extra struct with Option fields to allow for parallel iteration
        let mut sub_db_queries: Vec<Option<SpiralQuery>> = Vec::with_capacity(self.height);
        for _ in 0..self.height {
            sub_db_queries.push(None);
        }

        sub_db_queries
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, query)| {
                *query = Some(self.tree_client.generate_query(get_query_idx(
                    self.tree_params,
                    size_of::<MerkleHash>(),
                    sorted_indices[i],
                )))
            });

        query.sub_db_queries = sub_db_queries.into_iter().map(Option::unwrap).collect();
        query
    }

    pub fn make_serialized_treepir_query(&mut self, leaf_idx: usize) -> Vec<u8> {
        let query = self.make_treepir_query(leaf_idx);

        query.serialize()
    }

    /// Will panic if a query hasn't been previously generated.
    pub fn process_treepir_response(&self, response: TreePirResponse) -> MerklePath {
        self.sub_db_indices
            .as_ref()
            .unwrap()
            .par_iter()
            .map(|sub_db_idx| {
                let decoded_response = self
                    .tree_client
                    .decode_response(&response[sub_db_idx.color]);
                extract_hash_from_response(self.tree_params, &decoded_response, sub_db_idx.idx)
            })
            .collect()
    }

    /// Creates a keyword PIR query
    pub fn make_kpir_query(&mut self, credential_id: CredentialId) -> KpirQuery<'a> {
        let cuckoo_params = get_cuckoo_params(self.height);
        let buckets_per_db_item = (self.params.db_item_size * 8) / cuckoo_params.bits_per_bucket();

        let mut pub_params = None;
        std::mem::swap(&mut pub_params, &mut self.pub_params);

        let mut query = KpirQuery {
            param_id: self.pub_param_id,
            table_queries: Vec::new(),
            pub_params: pub_params.expect("Cannot make multiple KPIR queries for the same client")
        };

        let num_tables = cuckoo_params.num_tables();
        let mut table_queries: Vec<Option<SpiralQuery>> = Vec::with_capacity(num_tables);
        for _ in 0..num_tables {
            table_queries.push(None);
        }

        // Generates queries to each Cuckoo table in parallel
        let table_size = cuckoo_params.table_size();
        table_queries
            .par_iter_mut()
            .enumerate()
            .for_each(|(table, table_query)| {
                let bucket = cuckoo_hash(table, &credential_id, table_size);
                let query_idx = bucket / buckets_per_db_item;
                *table_query = Some(self.spiral_client.generate_query(query_idx));
            });

        self.credential_id = Some(credential_id);
        query.table_queries = table_queries.into_iter().map(Option::unwrap).collect();
        query
    }

    /// Processes a keyword PIR response, returning a vector of the possible options and their associated public keys
    pub fn process_kpir_response(
        &self,
        response: KpirResponse,
    ) -> Vec<(usize, crate::keyword_pir::PublicKey)> {
        let credential_id = self
            .credential_id
            .as_ref()
            .expect("make_kpir_query must be called before process_kpir_response");
        let cuckoo_params = get_cuckoo_params(self.height);
        let mut result = Vec::new();
        let num_tables = cuckoo_params.num_tables();
        let expected_cred_bits = cred_id_bits(credential_id, &cuckoo_params);

        assert_eq!(response.table_responses.len(), num_tables);

        let table_matches: Vec<Vec<_>> = response
            .table_responses
            .par_iter()
            .enumerate()
            .map(|(table, table_response)| {
                let bucket = cuckoo_hash(table, credential_id, cuckoo_params.table_size());
                let decoded_response = self.spiral_client.decode_response(table_response);

                extract_bucket_from_response(self.params, &cuckoo_params, &decoded_response, bucket)
                    .into_iter()
                    .filter_map(|(leaf_idx, cred_bits, public_key)| {
                        (cred_bits == expected_cred_bits).then_some((leaf_idx, public_key))
                    })
                    .collect()
            })
            .collect();

        for table_match in table_matches {
            for item in table_match {
                if !result.contains(&item) {
                    result.push(item);
                }
            }
        }

        let stash_matches: Vec<_> = response
            .stash_response
            .par_iter()
            .filter_map(|entry| {
                let (leaf_idx, cred_bits, public_key) = from_kpir_entry(&cuckoo_params, entry);
                (cred_bits == expected_cred_bits).then_some((leaf_idx, public_key))
            })
            .collect();

        for item in stash_matches {
            if !result.contains(&item) {
                result.push(item);
            }
        }

        result
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::spiral_db_utils::get_spiral_treepir_params;

    #[test]
    fn check_query_serialization() {
        let height = 20;
        let leaf_idx = (1 << height) - 1;
        let params = get_spiral_treepir_params(height);

        let mut client = Client::init(&params, height);
        let query = client.make_treepir_query(leaf_idx);

        let serialization = query.serialize();
        let deserialization = TreePirQuery::deserialize(&params, height, &serialization);
        let reserialization = deserialization.serialize();

        assert_eq!(serialization, reserialization);
    }
}
