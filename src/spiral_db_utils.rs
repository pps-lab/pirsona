//! Utility Functions for setting up and loading Merkle hashes into Spiral's server-side database structure

use spiral_rs::{aligned_memory::AlignedMemory64, params::Params, poly::PolyMatrixNTT, util::{CFG_20_256, calc_index, params_from_json}};
use crate::merkle_tree::MerkleHash;

/// Hardcoded parameters to use for various sub-database sizes
pub fn get_spiral_params(height: usize) -> Params{
    let max_sub_db_size = ((1 << height) - 2 + (height - 1)) / height;
    // TODO: actually do good parameter selection here. In particular for these default parameters the database size makes no sense.
    params_from_json(&CFG_20_256.replace("'", "\""))

    //TODO: add assertions that check the largest possible index actually exists within this database
}

/// The number of Merkle hashes that can be packed into a singular database item or response ciphertext
pub fn hashes_per_db_item(params: &Params) -> usize {
    params.db_item_size / size_of::<MerkleHash>()
}

/// Returns the index of 
pub fn get_query_idx(params: &Params, sub_db_idx: usize) -> usize {
    sub_db_idx / hashes_per_db_item(params)
}

pub fn extract_hash_from_response (params: &Params, spiral_pir_response: Vec<u8>, sub_db_idx: usize)-> MerkleHash {
    todo!()
}

// Sets up an empty database with the size specified by params
pub fn make_empty_db(params: &Params) -> AlignedMemory64 {
    let instances = params.instances;
    let trials = params.n * params.n;
    let dim0 = 1 << params.db_dim_1;
    let num_per = 1 << params.db_dim_2;
    let num_items = dim0 * num_per;
    let db_size_words = instances * trials * num_items * params.poly_len;
    
    AlignedMemory64::new(db_size_words)
}


/// Sets the memory in db corresponding to the data at the index to be the specified hash 
pub fn set_hash_at_idx(params: &Params, db: &mut AlignedMemory64, hash: MerkleHash, idx: usize) {
    // Helper variables
    let instances = params.instances;
    let trials = params.n * params.n;
    let dim0 = 1 << params.db_dim_1;
    let num_per = 1 << params.db_dim_2;
    let num_items = dim0 * num_per;
    let db_size_words = instances * trials * num_items * params.poly_len;

    let ii = idx % num_per;
    let j = idx / num_per;

    // for instance in 0..instances {
    //     for trial in 0..trials {
    //         let 

    //         for z in 0..params.poly_len {
    //             let db_idx = calc_index(
    //         &[instance, trial, z, ii, j],
    //         &[instances, trials, params.poly_len, num_per, dim0],
    //             );


    //         }
    //     }
    // }
    todo!()
}

#[cfg(test)]
mod test {
    use std::ptr::hash;

use spiral_rs::{arith::log2_ceil, poly::{PolyMatrix, PolyMatrixRaw}};
    use crate::spiral_db_utils::*;

    /// Checks the parameters satisfy properties we assume in the rest of this code. 
    /// These assumptions are stronger than those Spiral makes.
    #[test]
    fn check_valid_params() {
        for h in 10..30 {
            let params = get_spiral_params(h);
            
            let sample_matrix = PolyMatrixRaw::zero(&params, params.instances * params.n, params.n);
            let p_bits = log2_ceil(params.pt_modulus) as usize;
            let sample_result = sample_matrix.to_vec(p_bits, params.modp_words_per_chunk());
            let result_bytes = sample_result.len();
            
            // pt_modulus bits * rows * cols * coefficients per poly
            let matrix_bytes = p_bits * params.instances * params.n * params.n * params.poly_len / 8;
            assert!(result_bytes >= matrix_bytes); // Result vector should be at least as large as our matrix data
            assert_eq!(matrix_bytes, params.db_item_size); // Things get weird when the item size is smaller than what we can pack into a matrix
        }
    }
}