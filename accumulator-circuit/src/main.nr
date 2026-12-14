pub global TREE_DEPTH: u32 = 20;

/// Domain tag of the blinded link (tree nodes use 0). As in circuits/src/utils.nr.
global TAG_LINK: Field = 1;

/// H_link(leaf, blind), as the signature circuit computes it.
fn compute_link(leaf: Field, blind: Field) -> Field {
    let mut state: [Field; 4] = [0, 0, 0, TAG_LINK];
    state[0] += leaf;
    state = std::hash::poseidon2_permutation(state, 4);
    state[0] += blind;
    state = std::hash::poseidon2_permutation(state, 4);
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

/// Accumulator proof: the leaf inside the public link is in the tree with the public root.
/// The leaf (the key's commitment) stays private; `link_blind` is the signature proof's.
fn main(
    leaf: Field,
    link_blind: Field,
    merkle_path: [Field; TREE_DEPTH],
    merkle_path_indices: [Field; TREE_DEPTH],
    link: pub Field,
    merkle_root: pub Field,
) {
    assert(compute_link(leaf, link_blind) == link, "Leaf does not match link");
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
