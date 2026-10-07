# Vega prover

The Pirsona client proof re-implemented on
[microsoft/vega-prover](https://github.com/microsoft/vega-prover), copied from the
proof-of-person repository (`vega/`). Vega is Spartan with Hyrax commitments over
the T-256 curve, whose scalar field is P-256's base field, so the WebAuthn
ECDSA-P256 check is native arithmetic instead of emulated as it is in the Noir
signature circuit (`circuits/`). The Noir circuits stay the reference
implementation; this is the comparison point.

## Statement

One proof covers what the Noir pair (signature circuit + `accumulator-circuit/`)
proves in two:

1. `base64url(challenge)` appears in `clientDataJSON` at a private offset.
2. The signed message is `authenticatorData ‖ SHA-256(clientDataJSON)`, with the
   UV flag set.
3. ECDSA-P256 verifies under the private key `(qx, qy)`.
4. A Poseidon commitment to `(qx, qy)` is a leaf of a Merkle tree with the public
   root. The depth is the path length and is fixed at setup
   (`api::setup_with_depth`); the default is 20.

Public values: `[challenge_hi, challenge_lo, merkle_root]`. Poseidon runs over the
P-256 base field (t = 3, x⁷ S-box), so its roots differ from the BN254 Poseidon2
tree of the Noir circuits. There is no blinded commitment linking two proofs,
because there is only one.

Changes from the proof-of-person copy: the Merkle depth is a runtime parameter
(it was a constant 20) so the benchmark can sweep the paper's heights, and the
iOS FFI crate is left out.

## Build, test, benchmark

```sh
cd vega/core && cargo test --release           # circuit tests (incl. depth 22/28), prove/verify roundtrip
cargo run --release --example bench_native 5   # native timings at depth 20
cd ../../browser-prover
npm run build:vega                             # fetch + patch vega-prover, wasm-pack into vega-pkg/ and vega-pkg-mt/
npm run dev                                    # http://localhost:5173/?prover=vega&height=20
```

Setup is transparent and deterministic: prover and verifier derive their keys
from the circuit, so no key files are shipped. The browser numbers in the paper
table come from `m5_vega_prove_results.json` at the repository root (see
`scripts/plots/README.md`).

## Caveats

- vega-prover is v0.1.0 and unaudited; the vendored ECDSA/BigNat/SHA-256 gadgets
  (from sirosfoundation/zk-cred-vega, BSD-2) are experimental.
- Two wasm builds: `vega-pkg` (single-threaded) and `vega-pkg-mt` (rayon over a
  `wasm-bindgen-rayon` worker pool, `--features threads`). The threaded one needs
  nightly Rust (`build-std` with atomics; pinned to nightly-2026-10-01 in
  `browser-prover/package.json`) and a cross-origin-isolated page. Threads stop
  paying off early: at h=20 on the M5 Pro, 1 thread proves in 946 ms and 8
  threads in 383 ms (10-run sweeps); short 5-run checks gave 462 ms at 4 threads
  and 393 ms at 14, so most of the remaining time is serial.
