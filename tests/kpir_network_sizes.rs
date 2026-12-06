//! Full-load KPIR sizing experiment with one TreePIR/KPIR public setup per case.
//! Run with cargo test --release --test kpir_network_sizes -- --ignored --nocapture.
use rayon::{ThreadPoolBuilder, prelude::*};
use spiral_rs::{client::Client, util::params_from_json};
use std::time::Instant;
use zk_passkeys::{
    client::TreePirQuery,
    error_estimates::{log2_query_failure_bound, total_network_bytes_with_params},
    keyword_pir::{
        Credential, CuckooHashTable, PublicKey, compatible_params, cred_id_bits, cuckoo_hash,
        get_cuckoo_params,
    },
    merkle_tree::MerkleHash,
    spiral_db_utils::{
        MB_4_NETWORK, MB_17_NETWORK, SpiralDb, extract_bucket_from_response,
        extract_hash_from_response, get_query_idx, get_spiral_mb_params,
        truncate_public_parameters,
    },
    tree_pir::{client_coloring::get_sub_indices, database::TreePirDatabase},
};

fn credential(leaf: usize) -> Credential {
    let mut rng = fastrand::Rng::with_seed(leaf as u64);
    let mut key: PublicKey = [0; 33];
    rng.fill(&mut key);
    key[32] &= 1;
    let mut id = vec![0; 64];
    rng.fill(&mut id);
    Credential::new(leaf, key, id)
}

fn median(samples: &mut [f64]) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

#[test]
#[ignore = "full-load timing experiment"]
fn compare_kpir_network_sizes() {
    let serial = ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    println!(
        "height,kpir_mb,tables,buckets_per_table,load,serial_ms,parallel_ms,workers,shared_setup_bytes"
    );
    let larger = std::env::var_os("KPIR_LARGER_TABLES").is_some();
    let cases = if larger {
        [(20, [17, 34, 8]), (22, [67, 34, 8])]
    } else {
        [(20, [2, 4, 8]), (22, [8, 17, 34])]
    };
    for (height, sizes) in cases {
        let preset = if height == 20 {
            MB_4_NETWORK
        } else {
            MB_17_NETWORK
        };
        let tree_params = params_from_json(&preset.replace(char::from(39), "\""));
        let mut tree = TreePirDatabase::new_with_params(height, tree_params.clone());
        let target = credential(0);
        assert_eq!(tree.add_user(target.p_key()), target.leaf_idx());

        for size in sizes {
            let shape = get_spiral_mb_params(size);
            let mut kpir_params = tree_params.clone();
            let dimensions = shape.db_dim_1 + shape.db_dim_2;
            if dimensions == tree_params.db_dim_1 + tree_params.db_dim_2 {
                kpir_params.db_dim_1 = tree_params.db_dim_1;
                kpir_params.db_dim_2 = tree_params.db_dim_2;
            } else {
                kpir_params.db_dim_1 = if size > if height == 20 { 4 } else { 17 } {
                    tree_params.db_dim_1.max(shape.db_dim_1)
                } else {
                    shape.db_dim_1.min(tree_params.db_dim_1)
                };
                kpir_params.db_dim_2 = dimensions - kpir_params.db_dim_1;
            }

            let base = get_cuckoo_params(height);
            let buckets_per_item = kpir_params.db_item_size * 8 / base.bits_per_bucket();
            let buckets = buckets_per_item * kpir_params.num_items();
            let tables = (base.num_tables() * base.table_size()).div_ceil(buckets);
            let cuckoo = base.with_table_layout(buckets, tables);
            compatible_params(&cuckoo, &kpir_params);
            let tree_failure = log2_query_failure_bound(&tree_params);
            let kpir_failure = log2_query_failure_bound(&kpir_params);
            let system_failure = ((height as f64) * tree_failure.exp2()
                + (tables as f64) * kpir_failure.exp2())
            .log2();
            let baseline =
                total_network_bytes_with_params(&get_cuckoo_params(height), &tree_params);
            let (larger_params, smaller_params) =
                if kpir_params.num_items() > tree_params.num_items() {
                    (&kpir_params, &tree_params)
                } else {
                    (&tree_params, &kpir_params)
                };
            let baseline_keys = smaller_params.setup_bytes();
            let shared_keys = larger_params.setup_bytes();
            let candidate_total = total_network_bytes_with_params(&cuckoo, &tree_params)
                + shared_keys
                - tree_params.setup_bytes();
            if system_failure >= -40.0 || candidate_total * 10 > baseline * 11 {
                println!(
                    "SKIP,{height},{size},log2_failure={system_failure:.3},bytes={candidate_total},baseline={baseline},source_keys={shared_keys},target_keys={baseline_keys}"
                );
                continue;
            }
            println!(
                "ADMIT,{height},{size},log2_failure={system_failure:.3},bytes={candidate_total},baseline={baseline}"
            );

            let setup_seed = [42; 32];
            let (large, small) = if kpir_params.num_items() > tree_params.num_items() {
                (&kpir_params, &tree_params)
            } else {
                (&tree_params, &kpir_params)
            };
            let setup = Client::init(large).generate_keys_from_seed(setup_seed);
            let truncated = (large.num_items() > small.num_items())
                .then(|| truncate_public_parameters(large, &setup, small).unwrap());
            let (tree_keys, kpir_keys) = if std::ptr::eq(large, &tree_params) {
                (&setup, truncated.as_ref().unwrap_or(&setup))
            } else {
                (truncated.as_ref().unwrap(), &setup)
            };

            let mut tree_client = Client::init(&tree_params);
            tree_client.generate_secret_keys_from_seed(setup_seed);
            let indices = get_sub_indices(height, target.leaf_idx());
            let mut request = TreePirQuery::new([0; 200]);
            let mut by_color = indices.clone();
            by_color.sort_by_key(|index| index.color);
            request.sub_db_queries = by_color
                .iter()
                .map(|index| {
                    tree_client.generate_query(get_query_idx(
                        &tree_params,
                        size_of::<MerkleHash>(),
                        index.idx,
                    ))
                })
                .collect();
            let replies = tree.process_tree_pir_query_with_public_params(&request, tree_keys);
            let path = indices
                .iter()
                .map(|index| {
                    let record = tree_client.decode_response(&replies[index.color]);
                    extract_hash_from_response(&tree_params, &record, index.idx)
                })
                .collect();
            assert!(tree.valid_path(&path, target.p_key(), target.leaf_idx()));

            let users = 1usize << height;
            let map = CuckooHashTable::from_creds(
                get_cuckoo_params(height).with_table_layout(buckets, tables),
                (0..users).into_par_iter().map(credential),
            );
            assert!(map.stash().is_empty());
            let dbs: Vec<_> = (0..tables)
                .into_par_iter()
                .map(|table| {
                    SpiralDb::from_kpir_table(&kpir_params, &cuckoo, map.get_table_ref(table))
                })
                .collect();
            drop(map);
            let mut client = Client::init(&kpir_params);
            client.generate_secret_keys_from_seed(setup_seed);
            let mut serial_samples = Vec::new();
            let mut parallel_samples = Vec::new();
            for sample in 0..6 {
                let target = credential(users * sample / 6);
                let queries: Vec<_> = (0..tables)
                    .map(|table| {
                        let bucket = cuckoo_hash(table, target.cred_id(), cuckoo.table_size());
                        (bucket, client.generate_query(bucket / buckets_per_item))
                    })
                    .collect();
                let answer = || {
                    dbs.par_iter()
                        .zip(&queries)
                        .map(|(db, (_, query))| db.process_query(&kpir_params, kpir_keys, query))
                        .collect::<Vec<_>>()
                };
                let elapsed = |replies: Vec<Vec<u8>>, start: Instant| {
                    let ms = start.elapsed().as_secs_f64() * 1000.0;
                    let fingerprint = cred_id_bits(target.cred_id(), &cuckoo);
                    assert!(queries.iter().zip(replies).any(|((bucket, _), response)| {
                        let record = client.decode_response(&response);
                        extract_bucket_from_response(&kpir_params, &cuckoo, &record, *bucket)
                            .contains(&(target.leaf_idx(), fingerprint, *target.p_key()))
                    }));
                    ms
                };
                let start = Instant::now();
                let serial_ms = elapsed(serial.install(answer), start);
                let start = Instant::now();
                let parallel_ms = elapsed(answer(), start);
                if sample > 0 {
                    serial_samples.push(serial_ms);
                    parallel_samples.push(parallel_ms);
                }
            }
            let load = users as f64 / (buckets * tables * cuckoo.bucket_size()) as f64;
            println!(
                "{height},{size},{tables},{buckets},{load:.4},{:.3},{:.3},{},{}",
                median(&mut serial_samples),
                median(&mut parallel_samples),
                rayon::current_num_threads(),
                large.setup_bytes()
            );
        }
    }
}
