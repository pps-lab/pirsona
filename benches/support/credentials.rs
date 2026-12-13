//! Credential inputs: valid P-256 public keys passed through the ordinary database API.
//! Key generation is setup work, never part of a timed database operation.
use p256::ecdsa::SigningKey;
use pirsona::database::Entry;
use rayon::prelude::*;

pub fn entry(leaf_index: u32) -> Entry {
    let key = SigningKey::random(&mut rand::rngs::OsRng);
    let point = key.verifying_key().to_encoded_point(false);
    let mut credential_id = vec![0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut credential_id);
    Entry {
        leaf_index,
        credential_id,
        key: (point.x().unwrap()[..].try_into().unwrap(), point.y().unwrap()[..].try_into().unwrap()),
    }
}

/// Generates valid credentials in parallel through the ordinary entry path.
pub fn entries(leaves: u32) -> impl ParallelIterator<Item = Entry> {
    (0..leaves).into_par_iter().map(entry)
}
