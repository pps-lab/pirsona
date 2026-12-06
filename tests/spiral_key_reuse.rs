use spiral_rs::{client::{Client, PublicParameters}, util::params_from_json};
use zk_passkeys::spiral_db_utils::*;

#[test]
fn packing_and_shared_keys_direct_objects() {
    for n in [1, 2] {
        for version in [0, 1] {
            for right in [8, 56] {
                let mut params = get_spiral_mb_params(1);
                params.n = n;
                params.version = version;
                params.t_exp_right = right;
                let mut client = Client::init(&params);
                let keys = client.generate_keys();
                assert_eq!(keys.v_packing.len(), n);
                assert_eq!(keys.v_expansion_right.is_none(), version == 1 && right == 8);
                let encoded = keys.serialize();
                assert_eq!(encoded.len(), params.setup_bytes());
                let restored = PublicParameters::deserialize(&params, &encoded);
                assert_eq!(restored.serialize(), encoded);
                let hashes = vec![[42; 32]; 64];
                let db = SpiralDb::from_hashes(&params, &hashes);
                let query = client.generate_query(0);
                let response = db.process_query(&params, &keys, &query);
                let decoded = client.decode_response(&response);
                assert_eq!(&decoded[..32], &[42; 32]);
            }
        }
    }
}

#[test]
fn all_network_presets_retrieve() {
    let mut failed = Vec::new();
    for json in [
        MB_1_NETWORK,
        MB_2_NETWORK,
        MB_4_NETWORK,
        MB_8_NETWORK,
        MB_17_NETWORK,
        MB_34_NETWORK,
        MB_67_NETWORK,
        MB_134_NETWORK,
        MB_268_NETWORK,
        MB_536_NETWORK,
        GB_1_NETWORK,
    ] {
        let params = params_from_json(&json.replace('\'', "\""));
        let mut client = Client::init(&params);
        let keys = client.generate_keys();
        let db = SpiralDb::from_hashes(&params, &vec![[42; 32]; 64]);
        let query = client.generate_query(0);
        let decoded = client.decode_response(&db.process_query(&params, &keys, &query));
        if decoded[..32] != [42; 32] {
            failed.push(json);
        }
        eprintln!("checked {json}");
    }
    assert!(failed.is_empty(), "Failed presets: {failed:?}");
}
