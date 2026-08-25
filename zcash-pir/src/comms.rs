//! Communication accounting, in the style of `find_server_network_costs` in
//! the root crate (`src/server.rs`): bytes are computed analytically from the
//! parameters rather than measured off a wire, and printed in a block the
//! LaTeX script can scrape.
//!
//! Two encodings are reported, because the published figures use different
//! ones and conflating them is worth about a factor of 1.14:
//!
//! - **raw** serializes each coefficient as a full `u64`. This is what the
//!   deployed server sends, and what Valar's published "544 KB Tier 1 upload"
//!   counts.
//! - **compact** packs at `modulus_log2` bits per coefficient, which is what
//!   the upstream `Measurement` harness reports.

use serde::Serialize;
use spiral_rs::params::Params;
use valar_ypir::params::{DbRowsCols, GetQPrime};

use crate::tiers::TierSplit;

/// Per-query communication for one Tier 1 retrieval, plus the cacheable
/// Tier 0 broadcast.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comms {
    /// Plaintext payload, downloaded once and cached across queries.
    pub tier0_broadcast: usize,
    /// One-hot row selector, encrypted.
    pub query_selector: usize,
    /// CDKS packing key. Identical every query, and re-sent every query:
    /// YPIR keeps no client state between requests.
    pub query_packing_key: usize,
    /// The packed RLWE response carrying the whole row.
    pub response: usize,
}

impl Comms {
    /// Bytes on the wire for one steady-state query, with Tier 0 already
    /// cached. This is the number to compare against Pirsona's per-login cost.
    pub fn steady_state(&self) -> usize {
        self.query_selector + self.query_packing_key + self.response
    }

    /// Bytes for a cold client's first query, Tier 0 included.
    pub fn cold_start(&self) -> usize {
        self.tier0_broadcast + self.steady_state()
    }

    pub fn upload(&self) -> usize {
        self.query_selector + self.query_packing_key
    }
}

/// Coefficients in the encrypted row selector.
pub fn selector_words(params: &Params) -> usize {
    params.db_rows_padded_simplepir()
}

/// Coefficients in the CDKS packing key: one gadget digit per automorphism,
/// each a full ring element.
pub fn packing_key_words(params: &Params) -> usize {
    params.poly_len_log2 * params.t_exp_left * params.poly_len
}

/// Response size after split modulus switching: the mask is reduced to
/// `q_prime_1` and the payload to `q_prime_2`, one packed ciphertext per
/// instance.
pub fn response_bytes(params: &Params) -> usize {
    let mask_bits = log2_ceil(params.get_q_prime_1());
    let payload_bits = log2_ceil(params.get_q_prime_2());
    params.instances * params.poly_len * (mask_bits + payload_bits) / 8
}

fn log2_ceil(value: u64) -> usize {
    debug_assert!(value > 1);
    (u64::BITS - (value - 1).leading_zeros()) as usize
}

/// Analytic communication under the deployed raw-`u64` wire encoding.
pub fn comms_raw(split: &TierSplit, params: &Params) -> Comms {
    Comms {
        tier0_broadcast: split.tier0_bytes(),
        query_selector: selector_words(params) * 8,
        query_packing_key: packing_key_words(params) * 8,
        response: response_bytes(params),
    }
}

/// Analytic communication under the compact `modulus_log2` encoding the
/// upstream measurement harness reports.
pub fn comms_compact(split: &TierSplit, params: &Params) -> Comms {
    let bits = params.modulus_log2 as usize;
    Comms {
        tier0_broadcast: split.tier0_bytes(),
        query_selector: (selector_words(params) * bits).div_ceil(8),
        query_packing_key: packing_key_words(params) * bits / 8,
        response: response_bytes(params),
    }
}

/// Every feasible split of a height-`depth` tree, with its communication cost.
///
/// Valar's deployed 12 + 7 split was chosen for a depth-19 tree. Pinning that
/// same split across a much taller tree would cripple their architecture — the
/// PIR response is one whole subtree block, so it doubles with every layer
/// pushed below the split. Benchmarking their design at its own optimum is
/// what makes the comparison fair.
pub fn split_frontier(depth: usize, poly_len: usize) -> Vec<(TierSplit, Comms)> {
    crate::tiers::feasible_splits(depth)
        .into_iter()
        .map(|split| {
            let params = crate::ypir::params_for_split(&split, poly_len);
            let comms = comms_raw(&split, &params);
            (split, comms)
        })
        .collect()
}

/// The split minimising steady-state per-query bytes.
///
/// Tier 0 is excluded from the objective because it is downloaded once and
/// cached, so it does not recur per authentication. Ties break toward the
/// larger Tier 0, which is the cheaper side: it is amortized, and it shrinks
/// the client's subtree-rebuild work.
pub fn optimal_split(depth: usize, poly_len: usize) -> TierSplit {
    split_frontier(depth, poly_len)
        .into_iter()
        .min_by_key(|(split, comms)| (comms.steady_state(), std::cmp::Reverse(split.tier0_layers)))
        .map(|(split, _)| split)
        .expect("every height in range admits a feasible split")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ypir::{params_for_split, DEPLOYED_POLY_LEN};
    use valar_ypir::params::YPIRSPConfig;

    /// Cross-check against Valar's own published measurement.
    ///
    /// `docs/pir-batch-bench.md` reports a **544 KB** Tier 1 upload for the
    /// depth-25 draft layout: 512 rows of 4,096-byte records, audited
    /// 2048-degree parameters. Under the raw `u64` encoding that is exactly
    /// 544 KiB, which is what the deployed server puts on the wire.
    #[test]
    fn reproduces_the_published_544_kib_tier1_upload() {
        let params = valar_ypir::params::params_for_scenario_simplepir_with_config(
            512,
            4_096 * 8,
            YPIRSPConfig::degree_2048(),
        );

        // Rows pad up to the ring degree; the packing key is 11 * 3 * 2048.
        assert_eq!(selector_words(&params), 2_048);
        assert_eq!(packing_key_words(&params), 11 * 3 * 2_048);

        let upload = (selector_words(&params) + packing_key_words(&params)) * 8;
        assert_eq!(upload, 557_056, "544 KiB");
        assert_eq!(upload, 544 * 1024);
    }

    /// The deployed 4096-degree configuration is far more expensive to query
    /// than the audited 2048-degree one, because the packing key scales with
    /// `poly_len_log2 * t_exp_left * poly_len`.
    #[test]
    fn deployed_configuration_costs() {
        let split = TierSplit::derive(19, 12);
        let params = params_for_split(&split, DEPLOYED_POLY_LEN);
        let raw = comms_raw(&split, &params);

        assert_eq!(raw.tier0_broadcast, 393_184);
        assert_eq!(selector_words(&params), 4_096);
        assert_eq!(packing_key_words(&params), 12 * 4 * 4_096);
        assert_eq!(raw.query_packing_key, 196_608 * 8);

        // One 48-bit coefficient per slot, two instances.
        assert_eq!(raw.response, 2 * 4_096 * 6);

        // The packing key dominates: it is re-sent on every single query.
        assert!(raw.query_packing_key > 20 * raw.response);
    }

    /// The optimum must move as the tree grows; a fixed split would not be a
    /// fair representation of the architecture at scale.
    #[test]
    fn optimal_split_tracks_height() {
        let mut previous = 0;
        for depth in [19usize, 20, 22, 24, 26, 28] {
            let split = optimal_split(depth, DEPLOYED_POLY_LEN);
            assert!(split.meets_ypir_floors());
            assert!(
                split.tier0_layers >= previous,
                "tier 0 should not shrink as the tree grows"
            );
            previous = split.tier0_layers;
        }
    }

    /// Prints communication costs in a block the LaTeX script scrapes, the
    /// same way `find_server_network_costs` does in the root crate.
    ///
    /// Run with `cargo test find_zcash_pir_network_costs -- --nocapture`.
    #[test]
    fn find_zcash_pir_network_costs() {
        let heights: Vec<usize> = match std::env::var("ZCASH_PIR_HEIGHTS") {
            Ok(spec) => spec.split_whitespace().map(|h| h.parse().unwrap()).collect(),
            Err(_) => vec![19, 20, 22, 24, 26, 28],
        };

        for height in heights {
            let split = optimal_split(height, DEPLOYED_POLY_LEN);
            let params = params_for_split(&split, DEPLOYED_POLY_LEN);
            let raw = comms_raw(&split, &params);
            let compact = comms_compact(&split, &params);

            println!("height {height}:");
            println!("  split: {}+{}", split.tier0_layers, split.tier1_layers);
            println!("  Tier 0 broadcast: {} bytes", raw.tier0_broadcast);
            println!("  PIR query selector: {} bytes", raw.query_selector);
            println!("  PIR query packing key: {} bytes", raw.query_packing_key);
            println!("  PIR response: {} bytes", raw.response);
            println!("  Steady state per query: {} bytes", raw.steady_state());
            println!("  Cold start: {} bytes", raw.cold_start());
            println!("  Steady state (compact encoding): {} bytes", compact.steady_state());
        }
    }

    /// At the deployed depth the optimum should not be far from the split
    /// Valar actually chose.
    #[test]
    fn deployed_split_is_near_optimal_at_its_own_depth() {
        let chosen = optimal_split(19, DEPLOYED_POLY_LEN);
        assert!(
            chosen.tier0_layers.abs_diff(12) <= 2,
            "optimum {}+{} is far from the deployed 12+7",
            chosen.tier0_layers,
            chosen.tier1_layers
        );
    }
}
