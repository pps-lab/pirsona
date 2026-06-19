//! Merkle trees. These are padded out to be perfect binary trees.
//! Nodes contain additional auxiliary information to help with TreePIR
//! We will refer to 'node indices' to mean the following indexing. This is 1 more than the actual index in the array.
//!        1
//!     /     \
//!    2       3
//!   / \     / \
//!  4   5   6   7
//!  ...  
//!  0   1   2   3 <-- leaf indices, which are equal to node indices of the leaves - 2^h

use sha2::{Sha256, Digest}; // TODO: replace this with Poseidon/Sinsemilla by changing the merkle_hash function

/// Performs the hash that will be used for the Merkle tree.
fn merkle_hash(data: &[u8]) -> [u8; 32]{
    let mut hasher = Sha256::new();
    hasher.update(data);
    return hasher.finalize().into();
}

pub struct MerkleTree{
    height: u8,
    tree: Vec<[u8; 32]>,
    free_indices: Vec<u64>, // A list of the indices that aren't currently storing a passkey
    leaf_idx_end: u64 // The last index of a leaf corresponding to a passkey + 1 
}

impl MerkleTree {
    pub fn empty_tree() -> Self{
        return MerkleTree {
            height: 0,
            tree: Vec::from([merkle_hash(&[0])]),
            free_indices: Vec::new(),
            leaf_idx_end: 0
        }
    }

    /// Updates the hashes of all ancestors of the thing at the current node index
    #[inline]
    fn update_hashes() {
        todo!()
    }
    
    /// Inserts an item into the Merkle tree, returning the leaf index at which it was inserted
    pub fn insert(&mut self, item: &[u8]) -> u64 {
        if self.free_indices.len() > 0 { // We add things in the space created by a previous index
            let idx = self.free_indices.pop().unwrap();

            return idx - 1 << self.height;
        } else if self.leaf_idx_end < 1 << self.height { // We 
            todo!()
        } else { // Have to pad to a Merkle tree of a larger size.
            todo!()
        }
    }

    /// Removes the passkey at the given index from the Merkle tree
    fn remove(&self, idx: u64){
        todo!()
    }


}