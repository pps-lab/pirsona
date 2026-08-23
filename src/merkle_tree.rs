//! Merkle trees. These are padded out to be perfect binary trees.
//! We will refer to 'node indices' to mean the following indexing.
//! **NOTE: This is 1 more than the actual index in the array.**
//!        1
//!     /     \
//!    2       3
//!   / \     / \
//!  4   5   6   7
//!  ...  
//!  0   1   2   3 <-- leaf indices, which are equal to node indices of the leaves - 2^h

use std::ffi::OsStr;
use ark_bn254::Fr;
use light_poseidon::{Poseidon, PoseidonBytesHasher};
use rayon::prelude::*;
use crate::{keyword_pir::PublicKey, tree_indexing::*};
pub type MerkleHash = [u8; 32];
pub type MerklePath = Vec<MerkleHash>;

/// Performs the hash that will be used for the Merkle tree.
pub fn poseidon_merkle_hash(inputs: &[&[u8]]) -> MerkleHash {
    // Split byte strings into elements that are unconditionally smaller than
    // the BN254 scalar-field modulus, avoiding reduction-induced collisions.
    let field_elements: Vec<[u8; 32]> = inputs
        .iter()
        .flat_map(|input| input.chunks(16))
        .map(|chunk| {
            let mut element = [0u8; 32];
            element[32 - chunk.len()..].copy_from_slice(chunk);
            element
        })
        .collect();
    let field_element_refs: Vec<&[u8]> = field_elements
        .iter()
        .map(|element| element.as_slice())
        .collect();
    let mut poseidon = Poseidon::<Fr>::new_circom(field_elements.len())
        .expect("unsupported number of Merkle hash inputs");
    poseidon
        .hash_bytes_be(&field_element_refs)
        .expect("Merkle hash inputs must be nonempty and at most 32 bytes")
}

#[macro_export] macro_rules! merkle_hash {
    ($($d:expr),+ $(,)?) => {{
        $crate::merkle_tree::poseidon_merkle_hash(&[$($d),+])
    }};
}

/// The default value of a Merkle leaf that doesn't correspond to a passkey.
/// This exists mostly for the sake of making this easy to change later.
pub const MERKLE_LEAF_DEFAULT_HASH_VALUE: MerkleHash = [0u8; 32];

#[derive(PartialEq, Debug)]
pub struct MerkleTree {
    height: usize,
    tree: Vec<MerkleHash>,              // A list of the hashes in the Merkle tree
    free_indices: Vec<usize>,           // A list of leaf indices that aren't currently storing a passkey
    leaf_idx_end: usize,                // One more than the last leaf index which corresponds to a passkey
}

impl MerkleTree {
    pub fn new(height: usize) -> Self {
        let mut result = Self::from_leaves(&vec![[0; 33]; 1 << height]);
        result.leaf_idx_end = 0;
        result
    }

    pub fn empty_tree() -> Self {
        MerkleTree {
            height: 0,
            tree: Vec::from([merkle_hash!(&[0])]),
            free_indices: Vec::new(),
            leaf_idx_end: 0,
        }
    }

    // Generates a Merkle tree with the given leaf pre-images, in that order
    pub fn from_leaves(leaves: &Vec<PublicKey>) -> Self {
        let height = (usize::BITS - (leaves.len() - 1).leading_zeros()) as usize;
        
        let tree_len = (1 << (height + 1)) - 1;
        let mut tree = vec![MERKLE_LEAF_DEFAULT_HASH_VALUE; tree_len];
        
        // Sets the layer of leaves
        let leaf_offset = (1 << height) - 1;
        tree[leaf_offset..leaf_offset + leaves.len()]
            .par_iter_mut()
            .zip(leaves.par_iter())
            .for_each(|(leaf_hash, leaf)| *leaf_hash = merkle_hash!(leaf));

        // Sets remaining merkle hashes
        for level in (0..height).rev() {
            let parent_offset = (1 << level) - 1;
            let child_offset = (1 << (level + 1)) - 1;
            let (parents, children) = tree.split_at_mut(child_offset);

            parents[parent_offset..child_offset]
                .par_iter_mut()
                .enumerate()
                .for_each(|(i, parent)| {
                    *parent = merkle_hash!(&children[i << 1], &children[(i << 1) + 1]);
                });
        }

        MerkleTree { 
            height,
            tree,
            free_indices: Vec::new(),
            leaf_idx_end: leaves.len()
        }
    }

    /// Updates the hashes of all ancestors of the thing at the current node index.
    /// Assumes node_idx has already been updated.
    #[inline]
    fn update_ancestor_hashes(&mut self, mut node_idx: usize) {
        while node_idx > 1 {
            node_idx = node_idx >> 1;
            self.tree[arr_idx(node_idx)] =
                merkle_hash!(&self.tree[(node_idx << 1) - 1], &self.tree[node_idx << 1])
        }
    }

    /// Doubles the capacity of the Merkle tree, increasing its height by 1.
    fn double_capacity(&mut self) {
        let old_height = self.height;

        self.height = old_height + 1;
        let new_tree_length = (1 << (self.height + 1)) - 1;

        // Updates Merkle tree elements
        let mut new_tree: Vec<MerkleHash> = vec![MERKLE_LEAF_DEFAULT_HASH_VALUE; new_tree_length]; // Zero-initialized vec

        // Assigns the left-side of the tree to be the existing tree.
        // Iterates backwards
        for h in 0..=old_height {
            // Iterates over all levels of the old tree
            let offset = 1 << h;
            let old_start = (1 << h) - 1; // The starting index (in the array) of this layer in the old tree
            let old_end = old_start + (1 << h);

            new_tree[old_start + offset..old_end + offset]
                .copy_from_slice(&self.tree[old_start..old_end]);
        }

        // Instantiates the right-hand side of the tree, with the bottom row being all merkle_leaf_default_value
        let mut layer_value = MERKLE_LEAF_DEFAULT_HASH_VALUE;
        for h in (0..=old_height).rev() {
            let start_idx = (3 << h) - 1;
            new_tree[start_idx..start_idx + (1 << h)].fill(layer_value);
            layer_value = merkle_hash!(&layer_value, &layer_value);
        }

        // Assigns the top of the tree
        new_tree[0] = merkle_hash!(&new_tree[1], &new_tree[2]);

        self.tree = new_tree;
    }

    /// Inserts an item into the Merkle tree, returning the leaf index at which it was inserted
    pub fn insert(&mut self, item: &[u8]) -> usize {
        let insertion_node_idx= if let Some(leaf_idx) = self.free_indices.pop() {
            node_idx(leaf_idx, self.height) // We take an index from the list of freed indices
        } else {
            if self.leaf_idx_end >= (1 << self.height) {
                self.double_capacity();
            }

            self.leaf_idx_end += 1;
            node_idx(self.leaf_idx_end - 1, self.height)
        };

        self.tree[arr_idx(insertion_node_idx)] = merkle_hash!(item);
        self.update_ancestor_hashes(insertion_node_idx);

        return insertion_node_idx - (1 << self.height);
    }

    /// Removes the passkey at the given leaf index from the Merkle tree
    pub fn remove(&mut self, leaf_idx: usize) {
        if self.free_indices.contains(&leaf_idx) {
            return;
        }

        let node_idx = node_idx(leaf_idx, self.height);
        self.tree[arr_idx(node_idx)] = MERKLE_LEAF_DEFAULT_HASH_VALUE;

        self.update_ancestor_hashes(node_idx);
        self.free_indices.push(leaf_idx);
    }

    pub fn get_height(&self) -> usize {self.height}
    pub fn get_tree_vec(&self) -> &Vec<MerkleHash> {&self.tree}

    pub fn valid_path(&self, path: &MerklePath, item: &[u8], leaf_idx: usize) -> bool {
        let mut cur_hash = merkle_hash!(item);
        let mut dirs = leaf_idx + (1 << self.height);

        for level_hash in path.iter().rev(){
            if dirs % 2 == 0 {
                cur_hash = merkle_hash!(&cur_hash, level_hash);
            } else {
                cur_hash = merkle_hash!(level_hash, &cur_hash);
            }

            dirs >>= 1;
        }
        
        cur_hash == self.tree[0]
    }

    /// TODO: how do I want to make this compatible with also storing other db information?
    /// I could make it take a file writing buffer instead of a filepath?
    pub fn from_file(_filepath: &OsStr) -> Self {
        todo!()
    }

    pub fn to_file(&self, _filepath: &OsStr) {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hex conversion functions by Henry Duke Pickle (ty lol :) )
    fn parse_hex_char(one: char) -> u8 {
        if '0' <= one && one <= '9' {
            (one as u8) - ('0' as u8)
        } else {
            (one as u8) - ('a' as u8) + 10
        }
    }

    fn parse_byte(first: char, second: char) -> u8 {
        parse_hex_char(first) * 0x10 + parse_hex_char(second)
    }

    fn parse_hex_str(str: &str) -> Vec<u8> {
        str.chars()
            .collect::<Vec<char>>()
            .chunks(2)
            .map(|x| parse_byte(x[0], x[1]))
            .collect::<Vec<u8>>()
    }

    #[test]
    // Checks the merkle hash function against sha256sum. TODO: fix this and figure out what's going on
    // 0000000000000000000000000000000000000000
    fn merkle_hash_is_sha256() {
        println!("{:?}", merkle_hash!(&[0; 32]));
        assert_eq!(
            merkle_hash!(&[0; 32]),
            parse_hex_str("4c7f3da0386523b102328418c28d886bb9dc9c555671884e8fcc9bcba407e819").as_slice() //.iter().rev().collect::<Vec<u8>>().as_slice()
        );

        assert_eq!(
            merkle_hash!(&[1; 32], &[2; 32]),
            [0x2d, 0x1b, 0xe4, 0xdc, 0x51, 0x6e, 0x9a, 0x7d, 0x8f, 0x31, 0x8a, 0xb7, 0x5a, 0x22, 0x91, 0x1e, 0xa1, 0x87, 0x1b, 0xd3, 0x44, 0x3d, 0x7e, 0x12, 0x5c, 0x98, 0x68, 0x76, 0x9e, 0xd1, 0x18, 0x9d]
        )
    }

    #[test]
    fn merkle_hash_is_poseidon() {
        assert_eq!(
            merkle_hash!(&[1; 32], &[2; 32]),
            [
                0x21, 0x8a, 0x99, 0x27, 0xd0, 0x1e, 0xb5, 0x31,
                0x85, 0xfe, 0x7d, 0x9d, 0x5a, 0xce, 0xe2, 0x04,
                0xfe, 0x30, 0x09, 0x00, 0x93, 0x7c, 0x7a, 0x5a,
                0x21, 0x79, 0x2e, 0xb7, 0x5a, 0xa0, 0x61, 0x3d,
            ],
        );
    }

    #[test]
    /// Checks empty_tree, insert, double_capacity, and remove
    fn basic_merkle_tree_functionalities_test() {
        // Generates what the Merkle tree should be (only for height 3)
        fn get_height_3_merkle_tree(layer_3_hashes: [MerkleHash; 8]) -> [MerkleHash; 15]{
            let layer_2_hashes = [
                merkle_hash!(&layer_3_hashes[0], &layer_3_hashes[1]),
                merkle_hash!(&layer_3_hashes[2], &layer_3_hashes[3]),
                merkle_hash!(&layer_3_hashes[4], &layer_3_hashes[5]),
                merkle_hash!(&layer_3_hashes[6], &layer_3_hashes[7])
            ];
            
            let layer_1_hashes = [
                merkle_hash!(&layer_2_hashes[0], &layer_2_hashes[1]),
                merkle_hash!(&layer_2_hashes[2], &layer_2_hashes[3])
            ];

            let root_hash = merkle_hash!(&layer_1_hashes[0], &layer_1_hashes[1]);

            let mut expected_tree  = [[0; 32]; 15];
            expected_tree[0] = root_hash;
            expected_tree[1..3].copy_from_slice(&layer_1_hashes[..]);
            expected_tree[3..7].copy_from_slice(&layer_2_hashes[..]);
            expected_tree[7..15].copy_from_slice(&layer_3_hashes[..]);

            expected_tree
        }

        let mut tree = MerkleTree::empty_tree();

        for num in vec![0, 1, 2, 3, 4] {
            tree.insert(&[num; 32]);
        }

        let mut layer_3_hashes = [
            merkle_hash!(&[0; 32]),
            merkle_hash!(&[1; 32]),
            merkle_hash!(&[2; 32]),
            merkle_hash!(&[3; 32]),
            merkle_hash!(&[4; 32]),
            MERKLE_LEAF_DEFAULT_HASH_VALUE,
            MERKLE_LEAF_DEFAULT_HASH_VALUE,
            MERKLE_LEAF_DEFAULT_HASH_VALUE
        ];

        assert_eq!(tree.height, 3);
        assert!(tree.free_indices.is_empty());
        assert_eq!(tree.tree, get_height_3_merkle_tree(layer_3_hashes));

        // Tests deletion
        tree.remove(3);
        tree.remove(3); // Repeat deletion shouldn't do anything
        tree.remove(1);

        layer_3_hashes[3] = MERKLE_LEAF_DEFAULT_HASH_VALUE;
        layer_3_hashes[1] = MERKLE_LEAF_DEFAULT_HASH_VALUE;

        assert_eq!(tree.height, 3);
        assert_eq!(tree.free_indices.len(), 2);
        assert_eq!(tree.tree, get_height_3_merkle_tree(layer_3_hashes));

        // Tests insertion after deletion
        tree.insert(&[5; 32]);
        tree.insert(&[6; 32]);
        tree.insert(&[7; 32]);

        layer_3_hashes[1] = merkle_hash!(&[5; 32]);
        layer_3_hashes[3] = merkle_hash!(&[6; 32]);
        layer_3_hashes[5] = merkle_hash!(&[7; 32]);

        assert_eq!(tree.height, 3);
        assert!(tree.free_indices.is_empty());
        assert_eq!(tree.tree, get_height_3_merkle_tree(layer_3_hashes));
    }
}
