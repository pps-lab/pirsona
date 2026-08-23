/// Split a 32-byte array into two 128-bit Field limbs (big-endian).
/// Returns (hi, lo) where hi contains bytes[0..16] and lo contains bytes[16..32].
/// This avoids BN254 field overflow since P-256 coordinates are 256 bits
/// but BN254 scalar field is ~254 bits.
pub fn bytes32_to_field_limbs(bytes: [u8; 32]) -> (Field, Field) {
    let mut hi: Field = 0;
    let mut lo: Field = 0;
    for i in 0..16 {
        hi = hi * 256 + bytes[i] as Field;
    }
    for i in 16..32 {
        lo = lo * 256 + bytes[i] as Field;
    }
    (hi, lo)
}

/// Poseidon2 hash using the low-level permutation (sponge construction).
/// Poseidon2::hash is pub(crate) in beta.19, so we build it manually.
pub fn poseidon2_hash(input: [Field; 5]) -> Field {
    let mut state: [Field; 4] = [0; 4];
    for i in 0..5 {
        state[0] += input[i];
        state = std::hash::poseidon2_permutation(state, 4);
    }
    state[0]
}

/// Compute a Poseidon2 commitment to a P-256 public key.
/// Splits each coordinate into 128-bit limbs and hashes 4 Field elements.
pub fn compute_key_commitment(
    pub_key_x: [u8; 32],
    pub_key_y: [u8; 32],
    commitment_randomness: Field,
) -> Field {
    let (x_hi, x_lo) = bytes32_to_field_limbs(pub_key_x);
    let (y_hi, y_lo) = bytes32_to_field_limbs(pub_key_y);
    poseidon2_hash([x_hi, x_lo, y_hi, y_lo, commitment_randomness])
}

pub global TREE_DEPTH: u32 = 20;

/// Poseidon2 hash of two field elements (for Merkle tree nodes).
pub fn poseidon2_hash_two(left: Field, right: Field) -> Field {
    let mut state: [Field; 4] = [0; 4];
    state[0] += left;
    state = std::hash::poseidon2_permutation(state, 4);
    state[0] += right;
    state = std::hash::poseidon2_permutation(state, 4);
    state[0]
}

/// Verify a Merkle inclusion proof at the configured tree depth.
pub fn verify_merkle_inclusion(
    leaf: Field,
    path_elements: [Field; TREE_DEPTH],
    path_indices: [Field; TREE_DEPTH],
    root: Field,
) {
    let mut current = leaf;
    for i in 0..TREE_DEPTH {
        if path_indices[i] == 0 {
            current = poseidon2_hash_two(current, path_elements[i]);
        } else {
            current = poseidon2_hash_two(path_elements[i], current);
        }
    }
    assert(current == root, "Merkle inclusion proof failed");
}
