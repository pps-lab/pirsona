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

use sha2::{Sha256, Digest};

/// Performs the hash that will be used for the Merkle tree.
/// TODO: Change this from SHA256 to either Poseidon/Sinsemilla
macro_rules! merkle_hash {
    ($($d:expr),+ $(,)?) => {{
        let mut hasher = Sha256::new();
        $(
            let datum: &[u8] = $d;
            hasher.update(datum);
        )+
        let result = hasher.finalize().into();
        result
    }};
}

/// The default value of a Merkle leaf that doesn't correspond to a passkey.
/// This exists mostly for the sake of making this easy to change later.
const MERKLE_LEAF_DEFAULT_VALUE: [u8; 32] = [0u8; 32];

pub struct MerkleTree{
    height: u8,
    tree: Vec<[u8; 32]>,
    free_indices: Vec<usize>, // A list of leaf indices that aren't currently storing a passkey
    leaf_idx_end: usize // One more than the last leaf index which corresponds to a passkey
}

impl MerkleTree {
    pub fn empty_tree() -> Self{
        return MerkleTree {
            height: 0,
            tree: Vec::from([merkle_hash!(&[0])]),
            free_indices: Vec::new(),
            leaf_idx_end: 0
        }
    }

    /// Updates the hashes of all ancestors of the thing at the current node index. 
    /// Assumes node_idx has already been updated. 
    #[inline]
    fn update_ancestor_hashes(&mut self, node_idx: usize) {
        while node_idx > 1 {
            let next_idx = node_idx >> 1;
            self.tree[next_idx - 1] = merkle_hash!(&self.tree[(next_idx << 1) - 1], &self.tree[next_idx << 1])
        }
    }

    /// Doubles the capacity of the Merkle tree, increasing its height by 1.
    fn double_capacity(&mut self){
        let old_height = self.height;
        self.height = old_height + 1;
        let mut new_tree: Vec<[u8; 32]> = Vec::with_capacity((1 << (self.height + 1)) - 1);

        // Assigns the left-side of the tree to be the existing tree.
        // Iterates backwards 
        for h in 0..old_height{ // Iterates over all levels of the old tree
            let offset = 1 << h;
            let old_start = (1 << h) - 1; // The starting index (in the array) of this layer in the old tree
            let old_end = old_start + (1 << h);
            new_tree[old_start+offset..old_end+offset].copy_from_slice(&self.tree[old_start..old_end]);
        }

        // Instantiates the right-hand side of the tree, with the bottom row being all merkle_leaf_default_value
        let mut layer_value = MERKLE_LEAF_DEFAULT_VALUE;
        for h in (0 .. old_height).rev() {
            let start_idx = 3 << h;
            new_tree[start_idx..start_idx+(1<<h)].fill(layer_value);
            layer_value = merkle_hash!(&layer_value, &layer_value);
        }

        // Assigns the top of the tree
        new_tree[0] = merkle_hash!(&new_tree[1], &new_tree[2]);

        self.tree = new_tree;
    }


    /// Inserts an item into the Merkle tree, returning the leaf index at which it was inserted
    pub fn insert(&mut self, item: &[u8]) -> usize {
        let insertion_node_idx;
        if self.free_indices.len() > 0 { // We add things in the space created by a previous index
            insertion_node_idx = self.free_indices.pop().unwrap() + (1 << self.height);
        } else  { // We'll insert items at the end of the Merkle tree. 
            if self.leaf_idx_end < (1 << self.height) {
                self.double_capacity();
            }

            insertion_node_idx  = self.leaf_idx_end + (1 << self.height);
        }

        self.tree[insertion_node_idx - 1] = merkle_hash!(item);
        self.update_ancestor_hashes(insertion_node_idx);

        return insertion_node_idx - (1 << self.height);
    }

    /// Removes the passkey at the given leaf index from the Merkle tree
    pub fn remove(&mut self, leaf_idx: usize){
        let node_idx = leaf_idx + (1 << self.height);
        self.tree[node_idx - 1] = MERKLE_LEAF_DEFAULT_VALUE;

        self.update_ancestor_hashes(node_idx);
        self.free_indices.push(leaf_idx);
    }

    /// Checks that the given leaf data is actually in the tree
    /// Used for testing
    fn verify_membership(&self, leaf_idx: usize, leaf_data: &[u8]) -> bool{
        let node_idx = leaf_idx + (1 << self.height);

        if self.tree[node_idx-1] != merkle_hash!(leaf_data){
            return false;
        }

        return true;
    }

    pub fn from_file(filepath: &OsStr) -> Self{
        todo!()
    }

    pub fn to_file(&self, filepath: &OsStr){
        todo!()
    }
}


#[cfg(test)]
mod tests{
    use super::*;

    /// Checks empty_tree, insert, double_capacity, verify_membership, and remove
    #[test]
    fn basic_merkle_tree_functionalities_test(){
        let mut tree = MerkleTree::empty_tree();

        for num in vec![0, 1, 2, 3, 4, 5]{
            tree.insert(&[num; 32]);
        }

        assert_eq!(tree.height, 3);
        assert_eq!(tree.)

        assert_eq!(tree.verify_membership(3, &[3; 32]));
    }
}