//! Utility Functions for setting up and loading Merkle hashes into Spiral's server-side database structure

use spiral_rs::{aligned_memory::AlignedMemory64, params::Params, poly::{PolyMatrix, PolyMatrixNTT, PolyMatrixRaw, from_ntt, to_ntt}, server::PACKED_OFFSET_2, util::{CFG_20_256, calc_index, params_from_json}};
use crate::merkle_tree::MerkleHash;

/// Hardcoded parameters to use for various sub-database sizes
pub fn get_spiral_params(height: usize) -> Params {
    // TODO: actually do good parameter selection here. In particular for these default parameters the database size makes no sense.
    params_from_json(&CFG_20_256.replace("'", "\""))
}

/// The number of Merkle hashes that can be packed into a singular database item or response ciphertext
pub fn hashes_per_db_item(params: &Params) -> usize {
    params.db_item_size / size_of::<MerkleHash>()
}

/// Returns the index of the actual database item we want to retrieve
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
pub fn set_hash_at_idx(params: &Params, db: &mut AlignedMemory64, hash: MerkleHash, hash_idx: usize) {
    // Helper variables
    let hashes_per_db_item = hashes_per_db_item(params);

    let db_item_idx =  hash_idx / hashes_per_db_item;
    let mut sub_location = hash_idx % hashes_per_db_item; // Index of the polynomial within the database item

    let rows = params.instances * params.n;
    let cols = params.n;

    let row = sub_location % rows;
    sub_location = sub_location / rows;

    let col = sub_location % cols;
    sub_location = sub_location / cols; // This now stores the sub-location within a polynomial

    let dim0 = 1 << params.db_dim_1;
    let num_per = 1 << params.db_dim_2;
    let ii = db_item_idx % num_per;
    let j = db_item_idx / num_per;

    // Extracts item from the database
    let mut db_item_ntt = PolyMatrixNTT::zero(params, 1, 1);

    let mask = (1 << PACKED_OFFSET_2) - 1;
    for z in 0..params.poly_len {
        let memory_idx = calc_index(
            &[row, col, z, ii, j],
            &[rows, cols, params.poly_len, num_per, dim0],
        );
        db_item_ntt.data[z] = db[memory_idx] & mask;
        db_item_ntt.data[params.poly_len + z] = (db[memory_idx] >> PACKED_OFFSET_2) & mask;
    }

    // Converts to raw form
    let mut db_item_raw = PolyMatrixRaw::zero(params, 1, 1);
    from_ntt(&mut db_item_raw, &db_item_ntt);

    // Edits desired entry of the database item
    todo!();

    // Converts back to NTT form
    to_ntt(&mut db_item_ntt, &db_item_raw);

    // Writes polynomial back into the database
    for z in 0.. params.poly_len {
        let memory_idx = 0; // TODO: real value

        db[memory_idx] = db_item_ntt.data[z]
            | (db_item_ntt.data[params.poly_len + z] << PACKED_OFFSET_2);
    }
}

#[cfg(test)]
mod test {
    use spiral_rs::{arith::log2_ceil, poly::{PolyMatrix, PolyMatrixRaw}};
    use super::*;

    /// Checks the parameters satisfy properties we assume in the rest of this code. 
    /// These assumptions are stronger than those Spiral makes.
    #[test]
    fn check_valid_params() {
        for height in 15..35 {
            let params = get_spiral_params(height);
            
            // Verifies assumptions about the amount of data we can pack into a matrix 
            let sample_matrix = PolyMatrixRaw::zero(&params, params.instances * params.n, params.n);
            let p_bits = log2_ceil(params.pt_modulus) as usize;
            let sample_result = sample_matrix.to_vec(p_bits, params.modp_words_per_chunk());
            let result_bytes = sample_result.len();
            
            let matrix_bytes = p_bits * params.instances * params.n * params.n * params.poly_len / 8; // pt_modulus bits * rows * cols * coefficients per poly
            assert!(result_bytes >= matrix_bytes); // Result vector should be at least as large as our matrix data
            assert_eq!(matrix_bytes, params.db_item_size); // Things get weird when the item size is smaller than what we can pack into a matrix

            // Checks that each sub-database is large enough to store the required number of Merkle hashes
            let required_hashes = ((1 << height) - 2 + (height - 1)) / height; // Maximum number of hashes in any sub-database
            let storable_hashes = hashes_per_db_item(&params) * (1 << (params.db_dim_1 + params.db_dim_2));
            assert!(required_hashes < storable_hashes);

            let load_factor = (required_hashes as f64) / (storable_hashes as f64);
            println!("Load factor for height {} is {}", height, load_factor);
            // assert!(load_factor > 0.5); // If this doesn't hold, can easily decrease database dimensions to optimize PIR time


            // Byte boundaries get weirs if we can't pack an even number of hashes into each polynomial.
            assert!((params.poly_len * p_bits / 8) % size_of::<MerkleHash>() == 0);

            // We assume this for database packing. Spirals' generate_random_db_and_get_item method also implicitly assumes this.
            //  Spirals' params_from_json will always uphold this.
            assert_eq!(params.crt_count, 2);
            for modulus in params.moduli {
                assert!(modulus < (1 << 32));
            }
        }
    }
}