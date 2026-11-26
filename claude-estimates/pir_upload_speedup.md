# Making the PIR params upload faster (2026-11-09)

## Recommendation
**Send fewer bytes by retuning Spiral: set `t_exp_right` from 56 to 8.** The upload drops from 6.75 MB to 2.03 MB (−70%). The decode failure rate doesn't change measurably, security doesn't change, and server compute per query roughly halves.
- **Effort:** one constant in `pir/core/src/config.rs`, plus a side-by-side rollout. The server database is unaffected (details below).
- **Upload time:** at the measured 2.5–3 Mbit/s, about 15–19 s becomes about 4.5–5.7 s.
- **Optional extras:** 56-bit packing on the wire, then `t_exp_left` 8→4, bring it to 1.32 MB.

Rank the other levers below this one:
- **Pre-uploading:** a real but costly latency hider with a privacy trade-off.
- **QUIC/HTTP/3:** not worth it.
- **Compression:** useless (5–7%).
- **Parameter reuse:** ruled out (it links checks).

| # | option | upload | est. upload @2.5–3 Mbit/s | effort | privacy |
|---|---|---|---|---|---|
| 1 | `t_exp_right` 56→8 | 2.03 MB (−70%) | ~4.5–5.7 s (from 15–19 s) | S (½–1 day with rollout) | none |
| 2 | + 56-bit packing of the coefficients on the wire | 1.78 MB (−74%) | ~4.0–5.0 s | S (~50 lines in wire.rs + test) | none |
| 3 | + `t_exp_left` 8→4 | 1.32 MB (−80%) | ~3.0–3.7 s | XS once 1 lands, but less noise margin; soak-test first | none |
| 4 | pre-upload the next check's params at a random later time | 0 s on the critical path when it hits | – | L (persistent server store, BG upload, TTL, fallback) | timing linkage unless randomised; cellular data use |
| 5 | gateway → PIR over `PIR_INTERNAL_URL` | – | −0.x s of store-and-forward | XS | none |
| 6 | QUIC/HTTP/3 | – | ~0 on a clean link; maybe 0–15% on a lossy one, unproven | L, and it needs the relay operator | direct h3 would bypass OHTTP: no |
| 7 | zstd/xz/gzip | 6.39/6.29/6.39 MB (−5 to −7%) | – | XS | none |
| 8 | reuse params across checks | – | – | – | **breaks unlinkability**: no |

## 1. Where the 6.75 MB goes
The breakdown comes from spiral-rs 0.2.0's `Params::setup_bytes`. The random row of each key is already derived from a 32-byte seed. What's left is 412 polynomials × 2048 coefficients × 8 bytes:

- packing 4 (`t_conv`)
- expansion-left 64 (g = 8 × `t_exp_left` 8)
- **expansion-right 336 (6 rounds × `t_exp_right` 56) = 82% of the upload**
- conversion 8 (2 × `t_conv`)

`t_exp_right = 56` is a base-2 gadget: one digit per bit of q ≈ 2^55.9. That is the most conservative choice there is. It keeps the noise of the GSW ciphertexts produced by query expansion tiny. But the final noise is dominated by the modulus switch to q2 = 2^20 / q1 = 1024, so the extra headroom buys nothing.

## 2. Measurements
Prototype: `spiral-sweep/` next to this note, a standalone crate against crates.io spiral-rs 0.2.0. Run it on the Mac with `cargo run --release -- nu1,nu2,t_gsw,t_conv,t_left,t_right ...`.

What it does, for each parameter set:
- builds a random 2^11-item database with the production dims (nu_1 = 7, nu_2 = 4);
- runs keygen, serialize, deserialize, query and answer, and decodes;
- counts byte errors;
- measures the noise twice: before the modulus switch (decrypting the packed ciphertext mod q) and after it (the error that decoding rounds, as a fraction of the decoding step, where failure is ≥ 0.5).

M5 Pro. "answer" is one query on one thread (`RAYON_NUM_THREADS=1`). Errors are wrong bytes out of all decoded bytes.

| set (left/right) | params | keygen | answer | errors | pre-switch σ (threshold 2^46.9) | post-switch σ | fail / check (31 × 2048 coeffs) |
|---|---|---|---|---|---|---|---|
| 8/56 (today) | 6.75 MB | 178 ms | 238 ms | 0/20480 | 2^36.7–2^37.9 | 0.0735 | ~5e-7 |
| 8/12 | 2.42 MB | 64 ms | – | 0/12288 | 2^37.5 | 0.0726 | ~4e-7 |
| 8/10 | 2.23 MB | 59 ms | 136 ms | 0/20480 | 2^38.2 | 0.0731 | ~5e-7 |
| **8/8** | **2.03 MB** | **55 ms** | **133 ms** | 0/20480 | 2^39.9–2^40.2 | 0.0736 | ~6e-7 |
| 8/7 | 1.93 MB | 60 ms | – | 0/12288 | 2^40.7 | 0.0738 | ~8e-7 |
| 8/6 | 1.83 MB | 49 ms | – | 0/12288 | 2^41.5 | 0.0742 | ~1e-6 |
| 4/8 | 1.51 MB | 42 ms | 111 ms | 0/20480 | 2^40.9 | 0.0734 | ~6e-7 |
| 8/4 | 1.64 MB | – | – | **1137/8192** | 2^46.3 | 0.34 | broken |
| t_gsw 4, t_conv 2, or nu 8/3 with t_gsw 5 | 0.5–1.1 MB | – | – | broken | ≥ 2^49 | ≫ 0.5 | broken |

How to read this:
- **The failure rate.** It is set by the modulus switch (q2_bits = 20). At about 5e-7 per check, it is the same for every working set, today's included. Going from 56 to 8 raises the pre-switch noise by about 2^2.3. That still leaves about 7 bits (128×) below the decryption threshold, and it adds about 0.5% to the post-switch σ.
- **The cliff.** Between 6 and 4, a single gadget digit grows to 2^14. Below `t_exp_right` 6, below `t_conv` 3, or with `t_gsw` smaller than 8, it breaks. 8 sits two steps above the cliff; 10 would be one more notch of margin for +0.2 MB.
- **Security.** RLWE dimension, modulus and error width are unchanged, so the security level is the same. `t` only sets the gadget base of key-switching keys that encrypt the same secret either way.
- **Server compute.** Query expansion is a big share of the work, and its cost scales with `t`. One query, single-threaded, takes 238 → 133 ms (−44%) at 8/8 and 111 ms (−53%) at 4/8. Dev's 2.1 s / 3.85 s rounds should drop by a similar fraction (unverified on Fly's x86/AVX2). That partly makes up for the declined dev resize.
- **Client.** Keygen takes 178 → 55 ms, deserialize 24 → 7 ms.
- **Compression.** gzip −5.3%, zstd -19 −5.5%, xz -9 −6.8%. The coefficients are uniform below q ≈ 2^55.9, so the only redundancy is the empty top byte of each u64. Packing to 56 bits gets the full 12.5% deterministically and for almost no CPU. Compression isn't worth a dependency.

### Real pipeline
Run in a scratch copy of `pir/` (`repo/` next to this note), with only `SPIRAL_MB_4` and `SPIRAL_MB_1` switched to `t_exp_right: 8` and the size assertion in `prod_params_match_the_paper` updated:
- `cargo test --release -p pop-pir -p pir-server --features pop-pir/server`: all 24 tests pass. That includes the wire, roundtrip and HTTP tests.
- Height-20 run (`cargo test --release -p pop-pir --features server --test height20 -- --ignored --nocapture`, 100k entries, M5 Pro, 15 threads):

| | t_exp_right 56 (today) | t_exp_right 8 |
|---|---|---|
| round-1 request with params inline | 6,930,913 B | 2,212,321 B |
| client keygen | 182 ms | 84 ms |
| deserialize params (server) | 26 ms | 9 ms |
| lookup answer (11 sub-DBs) | 402 ms | **199 ms (−50%)** |
| path answer (20 sub-DBs) | 593 ms | **353 ms (−40%)** |
| round-2 request | 328,449 B | 328,449 B (unchanged) |

The path test decodes and checks the Merkle path, and it passes.

Also run at 1,048,000 entries, the tree nearly full (capacity 2^20), with t_exp_right 8: build 10.6 s, lookup answer 191 ms, path answer 298 ms. The path decoded and verified against the root. "0 candidates" in the lookup is the test's synthetic non-curve keys, the same under both sets.

### Rollout
A database built under the 56 set answers 8-set clients with 0 errors: `DBSET=7,4,8,4,8,56 spiral-sweep 7,4,8,4,8,8`, 0/6144. The database encoding depends only on the dims and the moduli, so no rebuild or second database is needed. That allows a side-by-side rollout:
1. **Server.** Hold two `Params` per height, the 56 set and the 8 set. Bump `wire::VERSION` to 2 for the new set. `decode_header` accepts 1 and 2. `pub_params`/`blob_exact` take `setup_bytes()` from the set the header's version selects. The params cache stores the version beside the bytes.
2. **Deploy order.** Server first, then the wasm widget (it ships with the site, so it switches immediately), then the iOS app build.
3. **Retirement.** Drop version 1 once old app builds are gone.

The memory and README numbers ("6.75 MB") need updating with it.

## 3. The other options
**Splitting the parameters per round.** Not possible. Both rounds use the same Spiral parameter set and every query uses all four key kinds (expansion left/right, conversion, packing). The server can't start answering before the whole set has arrived.

**Caching or reusing parameters across checks.** The public parameters are effectively a client identifier: the server would link every check that uses them, which defeats "one fresh client per check". Reuse inside one check (round 1 → round 2, and the 410 retry) is already done.

**Hiding the latency.**
- The iOS app already starts the upload when an invocation link opens it, overlapping Face ID. But Face ID is about 1–2 s against an upload of about 15–19 s, so most of the upload stays on the critical path. After option 1 the overlap covers a much larger share.
- **Pre-uploading the next check's parameters.** This means uploading for check k+1 some time after check k (BGTaskScheduler or background URLSession, with the OHTTP-encapsulated body written to a file).
  - **Gain:** it takes the upload off the critical path entirely.
  - **Cost: privacy.** The PIR service sees "an upload at T_u" and later "a check that references it". If T_u comes right after check k, the two checks are linked by timing on a low-traffic service. So T_u has to be randomised and independent of check times, which in turn needs a long-lived server store: hours or days of TTL instead of 600 s / LRU 32, about 2 MB per active device after option 1, persisted across restarts.
  - **Cost: other.** Wasted cellular data when no check follows, and a 410 fallback when the server lost the parameters.
  - **Verdict:** worth revisiting only if about 5 s after option 1 is still too slow.
- **Uploading at app launch.** In the App Clip flow, launch *is* the check, so there is nothing earlier to hook onto.

**QUIC/HTTP/3.**
- **What advertises h3.** Neither `relay.oblivious.network` nor `*.fly.dev` advertises h3 (the server header is `Fly/…`, no `alt-svc`). Fly's proxy doesn't terminate HTTP/3. `pir.verena.se` (Caddy on AWS) already sends `alt-svc: h3=":443"`, but the app never talks to it directly: it goes through the OHTTP relay.
- **Using it anyway.** The client→relay hop is the slow one, and the relay operator controls it. Getting h3 there means a different relay (for example one on an edge that supports h3) or asking the operator. Going h3 direct to PIR would expose the client IP next to the param_id: a privacy regression.
- **Expected gain.** On the shaped link it is about 0. The earlier report showed that a single TCP flow fills the link and parallel flows don't add throughput. On real cellular, link-layer HARQ/RLC retransmission hides most radio loss from the transport, so QUIC's better loss recovery rarely shows up on bulk uploads. Its clear wins, the 0-/1-RTT handshake and no head-of-line blocking, are worth about 1 RTT here.
- **Verdict:** not worth building.

**Other schemes.** Schemes with smaller or no client keys exist (for example YPIR and Respire, or a SimplePIR-style hint). But TreePIR and the keyword-PIR layout are built on Spiral, and moving would rewrite `pir/core` and both clients. Spiral retuning gets most of the size win for a one-line change. Not evaluated further.

**Gateway → PIR internal URL.** This is from the earlier report and unchanged: a small win on the relay path (store-and-forward), cheap. With a smaller upload, that store-and-forward time also shrinks.

## Left uncommitted / not done
- No change in the shared checkout. The prototype and the patched copy are in the scratchpad, and copies of the prototype source are next to this note (`spiral-sweep/`).
- Not measured on the iPhone. The estimates above scale the parent session's measured 15–19 s by bytes, which holds while the link is the bottleneck (it is).
- Not measured on Fly's x86 build. The compute drop there is extrapolated from the M5 numbers.