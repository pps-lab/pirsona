# Proof of Person - ZK Circuit

Zero-knowledge circuit that proves knowledge of a WebAuthn passkey private key without revealing the key, signature, or any authentication data.

## What it proves

"I possess the private key for a registered public key (identified by its Poseidon2 commitment), as demonstrated by a valid WebAuthn ECDSA-P256 signature over a fresh challenge."

The verifier learns only:
- The **challenge** (which they generated for this session)
- A **Poseidon2 commitment** to the public key (for registry lookup)

Everything else (public key coordinates, signature, authenticator data, clientDataJSON) stays private.

## Toolchain

| Tool | Version | Notes |
|------|---------|-------|
| nargo | 1.0.0-beta.5 | `noirup -v 1.0.0-beta.5` |
| bb | v0.84.0 | `bbup` (auto-resolves from nargo version) |

> **Beta.18/19 do not work** for proof generation due to a Barretenberg bigfield bug with ECDSA circuits ([AztecProtocol/aztec-packages#14801](https://github.com/AztecProtocol/aztec-packages/issues/14801)).

## Circuit design

### Public inputs
| Input | Type | Purpose |
|-------|------|---------|
| `challenge` | `[u8; 32]` | Binds proof to a specific session |
| `link` | `Field` | Blinded link `H_link(leaf, link_blind)` that joins both proofs |

### Private inputs (witness)
| Input | Type | Source |
|-------|------|--------|
| `pub_key_x` | `[u8; 32]` | P-256 x-coordinate |
| `pub_key_y` | `[u8; 32]` | P-256 y-coordinate |
| `signature` | `[u8; 64]` | Raw r||s (DER-decoded and low-S normalized server-side) |
| `authenticator_data` | `[u8; 128]` | Zero-padded authenticator data |
| `auth_data_len` | `u32` | Actual length (typically 37) |
| `client_data_json` | `[u8; 256]` | Zero-padded clientDataJSON |
| `client_data_json_len` | `u32` | Actual length (typically 106-140) |
| `link_blind` | `Field` | Fresh blinding of the link, shared with the accumulator proof |

The protocol uses two circuits. This package proves WebAuthn signature validity;
`../accumulator-circuit` separately proves Merkle inclusion. Both circuits publish
the same blinded link to the key's leaf, which stays private, allowing signature proving to overlap
the TreePIR round.

### Circuit logic
1. **Link** - Splits each P-256 coordinate into 128-bit limbs (avoids BN254 field overflow), computes their Poseidon2 hash (the key's leaf in the tree), and asserts that `H_link(leaf, link_blind)` is the public `link`. The accumulator circuit takes the leaf and the blind privately and publishes the same `link`.
2. **Challenge binding** - Asserts that `client_data_json` begins with the 36-byte literal `{"type":"webauthn.get","challenge":"`, followed by the in-circuit base64url encoding of the challenge at byte 36 and a closing `"`, and that `client_data_json_len` covers all of it (at least 80), so the challenge lies inside the hashed bytes. The position is fixed; there is no prover-supplied offset.
3. **Flags** - Asserts that `auth_data_len` is at least 37 and that the flags byte `authenticator_data[32]` has the user-present (0x01) and user-verified (0x04) bits set. The byte is among the signed bytes. No rpIdHash is checked.
4. **WebAuthn hash chain** - `msg_hash = SHA-256(authenticator_data || SHA-256(client_data_json))`
5. **ECDSA P-256 verification** - Verifies the signature over `msg_hash` using `std::ecdsa_secp256r1::verify_signature`.

### Stats
- ~5,200 ACIR opcodes / ~119K finalized gates
- 1 external dependency: `noir-lang/sha256` v0.3.0

## Usage

### Compile and run
```bash
nargo compile
nargo execute    # solves witness from Prover.toml
```

### Generate and verify a proof
```bash
mkdir -p target/vk target/proof
bb write_vk -b target/pop_circuit.json -o target/vk
bb prove -b target/pop_circuit.json -w target/pop_circuit.gz -o target/proof
bb verify -k target/vk/vk -p target/proof/proof -i target/proof/public_inputs
```

### Generate a new test vector
```bash
node generate_test_vector.mjs
```
This outputs Prover.toml values with a fresh P-256 key pair and WebAuthn signature. The `link` will be a placeholder (`0x000...`). To get the correct value:
1. Paste the output into `Prover.toml`
2. Temporarily add `println(compute_link(leaf, link_blind));` before the assert in `main.nr`
3. Run `nargo execute` - the printed hex value is the correct link
4. Update `Prover.toml` and remove the println

## Important: signature normalization

Signatures **must be low-S normalized** before feeding to the prover (`s <= P256_ORDER / 2`). If `s > order/2`, replace with `order - s`. The `generate_test_vector.mjs` script does this automatically. Without normalization, `bb prove` will crash with a bigfield assertion error.

## WASM prover (browser / Node.js)

The `prover/` directory contains a JavaScript/TypeScript client that generates proofs using WASM -- no native `bb` binary needed. This is what runs in the browser.

### Setup
```bash
nargo compile    # writes target/pop_circuit.json, which prover/src/test.mjs loads
cd prover
npm install
```

Dependencies: `@noir-lang/noir_js@1.0.0-beta.5`, `@aztec/bb.js@0.72.1`

### API

```typescript
import { PirsonaProver } from './prover/src/index.js';
import circuit from './target/pop_circuit.json';

const prover = new PirsonaProver(circuit);
await prover.init();

// Compute the key's leaf (for registry lookup)
const commitment = await prover.computeKeyCommitment(pubKeyX, pubKeyY);

// Generate proof from WebAuthn authentication response
const proof = await prover.prove({
  pubKeyX,              // Uint8Array(32) - P-256 x-coordinate
  pubKeyY,              // Uint8Array(32) - P-256 y-coordinate
  signature,            // Uint8Array - DER-encoded or raw r||s
  signatureFormat: 'der', // or 'raw' if already decoded
  authenticatorData,    // Uint8Array - from credential.response.authenticatorData
  clientDataJSON,       // Uint8Array - from credential.response.clientDataJSON
  challenge,            // Uint8Array(32) - the original challenge bytes
});

// Verify locally (optional)
const valid = await prover.verify(proof);

await prover.destroy();
```

The prover handles DER decoding, low-S normalization, array padding, and the Poseidon2 leaf and link computation automatically.

### Test
```bash
cd prover
node src/test.mjs
```

Generates a fresh P-256 key pair, signs a WebAuthn assertion, proves it, and verifies -- all in WASM (~14KB proof, ~33 public inputs).

## Known issues

- The `sha256` v0.3.0 dependency has a syntax bug in its test file. The nargo cache at `~/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr` line 282 needs `let (msg_block)` changed to `let msg_block`. This patch is lost on `nargo clean` or re-clone.

## File structure

```
circuits/
  Nargo.toml                # Package config
  Prover.toml               # Test witness values
  generate_test_vector.mjs  # Test vector generator (Node.js)
  src/
    main.nr                 # Entry point, public/private input wiring
    webauthn.nr             # WebAuthn signature verification
    utils.nr                # Poseidon2 key commitment helpers
  prover/
    package.json            # npm package (@noir-lang/noir_js + @aztec/bb.js)
    src/
      index.ts              # PirsonaProver class - main API
      utils.ts              # DER decoding, low-S normalization, padding
      test.mjs              # End-to-end test
```
