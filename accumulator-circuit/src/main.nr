pub global TREE_DEPTH: u32 = 20;

fn bytes32_to_field_limbs(bytes: [u8; 32]) -> (Field, Field) {
    let mut hi: Field = 0;
    let mut lo: Field = 0;
    for i in 0..16 { hi = hi * 256 + bytes[i] as Field; }
    for i in 16..32 { lo = lo * 256 + bytes[i] as Field; }
    (hi, lo)
}

fn commit_key(pub_key_x: [u8; 32], pub_key_y: [u8; 32], randomness: Field) -> Field {
    let (x_hi, x_lo) = bytes32_to_field_limbs(pub_key_x);
    let (y_hi, y_lo) = bytes32_to_field_limbs(pub_key_y);
    let input = [x_hi, x_lo, y_hi, y_lo, randomness];
    let mut state: [Field; 4] = [0; 4];
    for i in 0..5 {
        state[0] += input[i];
        state = std::hash::poseidon2_permutation(state, 4);
    }
    state[0]
}

fn hash_two(left: Field, right: Field) -> Field {
    let mut state: [Field; 4] = [0; 4];
    state[0] += left;
    state = std::hash::poseidon2_permutation(state, 4);
    state[0] += right;
    state = std::hash::poseidon2_permutation(state, 4);
    state[0]
}

fn main(
    pub_key_x: [u8; 32],
    pub_key_y: [u8; 32],
    commitment_randomness: Field,
    merkle_path: [Field; TREE_DEPTH],
    merkle_path_indices: [Field; TREE_DEPTH],
    pub_key_commitment: pub Field,
    merkle_root: pub Field,
) {
    let leaf = commit_key(pub_key_x, pub_key_y, commitment_randomness);
    assert(leaf == pub_key_commitment, "Public key does not match commitment");
    let mut current = leaf;
    for i in 0..TREE_DEPTH {
        if merkle_path_indices[i] == 0 {
            current = hash_two(current, merkle_path[i]);
        } else {
            current = hash_two(merkle_path[i], current);
        }
    }
    assert(current == merkle_root, "Merkle inclusion proof failed");
}
