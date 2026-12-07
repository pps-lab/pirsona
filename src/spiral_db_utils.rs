//! Utility Functions for setting up and loading Merkle hashes into Spiral's server-side database structure
use crate::{
    keyword_pir::{CuckooKpirParams, KpirBits, CuckooTable, from_kpir_entry},
    merkle_tree::MerkleHash,
};
use rayon::prelude::*;
use spiral_rs::{
    aligned_memory::AlignedMemory64,
    arith::{log2_ceil, recenter_mod},
    client::{PublicParameters, Query},
    params::Params,
    poly::{PolyMatrix, PolyMatrixNTT, PolyMatrixRaw, from_ntt_alloc, to_ntt},
    server::PACKED_OFFSET_2,
    util::{calc_index, params_from_json, read_arbitrary_bits, write_arbitrary_bits},
};
#[cfg(not(feature = "parallel-query"))]
use spiral_rs::server::process_query;
use std::mem::size_of;

// Dimension splits minimize measured default server evaluation time at fixed capacity.
// See benchmarks/spiral-dimensions.csv for the per-split timings.
pub const MB_1: &'static str = r#"
    {'n': 1,
    'nu_1': 5,
    'nu_2': 4,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1}
"#;

pub const MB_2: &'static str = r#"
    {'n': 1,
    'nu_1': 6,
    'nu_2': 4,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1}
"#;

pub const MB_4: &'static str = r#"
    {'n': 1,
    'nu_1': 7,
    'nu_2': 4,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1,
    'version': 1}
"#;

pub const MB_8: &'static str = r#"
    {'n': 1,
    'nu_1': 7,
    'nu_2': 5,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1}
"#;

pub const MB_17: &'static str = r#"
    {'n': 1,
    'nu_1': 7,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1}
"#;

pub const MB_34: &'static str = r#"
    {'n': 1,
    'nu_1': 8,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1}
"#;

pub const MB_67: &'static str = r#"
    {'n': 1,
    'nu_1': 8,
    'nu_2': 7,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1}
"#;

pub const MB_134: &'static str = r#"
    {'n': 2,
    'nu_1': 9,
    'nu_2': 5,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1}
"#;

/// Note: this is equal to CFG_20_256 from Spiral's code
pub const MB_268: &'static str = r#"
    {'n': 2,
    'nu_1': 9,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1
    }
"#;

pub const MB_536: &'static str = r#"
    {'n': 2,
    'nu_1': 10,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1
    }
"#;

pub const GB_1: &'static str = r#"
    {'n': 2,
    'nu_1': 10,
    'nu_2': 7,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1
    }
"#;

pub const TESTING_HARD: &'static str = r#"
    {'n': 2,
    'nu_1': 9,
    'nu_2': 6,
    'p': 128,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 4,
    't_exp_left': 8,
    't_exp_right': 56,
    'instances': 1}
"#;

// These presets were selected using the historical independence heuristic.
// Sparse boundary queries have exceeded its predicted error envelope.
// Uses all 11 KPIR tables plus the mapped tree height. MB_1 uses height 19.
// Keeps each size preset's ring, plaintext capacity and item size.
// Version 1 enables expansion-key reuse in the pinned upstream dependency.
// The local patch retains the original packing format.
// These bounds use the earlier Gaussian-key model requested for this search.
// Retrieval is checked with direct key and query objects.
/// Historical heuristic: 30 responses, log2 estimate -43.457797, 1679656 bytes.
pub const MB_1_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 7,
    'nu_2': 2,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 5,
    't_exp_right': 5,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

/// Historical heuristic: 30 responses, log2 estimate -47.238759, 1712424 bytes.
pub const MB_2_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 6,
    'nu_2': 4,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 15,
    't_conv': 3,
    't_exp_left': 6,
    't_exp_right': 6,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_4_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 8,
    'nu_2': 3,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 19,
    't_conv': 3,
    't_exp_left': 6,
    't_exp_right': 6,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

/// Historical heuristic: 32 responses, log2 estimate -44.976962, 1949032 bytes.
pub const MB_8_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 8,
    'nu_2': 4,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 6,
    't_exp_right': 6,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_17_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 7,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 19,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

/// Historical heuristic: 34 responses, log2 estimate -40.712755, 2144168 bytes.
pub const MB_34_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 6,
    'nu_2': 8,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_67_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 9,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 22,
    't_gsw': 19,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

/// Historical heuristic: 36 responses, log2 estimate -41.568626, 2790888 bytes.
pub const MB_134_NETWORK: &str = r#"{
    'n': 2,
    'nu_1': 7,
    'nu_2': 7,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 8192,
    'version': 1
}"#;

// t_conv=4 and q2_bits=20 were selected by dense/sparse noise measurements
// against regular MB_268. The KPIR preset shares this setup.
pub const MB_268_NETWORK: &str = r#"{
    'n': 2,
    'nu_1': 10,
    'nu_2': 5,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 12,
    't_conv': 4,
    't_exp_left': 9,
    't_exp_right': 9,
    'instances': 1,
    'db_item_size': 8192,
    'version': 1
}"#;

/// Historical heuristic: 38 responses, log2 estimate -51.645394, 2883536 bytes.
pub const MB_536_NETWORK: &str = r#"{
    'n': 2,
    'nu_1': 8,
    'nu_2': 8,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 8192,
    'version': 1
}"#;

// t_conv=5 reduces sparse boundary noise while retaining shared expansion keys.
// See benchmarks/spiral-conservative-network-noise-fits.csv.
pub const GB_1_NETWORK: &str = r#"{
    'n': 2,
    'nu_1': 10,
    'nu_2': 7,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 5,
    't_exp_left': 16,
    't_exp_right': 16,
    'instances': 1,
    'db_item_size': 8192,
    'version': 1
}"#;

// KPIR shapes selected from the measured feasible layouts.
pub const MB_2_KPIR_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 8,
    'nu_2': 3,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 15,
    't_conv': 3,
    't_exp_left': 6,
    't_exp_right': 6,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_4_KPIR_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 8,
    'nu_2': 3,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 19,
    't_conv': 3,
    't_exp_left': 6,
    't_exp_right': 6,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_8_KPIR_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 8,
    'nu_2': 4,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 6,
    't_exp_right': 6,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_17_KPIR_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 8,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 19,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_34_KPIR_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 8,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_67_KPIR_NETWORK: &str = r#"{
    'n': 1,
    'nu_1': 9,
    'nu_2': 6,
    'p': 256,
    'q2_bits': 22,
    't_gsw': 19,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 2048,
    'version': 1
}"#;

pub const MB_134_KPIR_NETWORK: &str = r#"{
    'n': 2,
    'nu_1': 8,
    'nu_2': 7,
    'p': 256,
    'q2_bits': 19,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 8192,
    'version': 1
}"#;

pub const MB_268_KPIR_NETWORK: &str = r#"{
    'n': 2,
    'nu_1': 10,
    'nu_2': 5,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 12,
    't_conv': 4,
    't_exp_left': 9,
    't_exp_right': 9,
    'instances': 1,
    'db_item_size': 8192,
    'version': 1
}"#;

pub const MB_536_KPIR_NETWORK: &str = r#"{
    'n': 2,
    'nu_1': 8,
    'nu_2': 8,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 29,
    't_conv': 3,
    't_exp_left': 7,
    't_exp_right': 7,
    'instances': 1,
    'db_item_size': 8192,
    'version': 1
}"#;

pub const GB_1_KPIR_NETWORK: &str = r#"{
    'n': 2,
    'nu_1': 10,
    'nu_2': 7,
    'p': 256,
    'q2_bits': 20,
    't_gsw': 8,
    't_conv': 5,
    't_exp_left': 16,
    't_exp_right': 16,
    'instances': 1,
    'db_item_size': 8192,
    'version': 1
}"#;

pub fn get_spiral_mb_params(num_mb: usize) -> Params {
    let param_str = match num_mb {
        1 => MB_1,
        2 => MB_2,
        4 => MB_4,
        8 => MB_8,
        17 => MB_17,
        34 => MB_34,
        67 => MB_67,
        134 => MB_134,
        268 => MB_268,
        536 => MB_536,
        1000 => GB_1,
        _ => todo!("Default parameter sets for databases of this size have not been chosen")
    };
    
    params_from_json(&param_str.replace("'", "\""))
}

/// Selected protocol parameters, cached for the ten supported heights.
/// The setup shape covers the expansion rounds of both query shapes.
pub fn protocol_params(height: usize) -> &'static (Params, Params, Params) {
    static PARAMS: std::sync::OnceLock<Vec<(Params, Params, Params)>> = std::sync::OnceLock::new();
    assert!((19..=28).contains(&height), "unsupported tree height");
    &PARAMS.get_or_init(|| {
        let presets = [MB_2_NETWORK, MB_4_NETWORK, MB_8_NETWORK, MB_17_NETWORK,
            MB_34_NETWORK, MB_67_NETWORK, MB_134_NETWORK, MB_268_NETWORK,
            MB_536_NETWORK, GB_1_NETWORK];
        let kpir_presets = [MB_2_KPIR_NETWORK, MB_4_KPIR_NETWORK, MB_8_KPIR_NETWORK,
            MB_17_KPIR_NETWORK, MB_34_KPIR_NETWORK, MB_67_KPIR_NETWORK,
            MB_134_KPIR_NETWORK, MB_268_KPIR_NETWORK, MB_536_KPIR_NETWORK, GB_1_KPIR_NETWORK];
        presets.iter().zip(kpir_presets).map(|(json, kpir_json)| {
            let tree = params_from_json(&json.replace(char::from(39), "\""));
            let kpir = params_from_json(&kpir_json.replace(char::from(39), "\""));
            let mut setup = tree.clone();
            setup.db_dim_1 = tree.db_dim_1.max(kpir.db_dim_1);
            setup.db_dim_2 = tree.db_dim_2.max(kpir.db_dim_2);
            (tree, kpir, setup)
        }).collect()
    })[height - 19]
}

pub fn get_spiral_treepir_params(height: usize) -> Params {
    protocol_params(height).0.clone()
}

pub fn get_spiral_kpir_params(height: usize) -> Params {
    protocol_params(height).1.clone()
}

/// Reuse a setup for a smaller database with the same non-dimension parameters.
/// The smaller client must use the original client's secret keys.
///
/// Pass truncated keys directly to the server. Dropping matrices changes
/// the positions in the setup seed's random stream, so a truncated result
/// cannot be round-tripped through Spiral's seeded serialization.
pub fn truncate_public_parameters<'a>(
    large: &Params,
    public_params: &PublicParameters<'_>,
    small: &'a Params,
) -> Result<PublicParameters<'a>, &'static str> {
    let mut expected = large.clone();
    expected.db_dim_1 = small.db_dim_1;
    expected.db_dim_2 = small.db_dim_2;
    if &expected != small {
        return Err("Spiral parameters differ outside the database dimensions");
    }
    if small.num_items() >= large.num_items() {
        return Err("target database must have fewer items than the source");
    }

    let rebind = |matrix: &PolyMatrixNTT<'_>| PolyMatrixNTT {
        params: small,
        rows: matrix.rows,
        cols: matrix.cols,
        data: matrix.data.clone(),
    };
    let copy_prefix = |keys: &Option<Vec<PolyMatrixNTT<'_>>>, count| {
        keys.as_ref()
            .and_then(|keys| keys.get(..count))
            .map(|keys| keys.iter().map(rebind).collect())
            .ok_or("source setup has too few expansion keys for the target")
    };
    let (left, right) = if small.expand_queries {
        if small.db_dim_2 == 0 && small.t_exp_left != small.t_exp_right {
            return Err("Spiral requires equal expansion lengths without folding");
        }
        let left = copy_prefix(&public_params.v_expansion_left, small.g())?;
        let right = if small.version > 0 && small.t_exp_left == small.t_exp_right {
            None
        } else {
            Some(copy_prefix(
                &public_params.v_expansion_right,
                small.stop_round() + 1,
            )?)
        };
        (Some(left), right)
    } else {
        (None, None)
    };

    let key_count = |keys: &Option<Vec<_>>| keys.as_ref().map(Vec::len);
    let same_key_counts = key_count(&left) == key_count(&public_params.v_expansion_left)
        && key_count(&right) == key_count(&public_params.v_expansion_right);
    Ok(PublicParameters {
        v_packing: public_params.v_packing.iter().map(rebind).collect(),
        v_expansion_left: left,
        v_expansion_right: right,
        v_conversion: public_params
            .v_conversion
            .as_ref()
            .map(|keys| keys.iter().map(rebind).collect()),
        seed: public_params.seed.filter(|_| same_key_counts),
    })
}

/// The number of Merkle hashes that can be packed into a singular database item or response ciphertext
pub fn items_per_ctxt(params: &Params, item_size: usize) -> usize {
    params.db_item_size / item_size
}

/// Returns the index of the actual database item we want to retrieve
pub fn get_query_idx(params: &Params, item_size: usize, sub_db_idx: usize) -> usize {
    sub_db_idx / items_per_ctxt(params, item_size)
}

pub fn extract_hash_from_response(
    params: &Params,
    spiral_pir_response: &Vec<u8>,
    sub_db_idx: usize,
) -> MerkleHash {
    let hashes_per_db_item = items_per_ctxt(params, size_of::<MerkleHash>());
    let mut sub_location = sub_db_idx % hashes_per_db_item; // Index of the hash within the database item

    let rows = params.instances * params.n;
    let cols = params.n;
    let hashes_per_poly = hashes_per_db_item / rows / cols;

    let poly_loc = sub_location % hashes_per_poly;
    sub_location = sub_location / hashes_per_poly;
    let col = sub_location % cols;
    let row = sub_location / cols;

    let p_bits = log2_ceil(params.pt_modulus) as usize;

    let start_idx = calc_index(
        &[row, col, poly_loc * size_of::<MerkleHash>()],
        &[rows, cols, params.poly_len * p_bits / 8],
    );

    *spiral_pir_response[start_idx..start_idx + size_of::<MerkleHash>()]
        .as_array()
        .unwrap()
}

/// Extracts all items from a bucket, and returns them as a vector of (leaf idx, credential id bits)
pub fn extract_bucket_from_response(
    params: &Params,
    cuckoo_params: &CuckooKpirParams,
    spiral_pir_response: &Vec<u8>,
    bucket: usize,
) -> Vec<(usize, usize, crate::keyword_pir::PublicKey)> {
    let entries_per_bucket = cuckoo_params.bucket_size();
    let entry_bits = cuckoo_params.kpir_entry_bits();
    let bucket_bits = cuckoo_params.bits_per_bucket();
    let buckets_per_db_item = (params.item_size() * 8) / bucket_bits;

    let bucket_in_db_item = bucket % buckets_per_db_item;

    let mut result = Vec::with_capacity(entries_per_bucket);
    let mut bit_offs = bucket_in_db_item * bucket_bits;
    for _ in 0..entries_per_bucket {
        let mut entry = vec![0u8; entry_bits.div_ceil(8)];
        copy_bits_into_buffer(&mut entry, 0, spiral_pir_response, bit_offs, entry_bits);
        result.push(from_kpir_entry(cuckoo_params, &entry));
        bit_offs += entry_bits;
    }

    result
}

fn copy_bits_into_buffer(dst: &mut [u8], dst_bit_offs: usize, src: &[u8], src_bit_offs: usize, len: usize) {
    for bit_idx in 0..len {
        let src_abs_bit = src_bit_offs + bit_idx;
        let src_byte_idx = src_abs_bit / 8;
        let src_bit_in_byte = src_abs_bit % 8;
        let src_bit = (src[src_byte_idx] >> src_bit_in_byte) & 1;

        let dst_abs_bit = dst_bit_offs + bit_idx;
        let dst_byte_idx = dst_abs_bit / 8;
        let dst_bit_in_byte = dst_abs_bit % 8;
        let dst_mask = 1u8 << dst_bit_in_byte;

        if src_bit == 1 {
            dst[dst_byte_idx] |= dst_mask;
        } else {
            dst[dst_byte_idx] &= !dst_mask;
        }
    }
}

/// Undoes the centering Spiral applies to raw data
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

/// A database that can be queried by Spiral.
pub struct SpiralDb {
    db: AlignedMemory64,
}

impl SpiralDb {
    // Sets up an empty database with the size specified by params
    pub fn make_empty(params: &Params) -> SpiralDb {
        let instances = params.instances;
        let trials = params.n * params.n;
        let dim0 = 1 << params.db_dim_1;
        let num_per = 1 << params.db_dim_2;
        let num_items = dim0 * num_per;
        let db_size_words = instances * trials * num_items * params.poly_len;

        let db = AlignedMemory64::new(db_size_words);

        SpiralDb { db }
    }

    pub fn len(&self) -> usize {
        self.db.len()
    }

    /// Retrieves the polynomial stored in the database at the given row, col, ii and j offsets.
    /// Will return this as a 1 by 1 PolyMatrix
    fn get_poly<'a>(
        &self,
        params: &'a Params,
        row: usize,
        col: usize,
        ii: usize,
        j: usize,
    ) -> PolyMatrixNTT<'a> {
        let rows = params.instances * params.n;
        let cols = params.n;
        let dim0 = 1 << params.db_dim_1;
        let num_per = 1 << params.db_dim_2;

        let mut result = PolyMatrixNTT::zero(&params, 1, 1);

        let mask = (1 << PACKED_OFFSET_2) - 1;
        let mut memory_idx = calc_index(
            &[row, col, 0, ii, j],
            &[rows, cols, params.poly_len, num_per, dim0],
        );

        for z in 0..params.poly_len {
            result.data[z] = self.db[memory_idx] & mask;
            result.data[params.poly_len + z] = (self.db[memory_idx] >> PACKED_OFFSET_2) & mask;

            memory_idx += num_per * dim0;
        }
        result
    }

    /// Sets a polynomial at the provided index within the database. Polynomial input provided as a 1 by 1 PolyMatrixNTT
    fn set_poly(
        &mut self,
        params: &Params,
        poly: &PolyMatrixNTT,
        row: usize,
        col: usize,
        ii: usize,
        j: usize,
    ) {
        assert!(poly.rows == 1);
        assert!(poly.cols == 1);

        let rows = params.instances * params.n;
        let cols = params.n;
        let dim0 = 1 << params.db_dim_1;
        let num_per = 1 << params.db_dim_2;

        let mut memory_idx = calc_index(
            &[row, col, 0, ii, j],
            &[rows, cols, params.poly_len, num_per, dim0],
        );

        for z in 0..params.poly_len {
            self.db[memory_idx] =
                poly.data[z] | (poly.data[params.poly_len + z] << PACKED_OFFSET_2);
            memory_idx += num_per * dim0;
        }
    }

    /// Sets the memory in db corresponding to the data at the index to be the specified
    pub fn set_kpir_item_at_idx(
        &mut self,
        params: &Params,
        cuckoo_params: &CuckooKpirParams,
        bucket: usize,
        idx_within_bucket: usize,
        new_value: KpirBits,
    ) {
        // Note: implementation looks horrible because KPIR elements don't necessarily respect polynomial boundaries (they're only guaranteed to respect database item boundaries)
        let buckets_per_db_item = (params.db_item_size * 8) / cuckoo_params.bits_per_bucket();
        let db_item_idx = bucket / buckets_per_db_item;
        let bucket_in_db_item = bucket % buckets_per_db_item;

        let cols = params.n;
        let num_per = 1 << params.db_dim_2;

        let p_bits = log2_ceil(params.pt_modulus) as usize;
        let poly_bits = params.poly_len * p_bits;

        let kpir_entry_bits = cuckoo_params.kpir_entry_bits();
        let bucket_bits = cuckoo_params.bits_per_bucket();
        let item_start_bit = bucket_in_db_item * bucket_bits + idx_within_bucket * kpir_entry_bits;
        let item_end_bit = item_start_bit + kpir_entry_bits - 1;

        let first_poly = item_start_bit / poly_bits;
        let last_poly = item_end_bit / poly_bits;

        let ii = db_item_idx % num_per;
        let j = db_item_idx / num_per;

        for poly_loc in first_poly..=last_poly {
            let row = poly_loc / cols;
            let col = poly_loc % cols;

            let poly_start_bit = poly_loc * poly_bits;
            let poly_end_bit = poly_start_bit + poly_bits - 1;

            let overlap_start = item_start_bit.max(poly_start_bit);
            let overlap_end = item_end_bit.min(poly_end_bit);
            let overlap_len = overlap_end - overlap_start + 1;

            let starting_bit = overlap_start - poly_start_bit;
            let ending_bit = overlap_end - poly_start_bit;
            let starting_coeff = starting_bit / p_bits;
            let ending_coeff = ending_bit / p_bits;

            let mut db_item_ntt = self.get_poly(params, row, col, ii, j);
            let mut db_item_raw = from_ntt_alloc(&db_item_ntt);

            let mut coeff_data = vec![0u8; (ending_coeff - starting_coeff + 1).div_ceil(8) + 64];
            let data_slice = coeff_data.as_mut_slice();

            let mut bit_offs = 0;
            for z in starting_coeff..=ending_coeff {
                let val = uncenter_mod(db_item_raw.data[z], params.pt_modulus, params.modulus);
                write_arbitrary_bits(data_slice, val, bit_offs, p_bits);
                bit_offs += p_bits;
            }

            let segment_start = overlap_start - item_start_bit;
            copy_bits_into_buffer(
                data_slice,
                starting_bit % p_bits,
                &new_value,
                segment_start,
                overlap_len,
            );

            bit_offs = 0;
            for z in starting_coeff..=ending_coeff {
                let val = read_arbitrary_bits(data_slice, bit_offs, p_bits);
                db_item_raw.data[z] = recenter_mod(val, params.pt_modulus, params.modulus);
                bit_offs += p_bits;
            }

            to_ntt(&mut db_item_ntt, &db_item_raw);
            self.set_poly(params, &db_item_ntt, row, col, ii, j);
        }
    }

    /// Sets the memory in db corresponding to the data at the index to be the specified hash. Assumes index is a valid index within the database
    pub fn set_hash_at_idx(&mut self, params: &Params, item: MerkleHash, item_idx: usize) {
        // Computing sub-indices
        let hashes_per_db_item = items_per_ctxt(params, size_of::<MerkleHash>());
        let db_item_idx = item_idx / hashes_per_db_item;
        let mut sub_location = item_idx % hashes_per_db_item; // Index of the polynomial within the database item

        let rows = params.instances * params.n;
        let cols = params.n;
        let hashes_per_poly = hashes_per_db_item / rows / cols;

        let poly_loc = sub_location % hashes_per_poly;
        sub_location = sub_location / hashes_per_poly;
        let col = sub_location % cols;
        let row = sub_location / cols;

        let num_per = 1 << params.db_dim_2;
        let ii = db_item_idx % num_per;
        let j = db_item_idx / num_per;

        // ------------- Extracts item from the database -------------
        let mut db_item_ntt = self.get_poly(params, row, col, ii, j);

        // ------------- Converts to raw form -------------
        let mut db_item_raw = from_ntt_alloc(&db_item_ntt);

        // ------------- Edits necessary coefficients within the polynomial -------------
        let p_bits = log2_ceil(params.pt_modulus) as usize; // Number bits per polynomial coefficient
        let starting_bit = poly_loc * size_of::<MerkleHash>() * 8;
        let ending_bit = starting_bit + size_of::<MerkleHash>() * 8 - 1;

        let starting_coeff = starting_bit / p_bits;
        let ending_coeff = ending_bit / p_bits;

        let mut coeff_data = vec![0u8; (ending_coeff - starting_coeff + 1).div_ceil(8) + 64];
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
        for val in item {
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
        self.set_poly(params, &db_item_ntt, row, col, ii, j);
    }

    pub fn from_kpir_table(
        params: &Params,
        cuckoo_params: &CuckooKpirParams,
        items: &CuckooTable,
    ) -> SpiralDb {
        let p_bits = log2_ceil(params.pt_modulus) as usize;
        let bytes_per_poly = params.poly_len * p_bits / 8;

        let kpir_buckets_per_db_item = (params.db_item_size * 8) / cuckoo_params.bits_per_bucket();
        let kpir_entries_per_db_item = kpir_buckets_per_db_item * cuckoo_params.bucket_size();
        let kpir_entry_len = cuckoo_params.kpir_entry_bits();

        let zero_bits = vec![0; cuckoo_params.kpir_entry_bits().div_ceil(8)];

        Self::from_data_chunks(
            params,
            items.chunks(kpir_entries_per_db_item),
            params.instances * params.n * params.n,
            |items| {
                // Packs a set of items into a buffer corresponding to a database item
                let mut buf = vec![0u8; params.item_size() + 64];
                let mut bit_offs = 0;
                for item_opt in items {
                    let entry = if let Some(item) = item_opt {
                        item.to_kpir_entry(cuckoo_params)
                    } else {
                        zero_bits.clone()
                    };

                    copy_bits_into_buffer(
                        &mut buf,
                        bit_offs,
                        &entry,
                        0,
                        kpir_entry_len,
                    );
                    bit_offs += kpir_entry_len;
                }
                buf.chunks_exact(bytes_per_poly) // Removes the extra 64 bytes of padding
                    .map(|poly| poly.to_vec())
                    .collect()
            },
        )
    }

    /// Makes a database with the given hashes. No guarantees for what the data outside of the provided hashes will be.
    pub fn from_hashes(params: &Params, items: &Vec<MerkleHash>) -> SpiralDb {
        let rows = params.instances * params.n;
        let cols = params.n;
        let hashes_per_db_item = items_per_ctxt(&params, size_of::<MerkleHash>());
        let hashes_per_poly = hashes_per_db_item / rows / cols;

        Self::from_data_chunks(params, items.chunks(hashes_per_poly), 1, |chunk| {
            let mut buffer: Vec<u8> = chunk.iter().flatten().copied().collect();
            buffer.resize(params.poly_len + 64, 0);
            vec![buffer]
        })
    }

    pub fn from_packed_data_iterator<'a, I>(params: &Params, packed_data: I) -> SpiralDb
    where
        I: Iterator<Item = Vec<u8>>,
    {
        Self::from_data_chunks(params, packed_data, 1, |poly| vec![poly])
    }

    /// Packs chunks and transforms their polynomials in parallel, retaining input order.
    /// Batches bound temporary storage independently of the database size. The iterator
    /// itself stays on the calling thread, so it does not need to implement Send.
    fn from_data_chunks<I, F>(
        params: &Params,
        mut chunks: I,
        polys_per_chunk: usize,
        pack_chunk: F,
    ) -> SpiralDb
    where
        I: Iterator,
        I::Item: Send,
        F: Fn(I::Item) -> Vec<Vec<u8>> + Sync,
    {
        let rows = params.instances * params.n;
        let cols = params.n;
        let num_per = 1 << params.db_dim_2;
        let mut result = Self::make_empty(params);
        let p_bits = log2_ceil(params.pt_modulus) as usize;

        // Aim for several tasks per worker, with at most 4 MiB of staged NTT
        // data (or one input chunk if it alone exceeds that budget). Nested
        // database builders share Rayon's pool rather than spawning more threads.
        let ntt_bytes_per_poly = params.poly_len * params.crt_count * size_of::<u64>();
        let batch_polys = (4 * rayon::current_num_threads())
            .min((4 * 1024 * 1024 / ntt_bytes_per_poly).max(1));
        let batch_chunks = (batch_polys / polys_per_chunk).max(1);
        let mut poly_loc = 0;
        loop {
            let batch: Vec<_> = chunks.by_ref().take(batch_chunks).collect();
            if batch.is_empty() {
                break;
            }

            // Both parallel collections are indexed: scheduling must not change
            // the association between source entries and database positions.
            let packed: Vec<_> = batch.into_par_iter().map(&pack_chunk).collect();
            let packed: Vec<_> = packed.into_iter().flatten().collect();
            assert!(
                poly_loc + packed.len() <= rows * cols * params.num_items(),
                "packed data exceeds Spiral database capacity"
            );
            let transformed: Vec<_> = packed
                .into_par_iter()
                .with_min_len(2)
                .map_init(
                    || PolyMatrixRaw::zero(params, 1, 1),
                    |poly_raw, bytes| {
                        for z in 0..params.poly_len {
                            let val = read_arbitrary_bits(&bytes, z * p_bits, p_bits);
                            poly_raw.data[z] = recenter_mod(val, params.pt_modulus, params.modulus);
                        }
                        poly_raw.ntt()
                    },
                )
                .collect();

            // Coefficients of different polynomials are interleaved in the server
            // layout. Scatter sequentially to retain safe, exclusive access to db.
            for poly_ntt in transformed {
                let db_item_idx = poly_loc / rows / cols;
                let col = poly_loc % cols;
                let row = (poly_loc / cols) % rows;
                let ii = db_item_idx % num_per;
                let j = db_item_idx / num_per;
                result.set_poly(params, &poly_ntt, row, col, ii, j);
                poly_loc += 1;
            }
        }

        result
    }

    /// Answers a Spiral query against this sub-database.
    ///
    /// With the `parallel-query` feature this uses [`crate::parallel_query`],
    /// which returns identical bytes but spreads one query across many cores.
    /// Upstream's version only parallelises over `params.instances`, which is 1
    /// for every parameter set here.
    pub fn process_query(
        &self,
        params: &Params,
        client_params: &PublicParameters,
        query: &Query,
    ) -> Vec<u8> {
        #[cfg(feature = "parallel-query")]
        {
            crate::parallel_query::process_query(params, client_params, query, self.db.as_slice())
        }
        #[cfg(not(feature = "parallel-query"))]
        {
            process_query(params, client_params, query, self.db.as_slice())
        }
    }
}

impl PartialEq for SpiralDb {
    fn eq(&self, other: &Self) -> bool {
        self.db.as_slice() == other.db.as_slice()
    }
}

#[macro_export]
macro_rules! profile_func {
    ($s:expr, $c:expr) => {
        // Starts profiler
        let guard = ProfilerGuard::new(1000).expect("OS Blocked Profiler. Try changing paranoid level with sudo sysctl -w kernel.perf_event_paranoid=-1");

        $c;

        println!("Building report...");
        if let Ok(report) = guard.report().build() {
            let file = File::create(format!("{}.svg", $s)).unwrap();
            report.flamegraph(file).unwrap();
            println!("Success!");
        } else {
            println!("Error: Profiler ran, but failed to build the report.");
        }
    };
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::keyword_pir::{Credential, PUBLIC_KEY_BITS, get_cuckoo_params};
    use rand::RngExt;
    use spiral_rs::{
        arith::log2_ceil, client::Client as SpiralClient, poly::{PolyMatrix, PolyMatrixRaw, from_ntt_alloc}, server, util::CFG_20_256,
    };

    fn construction_test_params(n: usize, instances: usize, p: u64) -> Params {
        params_from_json(&format!(
            r#"{{
            "n": {n}, "nu_1": 3, "nu_2": 3, "p": {p}, "instances": {instances},
            "q2_bits": 20, "t_gsw": 8, "t_conv": 4,
            "t_exp_left": 8, "t_exp_right": 56
        }}"#
        ))
    }

    // The original serial construction, kept independent of the parallel helper
    // to catch reordering, batch-boundary and transposed-layout regressions.
    fn serial_packed_database(params: &Params, packed: &[Vec<u8>]) -> SpiralDb {
        let mut db = SpiralDb::make_empty(params);
        let rows = params.instances * params.n;
        let cols = params.n;
        let num_per = 1 << params.db_dim_2;
        let p_bits = log2_ceil(params.pt_modulus) as usize;
        for (loc, bytes) in packed.iter().enumerate() {
            let mut raw = PolyMatrixRaw::zero(params, 1, 1);
            for z in 0..params.poly_len {
                raw.data[z] = recenter_mod(
                    read_arbitrary_bits(bytes, z * p_bits, p_bits),
                    params.pt_modulus,
                    params.modulus,
                );
            }
            let item = loc / rows / cols;
            db.set_poly(
                params,
                &raw.ntt(),
                (loc / cols) % rows,
                loc % cols,
                item % num_per,
                item / num_per,
            );
        }
        db
    }

    #[test]
    fn parallel_packed_database_matches_serial() {
        for workers in [1, 4] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            pool.install(|| {
                for (n, instances, p) in [(1, 1, 256), (2, 1, 128), (2, 2, 256)] {
                    let params = construction_test_params(n, instances, p);
                    let count = params.num_items() * instances * n * n;
                    let bytes_per_poly = params.poly_len * log2_ceil(p) as usize / 8;
                    let packed: Vec<Vec<u8>> = (0..count)
                        .map(|i| {
                            let mut bytes: Vec<_> = (0..bytes_per_poly)
                                .map(|j| (i * 43 + j * 17 + i / 7) as u8)
                                .collect();
                            bytes.resize(bytes_per_poly + 64, 0);
                            bytes
                        })
                        .collect();
                    for len in [0, count - 1, count] {
                        let actual = SpiralDb::from_packed_data_iterator(
                            &params,
                            packed[..len].iter().cloned(),
                        );
                        let expected = serial_packed_database(&params, &packed[..len]);
                        assert!(
                            actual == expected,
                            "workers={workers}, n={n}, instances={instances}, p={p}, len={len}"
                        );
                    }
                }
            });
        }
    }

    #[test]
    fn parallel_hash_database_matches_serial_in_nested_pool() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        pool.install(|| {
            // Exercise nested parallel database construction using the same pool.
            [(1, 1, 256), (2, 1, 128), (2, 2, 256)]
                .into_par_iter()
                .for_each(|(n, instances, p)| {
                    let params = construction_test_params(n, instances, p);
                    let hashes_per_poly = params.poly_len * log2_ceil(p) as usize / 8 / 32;
                    let hashes: Vec<MerkleHash> = (0..hashes_per_poly * 37 + 3)
                        .map(|i| std::array::from_fn(|j| (i * 13 + j * 7) as u8))
                        .collect();
                    let packed: Vec<_> = hashes
                        .chunks(hashes_per_poly)
                        .map(|chunk| {
                            let mut bytes: Vec<_> = chunk.iter().flatten().copied().collect();
                            bytes.resize(params.poly_len + 64, 0);
                            bytes
                        })
                        .collect();
                    assert!(
                        SpiralDb::from_hashes(&params, &hashes)
                            == serial_packed_database(&params, &packed)
                    );
                    assert!(
                        SpiralDb::from_hashes(&params, &vec![]) == SpiralDb::make_empty(&params)
                    );
                });
        });
    }

    #[test]
    fn parallel_kpir_database_matches_serial() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        pool.install(|| {
            let cuckoo = get_cuckoo_params(20);
            for (n, instances, p) in [(1, 1, 256), (2, 1, 128), (2, 2, 256)] {
                let params = construction_test_params(n, instances, p);
                let entries_per_item =
                    params.db_item_size * 8 / cuckoo.bits_per_bucket() * cuckoo.bucket_size();
                let items: Vec<_> = (0..entries_per_item * 19 + 1)
                    .map(|i| {
                        if i % 3 == 0 {
                            None
                        } else {
                            Some(Credential::new(i, [i as u8; 33], i.to_le_bytes().to_vec()))
                        }
                    })
                    .collect();
                let bytes_per_poly = params.poly_len * log2_ceil(p) as usize / 8;
                let packed: Vec<_> = items
                    .chunks(entries_per_item)
                    .flat_map(|chunk| {
                        let mut buf = vec![0; params.item_size() + 64];
                        for (i, item) in chunk.iter().enumerate() {
                            if let Some(cred) = item {
                                copy_bits_into_buffer(
                                    &mut buf,
                                    i * cuckoo.kpir_entry_bits(),
                                    &cred.to_kpir_entry(&cuckoo),
                                    0,
                                    cuckoo.kpir_entry_bits(),
                                );
                            }
                        }
                        buf.chunks_exact(bytes_per_poly)
                            .map(|poly| poly.to_vec())
                            .collect::<Vec<_>>()
                    })
                    .collect();
                assert!(
                    SpiralDb::from_kpir_table(&params, &cuckoo, &items)
                        == serial_packed_database(&params, &packed)
                );
                assert!(
                    SpiralDb::from_kpir_table(&params, &cuckoo, &[])
                        == SpiralDb::make_empty(&params)
                );
            }
        });
    }

    #[test]
    fn test_get_and_set_poly() {
        let params = &get_spiral_treepir_params(20);

        let mut db = SpiralDb::make_empty(params);
        let mut poly = PolyMatrixRaw::zero(params, 1, 1);
        for z in 0..params.poly_len {
            poly.data[z] = z as u64;
        }

        db.set_poly(params, &poly.ntt(), 0, 0, 5, 3); // ii and j values picked randomly
        let retrieved_poly = from_ntt_alloc(&db.get_poly(params, 0, 0, 5, 3));

        assert_eq!(poly.data.as_slice(), retrieved_poly.data.as_slice());
    }

    /// Checks the parameters satisfy properties we assume in the rest of this code.
    /// These assumptions are stronger than those Spiral makes.
    #[test]
    fn check_valid_params() {
        for height in [20, 22, 24, 26, 28] {
            let params = get_spiral_treepir_params(height);

            // Verifies assumptions about the amount of data we can pack into a matrix
            let sample_matrix = PolyMatrixRaw::zero(&params, params.instances * params.n, params.n);
            let p_bits = log2_ceil(params.pt_modulus) as usize;
            let sample_result = sample_matrix.to_vec(p_bits, params.modp_words_per_chunk());
            let result_bytes = sample_result.len();

            let matrix_bytes =
                p_bits * params.instances * params.n * params.n * params.poly_len / 8; // pt_modulus bits * rows * cols * coefficients per poly
            assert!(
                result_bytes >= matrix_bytes,
                "result bytes: {}, matrix bytes: {}",
                result_bytes,
                matrix_bytes
            ); // Result vector should be at least as large as our matrix data
            assert_eq!(matrix_bytes, params.db_item_size); // Things get weird when the item size is smaller than what we can pack into a matrix

            // I implicitly assume this about how .to_vec works
            assert_eq!(params.modp_words_per_chunk(), params.poly_len);

            // Checks that each sub-database is large enough to store the required number of Merkle hashes
            let required_hashes: usize = ((1 << (height + 1)) - 2 as usize).div_ceil(height); // Maximum number of hashes in any sub-database
            let storable_hashes = items_per_ctxt(&params, size_of::<MerkleHash>())
                * (1 << (params.db_dim_1 + params.db_dim_2));
            assert!(
                required_hashes < storable_hashes,
                "{} !< {}",
                required_hashes,
                storable_hashes
            );

            let load_factor = (required_hashes as f64) / (storable_hashes as f64);
            println!(
                "Load factor for height {} is {} = {} / {}",
                height, load_factor, required_hashes, storable_hashes
            );
            assert!(load_factor > 0.5); // If this doesn't hold, can easily decrease database dimensions to optimize PIR time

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

            let mem_gb = ((1 << (params.db_dim_1 + params.db_dim_2))
                * params.poly_len
                * params.n
                * params.n
                * params.instances
                * 8
                * height) as f64
                / (10_usize.pow(9) * height) as f64;
            println!("Database will take up {}GB in memory", mem_gb);
        }
    }

    /// Creates a singular Spiral database, and checks setting hashes at individual indices generates a correct result.
    fn test_set_hash_at_idx(params: Params) {
        // Sets up database
        let mut db = SpiralDb::make_empty(&params);
        let hashes_per_item = items_per_ctxt(&params, size_of::<MerkleHash>());

        let mut hashes: Vec<[u8; 32]> = Vec::with_capacity(hashes_per_item);
        for i in 0..hashes_per_item {
            hashes.push([i as u8; 32]);
            db.set_hash_at_idx(&params, hashes[i], i);
        }

        // Initializes a Spiral client & retrieves response
        let mut client = SpiralClient::init(&params);
        let public_params = client.generate_keys();
        let query = client.generate_query(0);
        let spiral_pir_response = db.process_query(&params, &public_params, &query);
        let processed_response = client.decode_response(&spiral_pir_response);

        for i in 0..hashes_per_item {
            let hash_from_response = extract_hash_from_response(&params, &processed_response, i);
            assert_eq!(
                hash_from_response, hashes[i],
                "Retrieved hashes differ at index {}",
                i
            );
        }
    }

    /// Runs the above test with "easy" parameters; in particular the plaintext modulus is 256, so 1 byte
    ///     of hashes is stored per coefficient, which makes hash insertions much easier
    #[test]
    fn test_set_hash_at_idx_easy_params() {
        let params = params_from_json(&CFG_20_256.replace("'", "\""));
        // let params = get_fast_expansion_testing_params();
        test_set_hash_at_idx(params);
    }

    /// Runs the above test with "hard" parameters; in particular the plaintext modulus is 128, so hashes won't
    ///     align well in memory.
    #[test]
    fn test_set_hash_at_idx_hard_params() {
        let params = params_from_json(&TESTING_HARD.replace("'", "\""));
        test_set_hash_at_idx(params);
    }

    /// Creates a singular Spiral database, and checks that queries correctly retrieve entries from it
    fn test_make_db_with_hashes(params: Params) {
        // Sets up database
        let hashes_per_item = items_per_ctxt(&params, size_of::<MerkleHash>());
        let mut hashes: Vec<[u8; 32]> = Vec::with_capacity(hashes_per_item);
        for i in 0..hashes_per_item {
            hashes.push([i as u8; 32]);
        }

        let db = SpiralDb::from_hashes(&params, &hashes);

        // Initializes a Spiral client & retrieves response
        let mut client = SpiralClient::init(&params);
        let public_params = client.generate_keys();
        let query = client.generate_query(0);
        let spiral_pir_response = db.process_query(&params, &public_params, &query);
        let processed_response = client.decode_response(&spiral_pir_response);

        for i in 0..hashes_per_item {
            let hash_from_response = extract_hash_from_response(&params, &processed_response, i);
            assert_eq!(
                hash_from_response, hashes[i],
                "Retrieved hashes differ at index {}",
                i
            );
        }
    }

    /// Runs the above test with "easy" parameters; in particular the plaintext modulus is 256, so 1 byte
    ///     of hashes is stored per coefficient, which makes hash insertions much easier
    #[test]
    fn test_database_creation_easy_params() {
        let params = params_from_json(&CFG_20_256.replace("'", "\""));
        test_make_db_with_hashes(params);
    }

    /// Runs the above test with "hard" parameters; in particular the plaintext modulus is 128, so hashes won't
    ///     align well in memory.
    #[test]
    fn test_make_db_with_hashes_hard_params() {
        let params = params_from_json(&TESTING_HARD.replace("'", "\""));
        test_make_db_with_hashes(params);
    }

    #[test]
    fn test_make_db_with_hashes_small_moduli() {
        let params = Params::init(
            2048,
            &vec![11272193, 11304961],
            6.4,
            1,
            16,
            20,
            4,
            8,
            56,
            8,
            true,
            6,
            6,
            1,
            1024,
            0, // Protocol version used by the existing JSON presets.
        );
        test_make_db_with_hashes(params);
    }

    #[test]
    /// Checks that calling make_db_with_items and set_items_at_idx produce equivalent databases
    fn test_make_and_set_equivalent() {
        let height = 20;
        let params = get_spiral_treepir_params(height);

        // Sets up hashes
        let num_hashes = 65;
        // let num_hashes = hashes_per_db_item(&params) * (1 << (params.db_dim_1 + params.db_dim_2));
        let mut hashes: Vec<[u8; 32]> = Vec::with_capacity(num_hashes);
        for i in 0..num_hashes {
            hashes.push([i as u8; 32]);
        }

        let make_db = SpiralDb::from_hashes(&params, &hashes);

        let mut hashes_copy = hashes.clone();
        hashes_copy.resize(64, [0; 32]);
        let mut set_db = SpiralDb::from_hashes(&params, &hashes_copy);

        for i in 64..num_hashes {
            set_db.set_hash_at_idx(&params, hashes[i], i);
        }

        let make_poly = from_ntt_alloc(&make_db.get_poly(&params, 0, 0, 1, 0));
        let set_poly = from_ntt_alloc(&set_db.get_poly(&params, 0, 0, 1, 0));

        assert_eq!(make_poly.data.as_slice(), set_poly.data.as_slice());

        for i in 0..make_db.db.len() {
            assert_eq!(
                make_db.db[i], set_db.db[i],
                "{} != {} at index {}",
                make_db.db[i], set_db.db[i], i
            );
        }
    }

    //--------------------------------------------------
    //--------------------KPIR Tests--------------------
    //--------------------------------------------------

    fn test_make_db_from_kpir_items_params(
        spiral_params: &Params,
        cuckoo_params: &CuckooKpirParams,
    ) {
        let mut rng = rand::rng();
        let table_len = cuckoo_params.table_size() * cuckoo_params.bucket_size();
        let mut items = Vec::with_capacity(table_len);
        for _ in 0 .. table_len {
            items.push(Some(Credential::new(
                    fastrand::usize(0..(1 << cuckoo_params.height())),
                    rng.random(),
                    Vec::from(rng.random::<[u8; 32]>()),
                )));
        }

        let db = SpiralDb::from_kpir_table(spiral_params, &cuckoo_params, items.as_slice());

        // Performs a KPIR query
        let mut client = SpiralClient::init(spiral_params);
        let client_params = client.generate_keys();

        let buckets_per_db_item =
            (spiral_params.db_item_size * 8) / cuckoo_params.bits_per_bucket();
        let bucket_to_retrieve = fastrand::usize(0..cuckoo_params.table_size());
        let query = client.generate_query(bucket_to_retrieve / buckets_per_db_item);

        let response = db.process_query(&spiral_params, &client_params, &query);
        let processed_response = client.decode_response(&response);
        let retrieved_bucket = extract_bucket_from_response(
            &spiral_params,
            &cuckoo_params,
            &processed_response,
            bucket_to_retrieve,
        );

        // Checks the bucket retrieved is equal to the desired bucket
        let bucket_start_idx = bucket_to_retrieve * cuckoo_params.bucket_size();
        let bucket = &items[bucket_start_idx .. bucket_start_idx + cuckoo_params.bucket_size()];
        for (i, cred_opt) in bucket.iter().enumerate() {
            let expected_result = if let Some(cred) = cred_opt {
                from_kpir_entry(&cuckoo_params, &cred.to_kpir_entry(&cuckoo_params))
            } else {
                (0, 0, [0; PUBLIC_KEY_BITS.div_ceil(8)])
            };

            assert_eq!(
                expected_result,
                retrieved_bucket[i]
            );
        }
    }

    #[test]
    fn make_db_from_kpir_items_small() {
        let height = 20;
        let spiral_params = get_spiral_kpir_params(height);
        let cuckoo_params = get_cuckoo_params(height);

        test_make_db_from_kpir_items_params(&spiral_params, &cuckoo_params);
    }

    #[test]
    /// The same as the above test, but in a setting where database items contain multiple polynomials
    fn make_db_from_kpir_items_large() {
        let cuckoo_params = get_cuckoo_params(20);
        let spiral_params = params_from_json(&MB_268.replace("'", "\""));

        test_make_db_from_kpir_items_params(&spiral_params, &cuckoo_params);
    }

    /// Tests that the database created using set_item_at_idx is the same as the one created by make_db_from_items. 
    /// Also makes sure that enough items are set that a polynomial boundary will be crossed
    #[test]
    fn test_make_set_equivalent() {
        let spiral_params = params_from_json(&MB_268.replace("'", "\""));
        let cuckoo_params = get_cuckoo_params(20);
        let p_bits = log2_ceil(spiral_params.pt_modulus) as usize;
        
        // Makes sure we actually test the wraparound on items that cross polynomial boundaries
        assert!(spiral_params.poly_len * p_bits % cuckoo_params.kpir_entry_bits() != 0);

        let mut rng = rand::rng();
        let mut set_db = SpiralDb::make_empty(&spiral_params);
        let num_buckets = 10 * spiral_params.poly_len * p_bits / cuckoo_params.bits_per_bucket(); // ensures we have enough buckets to cross polynomial boundaries
        let table_len = num_buckets * cuckoo_params.bucket_size();
        let mut items = Vec::with_capacity(table_len);
        for idx in 0 .. table_len {
            let new_cred = Credential::new(
                    fastrand::usize(0..(1 << cuckoo_params.height())),
                    rng.random(),
                    Vec::from(rng.random::<[u8; 32]>()),
                );

            let bucket = idx / cuckoo_params.bucket_size();
            let idx_within_bucket = idx % cuckoo_params.bucket_size();
            set_db.set_kpir_item_at_idx(&spiral_params, &cuckoo_params, bucket, idx_within_bucket, new_cred.to_kpir_entry(&cuckoo_params));
            items.push(Some(new_cred));
        }

        let make_db = SpiralDb::from_kpir_table(&spiral_params, &cuckoo_params, &items);

        assert!(set_db == make_db);
    }

    #[test]
    fn find_spiral_network_costs() {
        for num_mb in [1, 2, 4, 8, 17, 34, 67, 134, 268, 536, 1000]{
            let params = get_spiral_mb_params(num_mb);
            let mut spiral_client = SpiralClient::init(&params);
            let public_params = spiral_client.generate_keys();

            println!(
                "public parameters for size {} require {} bytes",
                num_mb,
                public_params.serialize().len()
            );
            println!(
                "sub-database query for size {} requires {} bytes",
                num_mb,
                params.query_bytes()
            );

            let query = spiral_client.generate_query(0);
            let sub_db =
                SpiralDb::from_hashes(&params, &vec![]);
            let response = sub_db.process_query(&params, &public_params, &query);

            let response_bytes = response.len() ;
            println!(
                "response for size {} requires {} bytes",
                num_mb, response_bytes
            );
        }
    }


    /// Vibecoded test for checking set when items cross polynomial boundaries
    #[test]
    fn test_set_kpir_item_at_idx_crosses_poly_boundary() {
        let cuckoo_params = get_cuckoo_params(20);
        let spiral_params = params_from_json(&MB_268.replace("'", "\""));

        let mut rng = rand::rng();
        let table_len = cuckoo_params.table_size() * cuckoo_params.bucket_size();
        let mut items = Vec::with_capacity(table_len);
        for _ in 0 .. table_len {
            items.push(Some(Credential::new(
                    fastrand::usize(0..(1 << cuckoo_params.height())),
                    rng.random(),
                    Vec::from(rng.random::<[u8; 32]>()),
                )));
        }

        let mut db = SpiralDb::from_kpir_table(&spiral_params, &cuckoo_params, &items);

        let p_bits = log2_ceil(spiral_params.pt_modulus) as usize;
        let poly_bits = spiral_params.poly_len * p_bits;
        let bucket_bits = cuckoo_params.bits_per_bucket();
        let buckets_per_db_item = (spiral_params.db_item_size * 8) / bucket_bits;

        let mut target_bucket = None;
        let mut target_entry = None;
        for bucket in 0..cuckoo_params.table_size() {
            let bucket_in_db_item = bucket % buckets_per_db_item;
            let bucket_start_bit = bucket_in_db_item * bucket_bits;
            for entry_idx in 0..cuckoo_params.bucket_size() {
                let item_start_bit = bucket_start_bit + entry_idx * cuckoo_params.kpir_entry_bits();
                let item_end_bit = item_start_bit + cuckoo_params.kpir_entry_bits() - 1;
                if item_start_bit / poly_bits != item_end_bit / poly_bits {
                    target_bucket = Some(bucket);
                    target_entry = Some(entry_idx);
                    break;
                }
            }
            if target_bucket.is_some() {
                break;
            }
        }

        let bucket =
            target_bucket.expect("Expected at least one KPIR entry to cross a poly boundary");
        let entry_idx = target_entry.unwrap();
        let new_value: KpirBits = vec![0xFF; cuckoo_params.kpir_entry_bits().div_ceil(8)];
        let expected = from_kpir_entry(&cuckoo_params, &new_value);

        db.set_kpir_item_at_idx(&spiral_params, &cuckoo_params, bucket, entry_idx, new_value);

        let mut client = SpiralClient::init(&spiral_params);
        let client_params = client.generate_keys();
        let query = client.generate_query(bucket / buckets_per_db_item);
        let response = db.process_query(&spiral_params, &client_params, &query);
        let processed_response = client.decode_response(&response);
        let retrieved_bucket = extract_bucket_from_response(
            &spiral_params,
            &cuckoo_params,
            &processed_response,
            bucket,
        );

        assert_eq!(retrieved_bucket[entry_idx], expected);
    }

    /// ########################################################################################
    /// Parameter Downscaling (ie. using params from a larger database for a smaller database):
    /// ########################################################################################
    
    /// Tests that a server with a given parameter set correctly processes a query produced
    ///     by a client with a given parameter set
    fn test_mismatched_param_queries(client_params: &Params, server_params: &Params){
        let hashes_set = 50;
        let items = &(0..hashes_set)
            .map(|i| [i; 32])
            .collect();

        let db = SpiralDb::from_hashes(
            &server_params,
            &items
            );

        let mut client: SpiralClient<'_> = SpiralClient::init(&client_params);
        let pub_params = client.generate_keys();
        let query = client.generate_query(0);

        let response = db.process_query(&server_params, &pub_params, &query);
        let result = client.decode_response(&response);

        let correct_hashes: Vec<bool> = (0..(hashes_set as usize)).map(|i| {
            extract_hash_from_response(client_params, &result, i) == items[i]
        }).collect();

        println!("{:?}", correct_hashes);
        assert!(correct_hashes.iter().all(|x| *x));
    }


    // Halving MB_4 along the folding dimension preserves both expansion round counts.
    #[test]
    fn test_reuse_with_half_as_many_folding_rows() {
        let large_params = get_spiral_mb_params(4);
        let mut small_params = large_params.clone();
        small_params.db_dim_2 -= 1;

        // Tests a small parameter query on a large database
        test_mismatched_param_queries(&small_params, &large_params);

        // Tests a large parameter query on a small database
        test_mismatched_param_queries(&large_params, &small_params);
    }

    #[test]
    fn test_truncate_mb_268_public_parameters_for_mb_134() {
        let large = get_spiral_mb_params(268);
        let small = get_spiral_mb_params(134);
        let seed = [42; 32];
        let source = SpiralClient::init(&large).generate_keys_from_seed(seed);
        let reused = truncate_public_parameters(&large, &source, &small).unwrap();
        assert_eq!(reused.seed, source.seed);

        let mut client = SpiralClient::init(&small);
        client.generate_secret_keys_from_seed(seed);
        let mut db = SpiralDb::make_empty(&small);
        let hash = [42; 32];
        let item_idx = small.num_items() - 1;
        let hash_idx = item_idx * items_per_ctxt(&small, size_of::<MerkleHash>());
        db.set_hash_at_idx(&small, hash, hash_idx);
        let query = client.generate_query(item_idx);
        let response = db.process_query(&small, &reused, &query);
        let decoded = client.decode_response(&response);
        assert_eq!(extract_hash_from_response(&small, &decoded, hash_idx), hash);

        // MB_134 and MB_268 happen to need the same number of rounds.
        // Check actual truncation with a further reduction of both dimensions.
        let mut fewer_rounds = small.clone();
        fewer_rounds.db_dim_1 = 7;
        fewer_rounds.db_dim_2 = 4;
        let truncated = truncate_public_parameters(&large, &source, &fewer_rounds).unwrap();
        assert!(truncated.seed.is_none());
        assert!(fewer_rounds.g() < large.g());
        assert!(fewer_rounds.stop_round() < large.stop_round());
        assert_eq!(truncated.v_expansion_left.unwrap().len(), fewer_rounds.g());
        assert_eq!(
            truncated.v_expansion_right.unwrap().len(),
            fewer_rounds.stop_round() + 1
        );

        let mut incompatible = small.clone();
        incompatible.q2_bits += 1;
        assert!(truncate_public_parameters(&large, &source, &incompatible).is_err());
    }
}
