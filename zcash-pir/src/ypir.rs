//! Thin wrapper over `valar-ypir`, the audited YPIR+SP implementation that
//! `vote-nullifier-pir` serves Tier 1 with.
//!
//! Exposes the four protocol operations separately so each can be timed on its
//! own: `Server_Setup` (the offline precomputation, which is also the insertion
//! cost), `Client_Query`, `Server_Answer`, and `Client_Recover`.
//!
//! The call sequence mirrors `run_simple_ypir_on_params` in the upstream
//! crate's `scheme.rs`, so this stays faithful to how the scheme is actually
//! driven rather than to a reading of the paper.

use valar_ypir::client::YPIRClient;
use valar_ypir::measurement::Measurement;
use valar_ypir::params::{params_for_scenario_simplepir_with_config, DbRowsCols, YPIRSPConfig};
use valar_ypir::serialize::OfflinePrecomputedValues;
use valar_ypir::server::YServer;

use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::params::Params;

use crate::tiers::TierSplit;

/// Plaintext word type. YPIR+SP packs the database into 14-bit words, held in
/// `u16` slots.
pub type Word = u16;

/// Bits per plaintext word (`p = 2^14`).
pub const PT_MODULUS_BITS: usize = 14;

/// Ring degree the deployed configuration uses. The audited set is 2048; the
/// shipped server advertises and defaults to 4096.
pub const DEPLOYED_POLY_LEN: usize = 4096;

/// Derives YPIR parameters for a tier split.
///
/// At the deployed depth-19 split this reproduces `docs/params.md` exactly:
/// `db_rows = 4096`, `db_cols = 2`, `nu_1 = 0`, `nu_2 = 1`, `instances = 2`.
pub fn params_for_split(split: &TierSplit, poly_len: usize) -> Params {
    params_for_scenario_simplepir_with_config(
        split.tier1_rows() as u64,
        split.tier1_item_bits() as u64,
        YPIRSPConfig::for_poly_len(poly_len),
    )
}

/// Number of plaintext words in one database row.
pub fn db_cols(params: &Params) -> usize {
    params.instances * params.poly_len
}

/// Number of database rows, after YPIR's padding to a power of two at or above
/// the ring degree.
pub fn db_rows(params: &Params) -> usize {
    1 << (params.db_dim_1 + params.poly_len_log2)
}

/// Number of 14-bit plaintext words needed to carry `byte_len` bytes.
pub fn words_for_bytes(byte_len: usize) -> usize {
    (byte_len * 8).div_ceil(PT_MODULUS_BITS)
}

/// Encodes one Tier 1 row into the plaintext words of a database row,
/// zero-padding out to `db_cols`.
///
/// `contiguous_bytes_to_u64s` floors the word count, so a row whose bit length
/// is not a multiple of 14 would silently lose its trailing partial word. We
/// zero-extend the input far enough for that last word to be whole.
pub fn encode_row(row_bytes: &[u8], params: &Params) -> Vec<Word> {
    let cols = db_cols(params);
    let needed = words_for_bytes(row_bytes.len());
    assert!(
        needed <= cols,
        "row of {} bytes needs {needed} words but the database row holds {cols}",
        row_bytes.len()
    );

    let padded_len = (needed * PT_MODULUS_BITS).div_ceil(8);
    let mut padded = Vec::with_capacity(padded_len);
    padded.extend_from_slice(row_bytes);
    padded.resize(padded_len, 0);

    let mut words: Vec<Word> = valar_ypir::bits::contiguous_bytes_to_u64s(&padded, PT_MODULUS_BITS)
        .into_iter()
        .take(needed)
        .map(|w| w as Word)
        .collect();
    words.resize(cols, 0);
    words
}

/// The server side: a loaded Tier 1 database.
pub struct Tier1Server<'a> {
    inner: YServer<'a, Word>,
    params: &'a Params,
}

impl<'a> Tier1Server<'a> {
    /// Loads the database from an iterator of plaintext words in row-major
    /// order, exactly `db_rows * db_cols` of them.
    pub fn load<I>(params: &'a Params, words: I) -> Self
    where
        I: Iterator<Item = Word>,
    {
        // is_simplepir = true selects YPIR+SP; inp_transposed = false because we
        // feed row-major; pad_rows = true lets YPIR pad to its row floor.
        let inner = YServer::<Word>::new(params, words, true, false, true);
        Self { inner, params }
    }

    /// Loads a database of random plaintext, for cost measurements where the
    /// content is irrelevant.
    pub fn load_random(params: &'a Params) -> Self {
        let total = db_rows(params) * db_cols(params);
        let modulus = params.pt_modulus as u32;
        let mut state = 0x9e3779b9u32;
        let words = (0..total).map(move |_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state % modulus) as Word
        });
        Self::load(params, words)
    }

    /// `Server_Setup`: the offline precomputation, `H = A * DB` plus the
    /// packing precomputation.
    ///
    /// This is the operation an insertion forces the server to repeat, and it
    /// dominates the insertion cost.
    pub fn precompute(
        &self,
        measurement: Option<&mut Measurement>,
    ) -> OfflinePrecomputedValues<'a> {
        self.inner
            .perform_offline_precomputation_simplepir(measurement, None, None)
    }

    /// `Server_Answer`.
    pub fn answer(
        &self,
        packed_query: &[u64],
        offline: &OfflinePrecomputedValues<'a>,
        pack_pub_params: &[u64],
        measurement: Option<&mut Measurement>,
    ) -> Vec<u8> {
        self.inner.perform_online_computation_simplepir(
            packed_query,
            offline,
            &[pack_pub_params],
            measurement,
        )
    }

    /// The plaintext words actually stored in `row`, for correctness checks.
    pub fn row(&self, row: usize) -> Vec<u64> {
        use valar_ypir::server::ToU64;
        self.inner.get_row(row).iter().map(|w| w.to_u64()).collect()
    }

    pub fn params(&self) -> &Params {
        self.params
    }
}

/// A generated query, together with everything needed to answer and decode it.
pub struct Query {
    /// The packed first-dimension selector, sized to the padded row count.
    pub packed: AlignedMemory64,
    /// The CDKS packing key. Identical for every query, and re-sent each time.
    pub pack_pub_params: AlignedMemory64,
    /// Client secret state.
    pub seed: [u8; 32],
    /// Row this query selects.
    pub row: usize,
}

impl Query {
    /// Bytes this query puts on the wire, counted the way the upstream
    /// measurement harness counts them.
    pub fn upload_bytes(&self, params: &Params) -> usize {
        let modulus_log2 = params.modulus_log2 as usize;
        let selector = (self.packed.len() * modulus_log2).div_ceil(8);
        let packing_key = self.pack_pub_params.len() * modulus_log2 / 8;
        selector + packing_key
    }
}

/// The client side.
pub struct Tier1Client {
    inner: YPIRClient,
    params: Params,
}

impl Tier1Client {
    pub fn new(params: &Params) -> Self {
        Self {
            inner: YPIRClient::new(params),
            params: params.clone(),
        }
    }

    /// `Client_Query`.
    pub fn query(&self, row: usize) -> Query {
        let ((packed_row, pack_pub_params), seed) = self.inner.generate_query_simplepir(row);

        // The server expects the selector padded to the full row count.
        let padded_len = self.params.db_rows_padded_simplepir();
        let mut packed = AlignedMemory64::new(padded_len);
        packed.as_mut_slice()[..packed_row.len()].copy_from_slice(packed_row.as_slice());

        Query {
            packed,
            pack_pub_params,
            seed,
            row,
        }
    }

    /// `Client_Recover`, returning the raw plaintext words.
    pub fn recover_words(&self, query: &Query, response: &[u8]) -> Vec<u64> {
        self.inner.decode_response_simplepir_raw(query.seed, response)
    }

    /// `Client_Recover`, returning the row's bytes.
    pub fn recover_bytes(&self, query: &Query, response: &[u8]) -> Vec<u8> {
        self.inner.decode_response_simplepir(query.seed, response)
    }

    pub fn params(&self) -> &Params {
        &self.params
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The deployed depth-19 split must produce the parameters `docs/params.md`
    /// documents.
    #[test]
    fn deployed_split_reproduces_published_params() {
        let split = TierSplit::derive(19, 12);
        let params = params_for_split(&split, DEPLOYED_POLY_LEN);

        assert_eq!(params.poly_len, 4_096);
        assert_eq!(params.pt_modulus, 1 << 14);
        assert_eq!(params.instances, 2, "db_cols = 2");
        assert_eq!(params.db_dim_1, 0, "nu_1 = 0");
        assert_eq!(params.db_dim_2, 1, "nu_2 = 1");
        assert_eq!(db_rows(&params), 4_096);
        assert_eq!(params.poly_len * PT_MODULUS_BITS, 57_344);
    }
}
