mod utils;
mod webauthn;

use utils::compute_key_commitment;
use webauthn::{verify_webauthn_signature, MAX_CLIENT_DATA_LEN, MAX_AUTH_DATA_LEN};

// Signature proof for the pipelined Proof of Person protocol.
///
/// Proves: "I possess the private key corresponding to a registered public key,
/// as demonstrated by a valid WebAuthn signature, without revealing the key or signature."
///
/// Public inputs:
///   - challenge: 32-byte random challenge (binds proof to a specific session)
///   - pub_key_commitment: randomized Poseidon2 commitment linking both proofs
///
/// Private inputs (witness):
///   - pub_key_x, pub_key_y: P-256 public key coordinates
///   - signature: raw r||s ECDSA signature (64 bytes, DER-decoded server-side)
///   - authenticator_data: WebAuthn authenticator data (zero-padded to 128 bytes)
///   - auth_data_len: actual length of authenticator_data
///   - client_data_json: WebAuthn client data JSON (zero-padded to 256 bytes)
///   - client_data_json_len: actual length of client_data_json
///   - challenge_offset: byte offset where base64url challenge starts in client_data_json
///   - commitment_randomness: blinding used by both linked proofs
fn main(
    // Private inputs
    pub_key_x: [u8; 32],
    pub_key_y: [u8; 32],
    signature: [u8; 64],
    authenticator_data: [u8; MAX_AUTH_DATA_LEN],
    auth_data_len: u32,
    client_data_json: [u8; MAX_CLIENT_DATA_LEN],
    client_data_json_len: u32,
    challenge_offset: u32,
    commitment_randomness: Field,
    // Public inputs
    challenge: pub [u8; 32],
    pub_key_commitment: pub Field,
) {
    // 1. Verify the public key matches the claimed commitment
    let computed_commitment = compute_key_commitment(
        pub_key_x,
        pub_key_y,
        commitment_randomness,
    );
    assert(computed_commitment == pub_key_commitment, "Public key does not match commitment");

    // 2. Verify the WebAuthn signature (challenge binding + ECDSA verification)
    verify_webauthn_signature(
        pub_key_x,
        pub_key_y,
        signature,
        authenticator_data,
        auth_data_len,
        client_data_json,
        client_data_json_len,
        challenge_offset,
        challenge,
    );
}
