use crate::keyword_pir::{CredentialId, KpirBits, cred_id_bits};
use crate::keyword_pir::{cuckoo_hash, from_kpir_entry, get_cuckoo_params};
use crate::merkle_tree::{MerkleHash, MerklePath};
use crate::spiral_db_utils::{
    extract_bucket_from_response, extract_hash_from_response, get_query_idx
};
use crate::tree_pir::SubDbIdx;
use crate::tree_pir::client_coloring::get_sub_indices;
use rayon::prelude::*;
use spiral_rs::client::{Client as SpiralClient, PublicParameters, Query as SpiralQuery};
use spiral_rs::params::Params;
use std::mem::size_of;

pub struct TreePirQuery<'a> {
    pub sub_db_queries: Vec<SpiralQuery<'a>>,
    pub pub_params: PublicParameters<'a>,
}

impl<'a> TreePirQuery<'a> {
    pub fn new(client_params: PublicParameters<'a>) -> Self {
        TreePirQuery {
            sub_db_queries: vec![],
            pub_params: client_params,
        }
    }

    pub fn serialize(&self) -> Vec<u8> {
        let mut result = Vec::new();

        for sub_query in &self.sub_db_queries {
            result.extend(sub_query.serialize());
        }
        result.extend(self.pub_params.serialize());

        result
    }

    pub fn deserialize(params: &'a Params, height: usize, mut data: &[u8]) -> Self {
        let mut sub_db_queries: Vec<SpiralQuery<'a>> = Vec::with_capacity(height);

        for _ in 0..height {
            sub_db_queries.push(SpiralQuery::deserialize(
                params,
                &data[..params.query_bytes()],
            ));
            data = &data[params.query_bytes()..]; // Advances the slide of data
        }

        let pub_params = PublicParameters::deserialize(params, data);

        TreePirQuery {
            sub_db_queries,
            pub_params,
        }
    }
}

pub type PirResponse = Vec<u8>;
// pub struct TreePIRResponse{
//     root_hash: MerkleHash,
//     sub_database_responses: Vec<PirResponse>
// }
pub type TreePirResponse = Vec<PirResponse>;

pub fn serialize_response(params: Params, response: TreePirResponse) -> Vec<u8> {
    todo!()
}

pub fn deserialize_response(params: Params, height: usize, mut data: &[u8]) -> TreePirResponse {
    todo!()
}

/// TODO: serialization and deserialization
pub struct KpirQuery<'a> {
    pub table_queries: Vec<SpiralQuery<'a>>,
    pub pub_params: PublicParameters<'a>, //TODO: reuse parameters passed over from TreePIR
}

#[derive(Clone)]
/// TODO: serialization and deserialization
pub struct KpirResponse {
    pub table_responses: Vec<Vec<u8>>,
    pub stash_response: Vec<KpirBits>,
}

pub struct Client<'a> {
    params: &'a Params,
    spiral_client: SpiralClient<'a>,

    height: usize,
    credential_id: Option<CredentialId>,
    query_leaf_idx: Option<usize>,
    sub_db_indices: Option<Vec<SubDbIdx>>,
}

impl<'a> Client<'a> {
    pub fn init(params: &'a Params, height: usize) -> Self {
        let spiral_client = SpiralClient::init(params);

        Client {
            params,
            spiral_client,
            height,
            credential_id: None,
            query_leaf_idx: None,
            sub_db_indices: None,
        }
    }

    pub fn make_treepir_query(&mut self, leaf_idx: usize) -> TreePirQuery<'a> {
        self.query_leaf_idx = Some(leaf_idx);
        self.sub_db_indices = Some(get_sub_indices(self.height, leaf_idx));

        let pub_params = self.spiral_client.generate_keys();
        let mut query: TreePirQuery = TreePirQuery::new(pub_params);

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
                *query = Some(self.spiral_client.generate_query(get_query_idx(
                    self.params,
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

    /// Will panic if a query hasn't been previously generated
    /// TODO: serialize
    pub fn process_treepir_response(&self, response: TreePirResponse) -> MerklePath {
        self.sub_db_indices
            .as_ref()
            .unwrap()
            .par_iter()
            .map(|sub_db_idx| {
                let decoded_response = self
                    .spiral_client
                    .decode_response(&response[sub_db_idx.color]);
                extract_hash_from_response(
                    self.params,
                    &decoded_response,
                    sub_db_idx.idx,
                )
            })
            .collect()
    }

    /// Creates a keyword PIR query
    pub fn make_kpir_query(&mut self, credential_id: CredentialId) -> KpirQuery<'a> {
        let cuckoo_params = get_cuckoo_params(self.height);
        let buckets_per_db_item = (self.params.db_item_size * 8) / cuckoo_params.bits_per_bucket();
        let pub_params = self.spiral_client.generate_keys();

        let mut query = KpirQuery {
            table_queries: Vec::new(),
            pub_params,
        };

        let num_tables = cuckoo_params.num_tables();
        let mut table_queries: Vec<Option<SpiralQuery>> = Vec::with_capacity(num_tables);
        for _ in 0..num_tables {
            table_queries.push(None);
        }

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
    pub fn process_kpir_response(&self, response: KpirResponse) -> Vec<(usize, crate::keyword_pir::PublicKey)> {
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

                extract_bucket_from_response(
                    self.params,
                    &cuckoo_params,
                    &decoded_response,
                    bucket,
                )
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
                let (leaf_idx, cred_bits, public_key) =
                    from_kpir_entry(&cuckoo_params, entry);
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

    // TODO: serialized versions of get and process kpir response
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

    #[test]
    fn check_response_serialization() {
        todo!()
    }
}
