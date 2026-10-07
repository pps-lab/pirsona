# Browser prover

Runs both Pirsona UltraHonk proofs — signature and accumulator — entirely in the
visitor's browser, over a real passkey assertion or a WebCrypto-generated P-256
key. Same circuits, same `@aztec/bb.js` version, and the same WASM prover as
`benchmarks/zk-proof.mjs`; only the plumbing around it differs.

## Run locally

```bash
npm install
npm run dev      # http://localhost:5173
```

`npm run dev` first copies the CRS into `public/crs/` (see below). Open the page,
click **Prove (WebCrypto key)** for an unattended run, or **Prove (real
passkey)** to go through Touch ID / Windows Hello.

## What the browser needs that node did not

**Cross-origin isolation.** Barretenberg's multithreaded prover needs
`SharedArrayBuffer`, which browsers only hand out to cross-origin-isolated
pages. Both the dev server (`vite.config.js`) and the production server
(`server.mjs`) send:

```
Cross-Origin-Opener-Policy: same-origin
Cross-Origin-Embedder-Policy: require-corp
```

Without them bb.js silently loads its single-threaded WASM build. That is a
measured 4.3x slowdown on the signature proof, not an error — check the
`crossOriginIsolated` line in the page log if a deployment looks slow.

**A self-hosted CRS.** By default bb.js fetches the Ignition CRS from Aztec's S3
bucket at first use and caches it in IndexedDB. `src/crs.js` instead seeds those
exact IndexedDB keys from `/crs/g1.dat` on our own origin, so a session makes no
third-party requests and nothing has to survive `require-corp`. `npm run
fetch-crs` populates `public/crs/` — from `benchmarks/.bb-crs/` if the node
benchmark has already been run, otherwise by downloading it once.

The signature circuit is a 2^17 UltraHonk instance, so it needs 2^17+1 points =
8.4 MB. The accumulator circuit (2^14) is covered by the same file.

**Browser-native input construction.** `src/inputs.js` replaces `node:crypto`
with WebCrypto and `Buffer` with `Uint8Array`. WebCrypto's ECDSA sign already
returns IEEE-P1363 `r||s`; real authenticators return DER, so the passkey path
runs it through `derToRawSignature` first. Both paths then low-S normalize, since
barretenberg's P-256 verifier rejects high-S signatures.

**No `crsPath`.** That `UltraHonkBackend` option is node-only and is dropped here.

## Deploy

```bash
npm run fetch-crs
flyctl deploy
```

`server.mjs` is a dependency-free static server whose entire reason to exist is
the isolation headers plus range support for the CRS file. The machine does no
proving; every proof happens in the visitor's tab.

**A foreground tab.** See below — this one costs more than everything else.

**One barretenberg instance at a time.** Each instance compiles its own 13 MB
WASM module, allocates its own `WebAssembly.Memory` and spawns its own worker
pool. Holding the Poseidon2 instance and both proving backends open at once is
merely wasteful on a desktop, but it is what makes the run fail on a phone, so
`run()` opens each one, uses it, and tears it down before the next.

**A capped WASM heap on mobile.** bb.js hardcodes a 4 GiB maximum for that
memory. A *shared* heap cannot be relocated when it grows, so engines reserve
the maximum up front — cheap virtual address space on a desktop, but iOS Safari
refuses it. `vite.config.js` rewrites the constant down to 1 GiB at build time,
which still leaves more than double the 431 MiB the signature circuit needs.
Override with `BB_MAX_PAGES` (in 64 KiB pages). The plugin fails the build if
a bb.js upgrade changes the pattern, rather than silently restoring 4 GiB.

## Vega

The **prover** selector (or `?prover=vega`) runs the Vega prover from `../vega/`, the
pps-lab/vega-passkeys submodule that verena.se also uses, in a module worker. By
default it proves the **split** pair: a signature proof and an accumulator proof,
linked by a blinded key commitment, mirroring the Noir circuits. `?vega=combined`
proves verena.se's single statement instead. `npm run build:vega` builds two wasm
packages (needs Rust, wasm-pack, and nightly-2026-10-01 with `rust-src` for the
threaded one):

- `vega-pkg/`: single-threaded; used with `?threads=1` or without
  cross-origin isolation (and by verena.se).
- `vega-pkg-mt/`: atomics + shared memory, with rayon on a `wasm-bindgen-rayon`
  worker pool of `threads` workers. Like barretenberg, it needs COOP/COEP.

Keys are derived from the circuits at the selected height on first use (~1.1 s for
the pair). The result JSON has `"prover": "vega"`, `vegaForm`, `threads`,
`signatureProofMs` / `accumulatorProofMs` (or `proofMs` for combined; witness
generation is included in all of them) and the proof sizes. The page doesn't verify
Vega proofs: the relying party verifies natively, so verification comes from
`vega/core/examples/bench_split.rs` (`native_vega_results.json` at the repository
root).

Measured on the M5 Pro (Chrome 154, foreground tab, 8 threads, 10 iterations):

| height | sig. proof | accum. proof | combined proof | native verify (pair) |
|---|---|---|---|---|
| 20 | 351 ms | 127 ms | 383 ms | 36.8 ms |
| 22 | 353 ms | 130 ms | 400 ms | 39.6 ms |
| 24 | 352 ms | 133 ms | 391 ms | 42.7 ms |
| 26 | 356 ms | 133 ms | 423 ms | 37.0 ms |
| 28 | 355 ms | 140 ms | 420 ms | 38.2 ms |

Proof sizes are 79.9 KB (signature) + 73.6–74.0 KB (accumulator); the combined
proof is 79.9–80.1 KB. On one thread the combined proof takes 946–1116 ms
(`m5_vega_1thread_results.json`, not read by the plot script).

## Tree heights

The **height** selector picks the Merkle path length: 20, 22, 24, 26 or 28. Each
run loads only that height's accumulator circuit, so one run costs one circuit.
`?height=N` seeds the selector for a shareable link, and the chosen height is
recorded as `merklePathLength` in the result JSON.

There is deliberately no all-heights sweep. Doing all five in one run means
holding five circuits, five input sets and five witnesses at once, which is
fine on a desktop and fatal on a phone. Run them one at a time instead, and on
a memory-constrained device reload the page between heights so nothing from the
previous run is still resident.

The signature circuit's compiled bytecode is byte-identical at every height — it
never takes the Merkle path, only the key commitment — so its proof time does
not vary with height. Only the accumulator circuit grows, and it grows slowly:
every height still compiles to a 2^14 UltraHonk instance, so cost rises with the
number of Poseidon2 hashes rather than with the circuit's dyadic size. Across
the whole range the total moves by only a few percent, on the laptop and on the
phone alike -- and on both, height-to-height variance is within run-to-run
noise, so the ordering of the rows is not meaningful.

| height | sig proof | acc proof | total | iPhone total |
|---|---|---|---|---|
| 20 | 1024 ms | 135 ms | 1159 ms | 4465 ms |
| 22 | 1018 ms | 148 ms | 1167 ms | 4580 ms |
| 24 | 991 ms | 143 ms | 1134 ms | 4197 ms |
| 26 | 1029 ms | 147 ms | 1175 ms | 4398 ms |
| 28 | 994 ms | 156 ms | 1150 ms | 4432 ms |

Proof size is 28,360 bytes at every height on both devices.

## Getting results off a device

**Copy results** puts the whole run on the clipboard as one JSON object: the
summary plus every line of the log. On a phone that is the practical way to get
a measurement onto a laptop — with Apple's Universal Clipboard, copy on the
iPhone and paste on the Mac. The log is included because on a failed run it is
the half that matters; the payload is ~2 KB either way. Tapping the results
block selects all of it, if the clipboard API is unavailable.

## Mobile

iOS Safari caps memory per tab far more aggressively than any desktop browser,
and the signature proof is the high-water mark of the whole run. Two escape
hatches, in order of how much they cost:

- **`?threads=N`** — fewer workers, less stack and scheduling pressure inside
  the WASM heap. The default is already lower on mobile (`min(cores, 4)`).
- **`?verify=0`** — skip in-browser verification. Default on mobile. Verifying
  costs another barretenberg instance plus its own SRS, and it is a demo
  convenience rather than part of the protocol: the relying party holds the
  verification keys and verifies. A phone that can prove but not verify has
  lost nothing. The result JSON reports `"verified": "skipped"`.
- **`?st=1`** — the server withholds the isolation headers for that request, so
  the browser denies `SharedArrayBuffer` and bb.js loads its single-threaded
  WASM with a *non-shared* heap. A non-shared heap grows by copying instead of
  reserving its maximum, which is the smallest footprint available. Costs ~4.3x
  in proving time.

The app names the phase it failed in and suggests these when it catches an
allocation failure.

## Measured on an M5 Pro (Chrome 151, 8 threads, Merkle path 20)

| | browser | node |
|---|---|---|
| Signature witness | 23 ms | 25 ms |
| Signature proof | 937 ms | 959 ms |
| Accumulator proof | 120 ms | 122 ms |
| Verification (both, precomputed VK) | 19 ms | 10 ms |

Steady state matches node closely, because both run the same WASM. Peak WASM
heap, from bb.js's own instrumentation, is 431 MiB for the signature circuit and
88 MiB for the accumulator — bb.js reserves a 4 GiB maximum, so there is roughly
an order of magnitude of headroom at this circuit size.

## Measured on an iPhone (iOS 18.7, Safari 26.6, 4 threads, 20 iterations)

Foreground tab, cross-origin isolated, local verification skipped. Full data in
`ios17_prove_results.txt` at the repository root.

| height | sig witness | acc witness | sig proof | acc proof | total |
|---|---|---|---|---|---|
| 20 | 26.1 ms | 7.3 ms | 3908 ms | 557 ms | 4465 ms |
| 22 | 26.4 ms | 7.9 ms | 4000 ms | 580 ms | 4580 ms |
| 24 | 24.8 ms | 8.4 ms | 3629 ms | 568 ms | 4197 ms |
| 26 | 25.0 ms | 9.0 ms | 3815 ms | 583 ms | 4398 ms |
| 28 | 25.3 ms | 9.6 ms | 3820 ms | 612 ms | 4432 ms |

A phone is **3.7-3.9x** slower than the M5 Pro at every height, and the ratio is
flat across the range. Two things make that number less bad than it looks: the
phone runs 4 threads against the laptop's 8, and witness generation is within
noise of the desktop (25 ms vs 24 ms) because it is single-threaded ACVM either
way. The cold signature proof is ~4.1-4.3 s, barely above the warm ~3.8 s, so
WASM tier-up costs far less on Safari than the ~7x first-proof penalty V8 shows.

The phone can prove but not verify: local verification OOMs, which is why these
runs set `?verify=0`. That is not a problem for the protocol -- the relying
party holds the verification keys -- but it does mean client-side verification
cost on iOS remains unmeasured.

Three things cost far more than the choice of browser:

**Tab visibility: 5.3x.** Chrome deprioritizes the renderer process of a hidden
tab, and the WASM worker pool goes with it. Identical build, identical URL,
same tab, only difference being whether the tab was in front:

| | hidden | visible |
|---|---|---|
| Signature proof | ~5,000 ms | 937 ms |

Prove in a foreground tab. The app records `stayedVisible` in its result JSON so
a throttled measurement can never be mistaken for a real one.

**Cross-origin isolation: 4.3x.** Without COOP/COEP, bb.js loads its
single-threaded WASM and the signature proof goes from 937 ms to ~4,100 ms.

**WASM warmup.** The first proof in a fresh profile takes ~7-10 s while V8 tiers
the module up from Liftoff to TurboFan; later page loads start at ~1.3 s cold and
settle at ~0.94 s. bb.js hands the WASM to `WebAssembly.compile` from a data:
URL rather than `compileStreaming` from a response, so Chrome's WASM code cache
never kicks in and every page load recompiles. Budget for that first-proof cost.

## First-visit payload

| | size |
|---|---|
| `index.js` (barretenberg WASM inlined as base64) | 7.7 MB (5.6 MB gzipped) |
| `acvm_js_bg.wasm` (witness generation) | 2.0 MB |
| `noirc_abi_wasm_bg.wasm` | 0.6 MB |
| CRS `g1.dat` | 8.4 MB |
| circuits | 0.2 MB |

Roughly 16 MB over the wire on a cold visit. The CRS lands in IndexedDB and the
rest is immutable-cached, so repeat visits fetch almost nothing.
