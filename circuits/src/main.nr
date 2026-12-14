mod utils;
mod webauthn;

use utils::compute_key_commitment;
use webauthn::{verify_webauthn_signature, MAX_CLIENT_DATA_LEN, MAX_AUTH_DATA_LEN};

use utils::compute_link;

/// Signature proof for the pipelined Proof of Person protocol.
///
/// Proves: "I hold a valid WebAuthn signature, made with user presence and verification,
/// over the challenge, under the public key whose leaf is inside the blinded link",
/// without revealing the key, its leaf or the signature.
///
/// Public inputs:
///   - challenge: 32-byte random challenge (binds proof to a specific session)
///   - link: H_link(leaf, link_blind), the value that joins this proof to the accumulator proof
///
/// Private inputs (witness):
///   - pub_key_x, pub_key_y: P-256 public key coordinates
///   - signature: raw r||s ECDSA signature (64 bytes, DER-decoded server-side)
///   - authenticator_data: WebAuthn authenticator data (zero-padded to 128 bytes)
///   - auth_data_len: actual length of authenticator_data
///   - client_data_json: WebAuthn client data JSON (zero-padded to 256 bytes)
///   - client_data_json_len: actual length of client_data_json
///   - link_blind: fresh blinding of the link, shared with the accumulator proof
fn main(
    // Private inputs
    pub_key_x: [u8; 32],
    pub_key_y: [u8; 32],
    signature: [u8; 64],
    authenticator_data: [u8; MAX_AUTH_DATA_LEN],
    auth_data_len: u32,
    client_data_json: [u8; MAX_CLIENT_DATA_LEN],
    client_data_json_len: u32,
    link_blind: Field,
    // Public inputs
    challenge: pub [u8; 32],
    link: pub Field,
) {
    // 1. The link is the blinded commitment to this public key (its leaf in the tree)
    let leaf = compute_key_commitment(pub_key_x, pub_key_y);
    assert(compute_link(leaf, link_blind) == link, "Public key does not match link");

    // 2. Verify the WebAuthn signature (clientDataJSON prefix and challenge at its fixed
    //    position, UP and UV flags + ECDSA verification)
    verify_webauthn_signature(
        pub_key_x,
        pub_key_y,
        signature,
        authenticator_data,
        auth_data_len,
        client_data_json,
        client_data_json_len,
        challenge,
    );
}
