use crate::spiral_db_utils::{extract_hash_from_response, get_query_idx};
use crate::tree_pir::SubDbIdx;
use crate::merkle_tree::{MerklePath};
use spiral_rs::client::{Client, PublicParameters, Query as SpiralQuery};
use spiral_rs::params::Params;

pub struct TreePirQuery<'a> {
    pub sub_db_queries: Vec<SpiralQuery<'a>>,
    pub public_params: PublicParameters<'a>
}

impl <'a> TreePirQuery<'a> {
    pub fn new(client_params: PublicParameters<'a>) -> Self {
        TreePirQuery {sub_db_queries: vec![], public_params: client_params}
    }

    pub fn serialize(&self) -> Vec<u8> {
        todo!()
    }

    pub fn deserialize(params: &'a Params, mut data: &[u8]) -> Self{
       todo!() 
    }
}

pub type PirResponse = Vec<u8>;
pub type TreePirResponse = Vec<PirResponse>;

pub fn make_query<'a>(client: &'a mut Client, sub_db_indices: &Vec<SubDbIdx>) -> TreePirQuery<'a> {
    let pub_params = client.generate_keys();

    let mut result: TreePirQuery = TreePirQuery::new(pub_params);

    for sub_db_idx in sub_db_indices {
        result.sub_db_queries[sub_db_idx.color] = client.generate_query(get_query_idx(client.params, sub_db_idx.idx));
    }

    result
}


pub fn parse_treepir_response(client: Client, sub_db_indices: Vec<SubDbIdx>, response: TreePirResponse) -> MerklePath{
    let mut result: MerklePath = vec![];

    for sub_db_idx in sub_db_indices {
        result.push(
            extract_hash_from_response(client.params, client.decode_response(&response[sub_db_idx.color]), sub_db_idx.idx)
        );
    }
    
    result
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::tree_pir::client::get_sub_indices;
    use crate::spiral_db_utils::{get_spiral_params};

    #[test]
    fn check_query_serialization() {
        let height= 15;
        let leaf_idx = (1 << height) - 1;
        let params = get_spiral_params(height);
        let mut spiral_client = Client::init(&params);

        let sub_db_indices = get_sub_indices(height, leaf_idx);

        let query = make_query(&mut spiral_client, &sub_db_indices);
        let serialization = query.serialize();

        let deserialization = TreePirQuery::deserialize(&params, &serialization);
        let reserialization = deserialization.serialize();

        assert_eq!(serialization, reserialization);
    }

    #[test]
    fn check_response_serialization() {
        todo!()
    }
}