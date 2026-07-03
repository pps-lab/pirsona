//! Utility Functions for setting up and loading Merkle hashes into Spiral's server-side database structure

use spiral_rs::{aligned_memory::AlignedMemory64, arith::{log2_ceil, recenter, recenter_mod}, params::Params, poly::{PolyMatrix, PolyMatrixNTT, PolyMatrixRaw, from_ntt, to_ntt}, server::PACKED_OFFSET_2, util::{CFG_20_256, calc_index, params_from_json, read_arbitrary_bits, write_arbitrary_bits}};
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
    let hashes_per_db_item = hashes_per_db_item(params);
    let mut sub_location = sub_db_idx % hashes_per_db_item; // Index of the polynomial within the database item

    let rows = params.instances * params.n;
    let cols = params.n;

    let row = sub_location % rows;
    sub_location = sub_location / rows;

    let col = sub_location % cols;
    sub_location = sub_location / cols; // This now stores the sub-location within a polynomial

    let p_bits = log2_ceil(params.pt_modulus) as usize;

    let start_idx = calc_index(
        &[row, col, sub_location * size_of::<MerkleHash>()],
        &[rows, cols, params.poly_len * p_bits / 8] 
    );

    *spiral_pir_response[start_idx..start_idx + size_of::<MerkleHash>()].as_array().unwrap()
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

fn uncenter_mod(val: u64, small_modulus: u64, large_modulus: u64) -> u64 {
    if val > small_modulus {
        assert!(val < large_modulus);
        let result = val + small_modulus - large_modulus;
        assert!(result < small_modulus);
        result
    } else {
        val
    }
}


/// Sets the memory in db corresponding to the data at the index to be the specified hash 
pub fn set_hash_at_idx(params: &Params, db: &mut AlignedMemory64, hash: MerkleHash, hash_idx: usize) {
    // Computing sub-indices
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

    // ------------- Extracts item from the database -------------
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

    // ------------- Converts to raw form -------------
    let mut db_item_raw = PolyMatrixRaw::zero(params, 1, 1);
    from_ntt(&mut db_item_raw, &db_item_ntt);

    // ------------- Edits necessary coefficients within the polynomial -------------
    let p_bits = log2_ceil(params.pt_modulus) as usize; // Number bits per polynomial coefficient
    let starting_bit = sub_location * size_of::<MerkleHash>() * 8;
    let ending_bit = starting_bit + size_of::<MerkleHash>() * 8 - 1;

    let starting_coeff = starting_bit / p_bits;
    let ending_coeff = ending_bit.div_ceil(p_bits);

    let mut coeff_data = vec![0u8; (starting_coeff - ending_coeff + 1).div_ceil(8)];
    let data_slice = coeff_data.as_mut_slice();

    // Puts all of the plaintext bits of the relevant coefficients into one slice
    let mut bit_offs = 0;
    for z in starting_coeff..=ending_coeff {
        let val = uncenter_mod(db_item_raw.data[z], params.pt_modulus, params.modulus);
        write_arbitrary_bits(data_slice, val, bit_offs, p_bits);
        bit_offs += p_bits;
    }

    // Writes the hash into this slice
    bit_offs = starting_bit % p_bits; // Starting offset for the new hash
    for val in hash {
        write_arbitrary_bits(data_slice, val as u64, bit_offs, 8);
        bit_offs += 8;
    }

    // Reads from the hash back into the coefficients
    bit_offs = 0;
    for z in starting_coeff..=ending_coeff {
        let val = read_arbitrary_bits(data_slice, bit_offs, p_bits);
        db_item_raw.data[z] = recenter_mod(val, params.pt_modulus, params.modulus);
        bit_offs += p_bits;
    }

    // ------------- Converts back to NTT form -------------
    to_ntt(&mut db_item_ntt, &db_item_raw);

    // ------------- Writes polynomial back into the database -------------
    for z in 0.. params.poly_len {
        let memory_idx = calc_index(
            &[row, col, z, ii, j],
            &[rows, cols, params.poly_len, num_per, dim0],
        );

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

            // I implicitly assume this about how .to_vec works
            assert_eq!(params.modp_words_per_chunk(), params.poly_len);

            // Checks that each sub-database is large enough to store the required number of Merkle hashes
            let required_hashes = ((1 << height) - 2 + (height - 1)) / height; // Maximum number of hashes in any sub-database
            let storable_hashes = hashes_per_db_item(&params) * (1 << (params.db_dim_1 + params.db_dim_2));
            assert!(required_hashes < storable_hashes);

            let load_factor = (required_hashes as f64) / (storable_hashes as f64);
            println!("Load factor for height {} is {}", height, load_factor);
            // assert!(load_factor > 0.5); // If this doesn't hold, can easily decrease database dimensions to optimize PIR time

            // Byte boundaries get weirs if we can't pack an even number of hashes into each polynomial.
            assert!((params.poly_len * p_bits) % 8 == 0);
            assert!((params.poly_len * p_bits / 8) % size_of::<MerkleHash>() == 0);

            // If modulus isn't a power of 2, packing data into polynomials gets weird
            assert_eq!(params.pt_modulus, 1 << p_bits);

            // We assume this for database packing. Spirals' generate_random_db_and_get_item method also implicitly assumes this.
            //  Spirals' params_from_json will always uphold this.
            assert_eq!(params.crt_count, 2);
            for modulus in params.moduli {
                assert!(modulus < (1 << 32));
            }
        }
    }

    #[test]
    fn test_set_hash_at_idx() {
        // let mut db = AlignedMemory64::new()
        todo!()
    }
}