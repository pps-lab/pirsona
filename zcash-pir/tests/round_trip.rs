//! End-to-end verification of the Zcash nullifier-PIR architecture: build the
//! tree, export both tiers, retrieve a Tier 1 row *through YPIR*, and check
//! that the reconstructed authentication path proves the probe is absent.
//!
//! Run with `--release`; the YPIR precomputation is far too slow unoptimized.

use zcash_pir::export::*;
use zcash_pir::imt::*;
use zcash_pir::tiers::{TierSplit, CIRCUIT_DEPTH};
use zcash_pir::ypir::*;

#[test]
fn pir_retrieval_yields_a_valid_exclusion_proof() {
    // Small enough to run in CI, same shape as the deployed configuration:
    // a plaintext prefix, one PIR query for a whole subtree block.
    let depth = 16;
    let split = TierSplit::derive(depth, 11);
    let poly_len = 2048; // the audited parameter set

    let empty = precompute_empty_hashes(CIRCUIT_DEPTH);
    let nullifiers = with_sentinels(&random_sorted_nullifiers(20_000));
    let ranges = build_punctured_ranges(&nullifiers);
    verify_punctured_range_spans(&ranges).expect("sentinels bound every span");

    let leaves = commit_punctured_ranges(&ranges);
    let (root, levels) = build_levels(leaves, &empty, depth);
    let tier0 = export_tier0(&levels, &ranges, &empty, &split);
    let tier1 = export_tier1(&ranges, &split);

    // Load Tier 1 into YPIR.
    let params = params_for_split(&split, poly_len);
    assert_eq!(db_rows(&params), split.tier1_rows());

    let cols = db_cols(&params);
    let words: Vec<Word> = tier1
        .iter()
        .flat_map(|row| encode_row(row, &params))
        .collect();
    assert_eq!(words.len(), split.tier1_rows() * cols);

    let server = Tier1Server::load(&params, words.into_iter());
    let offline = server.precompute(None);
    let client = Tier1Client::new(&params);

    // Pick a probe that is genuinely absent but inside the covered interval.
    let rng = fastrand::Rng::new();
    let probe = loop {
        let mut candidate = [0u8; 32];
        rng.clone().fill(&mut candidate);
        canonicalize(&mut candidate);
        if nullifiers.binary_search(&candidate).is_err()
            && find_punctured_range_for_value(&ranges, &candidate).is_some()
        {
            break candidate;
        }
    };

    // Step 2: plaintext binary search selects the row. No PIR needed.
    let row = tier0.row_for_value(&probe).expect("a row covers the probe");

    // Step 4: the single PIR query.
    let query = client.query(row);
    let response = server.answer(
        query.packed.as_slice(),
        &offline,
        query.pack_pub_params.as_slice(),
        None,
    );

    // Step 5: decode, and confirm PIR returned the true row.
    let recovered = client.recover_bytes(&query, &response);
    assert!(recovered.len() >= split.tier1_row_bytes());
    let expected = &tier1[row][..];
    if let Some(at) = (0..expected.len()).find(|&i| recovered[i] != expected[i]) {
        panic!(
            "PIR returned the wrong row bytes: first mismatch at byte {at} of {} \
             (got {}, expected {})",
            expected.len(),
            recovered[at],
            expected[at]
        );
    }

    // Step 6: the recovered range genuinely excludes the probe.
    let row_ranges = parse_tier1_row(&recovered, &split);
    let leaf_in_row = find_leaf_in_row(&row_ranges, &probe).expect("a leaf covers the probe");
    let range = row_ranges[leaf_in_row];
    assert!(
        range[0] < probe && probe < range[2] && range[1] != probe,
        "nf_lo < v < nf_hi and v != nf_mid"
    );

    // Step 7: rebuild the subtree locally.
    let (subtree_siblings, subtree_root) = rebuild_subtree_path(&row_ranges, leaf_in_row, &split);
    assert_eq!(subtree_root, tier0.subtree_roots[row]);

    // Steps 3 and 8: splice in the Tier 0 siblings and the fixed padding.
    let mut path = subtree_siblings;
    path.extend(tier0.siblings_for_row(row));
    assert_eq!(path.len(), depth);

    let global_leaf = row * split.tier1_leaves() + leaf_in_row;
    let mut hasher = poseidon3_hasher();
    let leaf_hash = poseidon3(&mut hasher, &range);
    assert_eq!(
        root_from_path(leaf_hash, global_leaf, &path),
        root,
        "the reconstructed path must hash to the published root"
    );

    path.extend(padding_siblings(&empty, &split));
    assert_eq!(path.len(), CIRCUIT_DEPTH);

    // The analytic byte accounting must match what actually came back.
    assert_eq!(
        response.len(),
        zcash_pir::comms::response_bytes(&params),
        "analytic response size must match the measured one"
    );

    // Communication, for the record.
    println!(
        "depth {depth} split {}+{}: tier0 {} B, query {} B, response {} B",
        split.tier0_layers,
        split.tier1_layers,
        tier0.bytes(),
        query.upload_bytes(&params),
        response.len()
    );
}
