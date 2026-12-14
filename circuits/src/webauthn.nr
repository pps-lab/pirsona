use sha256::sha256_var;

// Maximum sizes for WebAuthn data
pub global MAX_CLIENT_DATA_LEN: u32 = 256;
pub global MAX_AUTH_DATA_LEN: u32 = 128;
pub global MAX_SIGNED_DATA_LEN: u32 = 160; // MAX_AUTH_DATA_LEN + 32 (sha256 hash)
pub global CHALLENGE_B64_LEN: u32 = 43; // 32 bytes = 43 base64url chars (no padding)

/// authenticatorData is at least rpIdHash (32) + flags (1) + signCount (4).
pub global MIN_AUTH_DATA_LEN: u32 = 37;
/// The flags byte of authenticatorData and its user-present and user-verified bits.
pub global FLAGS_BYTE: u32 = 32;
pub global FLAG_UP: u8 = 0x01;
pub global FLAG_UV: u8 = 0x04;

/// How every WebAuthn assertion's clientDataJSON begins. The serialization is fixed by the
/// spec (WebAuthn L2, 5.8.1.1), so the challenge value always starts at byte 36:
///   {"type":"webauthn.get","challenge":"
pub global CLIENT_DATA_PREFIX_LEN: u32 = 36;
global CLIENT_DATA_PREFIX: [u8; CLIENT_DATA_PREFIX_LEN] = [
    123, 34, 116, 121, 112, 101, 34, 58, 34, 119, 101, 98, // {"type":"web
    97, 117, 116, 104, 110, 46, 103, 101, 116, 34, 44, 34, // authn.get","c
    99, 104, 97, 108, 108, 101, 110, 103, 101, 34, 58, 34, // hallenge":"
];
/// Shortest accepted clientDataJSON: prefix, base64url challenge and its closing quote.
pub global MIN_CLIENT_DATA_LEN: u32 = CLIENT_DATA_PREFIX_LEN + CHALLENGE_B64_LEN + 1;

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

/// Verify that clientDataJSON is
///   {"type":"webauthn.get","challenge":"<base64url(challenge)>"...
/// i.e. the fixed prefix, the challenge at byte 36 and its closing quote, all within the
/// hashed length. The positions are fixed, so the prover has no say in where the challenge
/// is read from; bytes past `client_data_json_len` are padding that the hash never reads.
fn verify_challenge_in_client_data(
    client_data_json: [u8; MAX_CLIENT_DATA_LEN],
    client_data_json_len: u32,
    challenge: [u8; 32],
) {
    assert(client_data_json_len >= MIN_CLIENT_DATA_LEN, "clientDataJSON too short");

    for i in 0..CLIENT_DATA_PREFIX_LEN {
        assert(
            client_data_json[i] == CLIENT_DATA_PREFIX[i],
            "clientDataJSON does not start with the webauthn.get prefix",
        );
    }

    let encoded = base64url_encode_challenge(challenge);
    for i in 0..CHALLENGE_B64_LEN {
        assert(
            client_data_json[CLIENT_DATA_PREFIX_LEN + i] == encoded[i],
            "Challenge mismatch in clientDataJSON",
        );
    }
    assert(
        client_data_json[CLIENT_DATA_PREFIX_LEN + CHALLENGE_B64_LEN] == 34, // closing "
        "Challenge is not terminated in clientDataJSON",
    );
}

/// Verify that authenticatorData has the user-present (UP) and user-verified (UV) flags set.
/// The flags byte must lie within `auth_data_len`, so it is among the signed bytes.
fn verify_flags(authenticator_data: [u8; MAX_AUTH_DATA_LEN], auth_data_len: u32) {
    assert(auth_data_len >= MIN_AUTH_DATA_LEN, "authenticatorData too short");
    let flags = authenticator_data[FLAGS_BYTE];
    assert(flags & FLAG_UP == FLAG_UP, "User-present flag is not set");
    assert(flags & FLAG_UV == FLAG_UV, "User-verified flag is not set");
}

/// Verify a WebAuthn authentication signature.
///
/// This implements the WebAuthn signature verification algorithm:
/// 1. Verify clientDataJSON starts with the webauthn.get prefix and the challenge
/// 2. Verify authenticatorData has the UP and UV flags set
/// 3. Hash clientDataJSON with SHA-256
/// 4. Concatenate authenticatorData || hash(clientDataJSON)
/// 5. Hash the concatenation with SHA-256 to get the signed message
/// 6. Verify the ECDSA P-256 signature over the message hash
pub fn verify_webauthn_signature(
    pub_key_x: [u8; 32],
    pub_key_y: [u8; 32],
    signature: [u8; 64],
    authenticator_data: [u8; MAX_AUTH_DATA_LEN],
    auth_data_len: u32,
    client_data_json: [u8; MAX_CLIENT_DATA_LEN],
    client_data_json_len: u32,
    challenge: [u8; 32],
) {
    // Step 1: Verify the prefix and the challenge at its fixed position in clientDataJSON
    verify_challenge_in_client_data(client_data_json, client_data_json_len, challenge);

    // Step 2: Verify the UP and UV flags of authenticatorData
    verify_flags(authenticator_data, auth_data_len);

    // Step 3: Hash clientDataJSON (only the actual bytes, not padding)
    let client_data_hash: [u8; 32] = sha256_var(client_data_json, client_data_json_len);

    // Step 4: Construct signed data = authenticatorData || hash(clientDataJSON)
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

    // Step 5: Hash the signed data
    let msg_hash: [u8; 32] = sha256_var(signed_data, signed_data_len);

    // Step 6: Verify ECDSA P-256 signature
    let valid = std::ecdsa_secp256r1::verify_signature(pub_key_x, pub_key_y, signature, msg_hash);
    assert(valid, "WebAuthn ECDSA signature verification failed");
}

// clientDataJSON for challenge [42; 32], as a browser serializes it.
fn test_client_data() -> ([u8; MAX_CLIENT_DATA_LEN], u32) {
    let json = "{\"type\":\"webauthn.get\",\"challenge\":\"KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio\",\"origin\":\"https://site.test\",\"crossOrigin\":false}"
        .as_bytes();
    let mut padded: [u8; MAX_CLIENT_DATA_LEN] = [0; MAX_CLIENT_DATA_LEN];
    for i in 0..json.len() {
        padded[i] = json[i];
    }
    (padded, json.len())
}

#[test]
fn test_challenge_at_fixed_position() {
    let (cdj, len) = test_client_data();
    verify_challenge_in_client_data(cdj, len, [42; 32]);
}

#[test(should_fail_with = "Challenge mismatch in clientDataJSON")]
fn test_other_challenge_fails() {
    let (cdj, len) = test_client_data();
    verify_challenge_in_client_data(cdj, len, [43; 32]);
}

#[test(should_fail_with = "clientDataJSON does not start with the webauthn.get prefix")]
fn test_wrong_prefix_fails() {
    let (mut cdj, len) = test_client_data();
    cdj[19] = 111; // "webauthn.got"
    verify_challenge_in_client_data(cdj, len, [42; 32]);
}

#[test(should_fail_with = "clientDataJSON does not start with the webauthn.get prefix")]
fn test_challenge_not_at_byte_36_fails() {
    // The same bytes shifted right by one: the challenge now starts at byte 37.
    let (cdj, len) = test_client_data();
    let mut shifted: [u8; MAX_CLIENT_DATA_LEN] = [32; MAX_CLIENT_DATA_LEN];
    for i in 0..len {
        shifted[i + 1] = cdj[i];
    }
    verify_challenge_in_client_data(shifted, len + 1, [42; 32]);
}

#[test(should_fail_with = "Challenge mismatch in clientDataJSON")]
fn test_challenge_elsewhere_fails() {
    // The right prefix, but the challenge member holds another value and the expected
    // challenge only appears later (at byte 100).
    let (mut cdj, len) = test_client_data();
    for i in 0..CHALLENGE_B64_LEN {
        cdj[100 + i] = cdj[CLIENT_DATA_PREFIX_LEN + i];
        cdj[CLIENT_DATA_PREFIX_LEN + i] = 65;
    }
    verify_challenge_in_client_data(cdj, len + 43, [42; 32]);
}

#[test(should_fail_with = "Challenge is not terminated in clientDataJSON")]
fn test_unterminated_challenge_fails() {
    let (mut cdj, len) = test_client_data();
    cdj[CLIENT_DATA_PREFIX_LEN + CHALLENGE_B64_LEN] = 65;
    verify_challenge_in_client_data(cdj, len, [42; 32]);
}

#[test(should_fail_with = "clientDataJSON too short")]
fn test_challenge_past_hashed_length_fails() {
    // The challenge sits in bytes the hash does not cover, so the signature does not bind it.
    let (cdj, _) = test_client_data();
    verify_challenge_in_client_data(cdj, MIN_CLIENT_DATA_LEN - 1, [42; 32]);
}

// authenticatorData of 37 bytes with the given flags byte.
fn test_auth_data(flags: u8) -> [u8; MAX_AUTH_DATA_LEN] {
    let mut auth_data: [u8; MAX_AUTH_DATA_LEN] = [0; MAX_AUTH_DATA_LEN];
    auth_data[FLAGS_BYTE] = flags;
    auth_data
}

#[test]
fn test_flags_up_and_uv() {
    verify_flags(test_auth_data(0x05), MIN_AUTH_DATA_LEN);
    verify_flags(test_auth_data(0x1d), MIN_AUTH_DATA_LEN); // with backup flags, as synced passkeys set
}

#[test(should_fail_with = "User-verified flag is not set")]
fn test_flags_without_uv_fail() {
    verify_flags(test_auth_data(0x01), MIN_AUTH_DATA_LEN);
}

#[test(should_fail_with = "User-present flag is not set")]
fn test_flags_without_up_fail() {
    verify_flags(test_auth_data(0x04), MIN_AUTH_DATA_LEN);
}

#[test(should_fail_with = "authenticatorData too short")]
fn test_flags_past_signed_length_fail() {
    // The flags byte sits in bytes the signature does not cover.
    verify_flags(test_auth_data(0x05), FLAGS_BYTE);
}
