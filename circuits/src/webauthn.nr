use sha256::sha256_var;

// Maximum sizes for WebAuthn data
pub global MAX_CLIENT_DATA_LEN: u32 = 256;
pub global MAX_AUTH_DATA_LEN: u32 = 128;
pub global MAX_SIGNED_DATA_LEN: u32 = 160; // MAX_AUTH_DATA_LEN + 32 (sha256 hash)
pub global CHALLENGE_B64_LEN: u32 = 43; // 32 bytes = 43 base64url chars (no padding)

/// Base64url alphabet lookup table
global BASE64URL_ALPHABET: [u8; 64] = [
    65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, // A-M
    78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, // N-Z
    97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, // a-m
    110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121, 122, // n-z
    48, 49, 50, 51, 52, 53, 54, 55, 56, 57, // 0-9
    45, 95 // - _  (base64url uses - and _ instead of + and /)
];

/// Base64url-encode a 32-byte challenge into 43 characters.
/// Standard base64 would produce 44 chars with padding; base64url omits the trailing '='.
fn base64url_encode_challenge(challenge: [u8; 32]) -> [u8; CHALLENGE_B64_LEN] {
    let mut encoded: [u8; CHALLENGE_B64_LEN] = [0; CHALLENGE_B64_LEN];
    let mut i: u32 = 0; // input index
    let mut o: u32 = 0; // output index

    // Process full 3-byte groups (10 groups = 30 bytes -> 40 chars)
    for _group in 0..10 {
        let b0 = challenge[i] as u32;
        let b1 = challenge[i + 1] as u32;
        let b2 = challenge[i + 2] as u32;

        encoded[o]     = BASE64URL_ALPHABET[(b0 >> 2)];
        encoded[o + 1] = BASE64URL_ALPHABET[((b0 & 3) << 4) | (b1 >> 4)];
        encoded[o + 2] = BASE64URL_ALPHABET[((b1 & 15) << 2) | (b2 >> 6)];
        encoded[o + 3] = BASE64URL_ALPHABET[(b2 & 63)];

        i += 3;
        o += 4;
    }

    // Remaining 2 bytes (32 - 30 = 2) -> 3 base64url chars (no padding)
    let b0 = challenge[i] as u32;
    let b1 = challenge[i + 1] as u32;

    encoded[o]     = BASE64URL_ALPHABET[(b0 >> 2)];
    encoded[o + 1] = BASE64URL_ALPHABET[((b0 & 3) << 4) | (b1 >> 4)];
    encoded[o + 2] = BASE64URL_ALPHABET[((b1 & 15) << 2)];

    encoded
}

/// Verify that the base64url-encoded challenge appears at the given offset
/// in the clientDataJSON.
fn verify_challenge_in_client_data(
    client_data_json: [u8; MAX_CLIENT_DATA_LEN],
    challenge_offset: u32,
    challenge: [u8; 32],
) {
    let encoded = base64url_encode_challenge(challenge);

    for i in 0..CHALLENGE_B64_LEN {
        assert(
            client_data_json[challenge_offset + i] == encoded[i],
            "Challenge mismatch in clientDataJSON",
        );
    }
}

/// Verify a WebAuthn authentication signature.
///
/// This implements the WebAuthn signature verification algorithm:
/// 1. Verify the challenge is embedded in clientDataJSON
/// 2. Hash clientDataJSON with SHA-256
/// 3. Concatenate authenticatorData || hash(clientDataJSON)
/// 4. Hash the concatenation with SHA-256 to get the signed message
/// 5. Verify the ECDSA P-256 signature over the message hash
pub fn verify_webauthn_signature(
    pub_key_x: [u8; 32],
    pub_key_y: [u8; 32],
    signature: [u8; 64],
    authenticator_data: [u8; MAX_AUTH_DATA_LEN],
    auth_data_len: u32,
    client_data_json: [u8; MAX_CLIENT_DATA_LEN],
    client_data_json_len: u32,
    challenge_offset: u32,
    challenge: [u8; 32],
) {
    // Step 1: Verify challenge is present in clientDataJSON
    verify_challenge_in_client_data(client_data_json, challenge_offset, challenge);

    // Step 2: Hash clientDataJSON (only the actual bytes, not padding)
    let client_data_hash: [u8; 32] = sha256_var(client_data_json, client_data_json_len);

    // Step 3: Construct signed data = authenticatorData || hash(clientDataJSON)
    let mut signed_data: [u8; MAX_SIGNED_DATA_LEN] = [0; MAX_SIGNED_DATA_LEN];
    for i in 0..MAX_AUTH_DATA_LEN {
        if i < auth_data_len {
            signed_data[i] = authenticator_data[i];
        }
    }
    for i in 0..32 {
        signed_data[auth_data_len + i] = client_data_hash[i];
    }
    let signed_data_len = auth_data_len + 32;

    // Step 4: Hash the signed data
    let msg_hash: [u8; 32] = sha256_var(signed_data, signed_data_len);

    // Step 5: Verify ECDSA P-256 signature
    let valid = std::ecdsa_secp256r1::verify_signature(pub_key_x, pub_key_y, signature, msg_hash);
    assert(valid, "WebAuthn ECDSA signature verification failed");
}
