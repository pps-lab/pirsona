use crate::merkle_tree::{MerkleHash, MerklePath};
use crate::spiral_db_utils::{extract_hash_from_response, get_query_idx, get_spiral_params};
use crate::tree_pir::SubDbIdx;
use crate::tree_pir::client_coloring::get_sub_indices;
use rayon::prelude::*;
use spiral_rs::client::{Client as SpiralClient, PublicParameters, Query as SpiralQuery};
use spiral_rs::params::Params;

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

pub struct Client<'a> {
    params: &'a Params,
    spiral_client: SpiralClient<'a>,

    height: usize,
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
    /// TODO: parallelize
    pub fn parse_treepir_response(&self, response: TreePirResponse) -> MerklePath {
        let mut result: MerklePath = vec![];

        for sub_db_idx in self.sub_db_indices.as_ref().unwrap() {
            result.push(extract_hash_from_response(
                self.params,
                &self
                    .spiral_client
                    .decode_response(&response[sub_db_idx.color]),
                sub_db_idx.idx,
            ));
        }

        result
    }
}

/// TODO: figure out a better way to organize client-side code so that this isn't necessary.
pub fn get_spiral_params_client(height: usize) -> Params {
    get_spiral_params(height)
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::spiral_db_utils::get_spiral_params;

    #[test]
    fn check_query_serialization() {
        let height = 20;
        let leaf_idx = (1 << height) - 1;
        let params = get_spiral_params(height);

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
