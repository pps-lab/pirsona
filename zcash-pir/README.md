# Zcash nullifier-PIR baseline

Models the architecture of
[`valargroup/vote-nullifier-pir`](https://github.com/valargroup/vote-nullifier-pir)
so its cost can be compared against Pirsona on the three axes the paper
reports. **Insertion overhead is the headline result**; latency and
communication are reported alongside it.

Both systems solve the same problem — privately retrieving a Merkle
authentication path for a leaf the client chooses — with opposite
architectures:

| | Pirsona | Zcash nullifier PIR |
|---|---|---|
| Locate the leaf | keyword PIR, 11 Spiral sub-queries + stash | binary search over a **plaintext** Tier 0 — no PIR |
| Retrieve the path | one Spiral query **per level** | **one** query returning a whole subtree block |
| Round trips | 2, strictly sequential | 1 |
| Client compute | decode only | + rehash the retrieved subtree |
| Reusable client state | Spiral public params, amortized over many logins | none; the packing key is re-sent every query |
| Insertion | incremental | full snapshot rebuild |

The sharpest architectural point: **sorting the tree by the lookup key and
publishing its top layers in the clear removes the keyword-PIR step entirely.**
Pirsona needs keyword PIR because credential IDs are not tree indices; Zcash
does not, because nullifiers *are* the sort key.

## Run

```bash
cd zcash-pir
cargo test --release                       # correctness, incl. a full PIR round trip
cargo bench --bench insertion              # the primary result
cargo bench --bench nullifier_pir          # retrieval latency
cargo run --release --example frontier     # the tier-split frontier
python3 scripts/zcash_pir_to_latex.py      # LaTeX tables and SVG figures
```

## Figures

`scripts/zcash_pir_to_latex.py` writes two figures alongside the tables, each
with a `_2x_font` presentation variant:

- **`zcash_pir_insertion_breakdown.svg`** — stacked bars, linear, seconds.
  Shows which stage of a rebuild dominates. At depth 19 the YPIR
  precomputation is roughly three quarters of the total.
- **`zcash_pir_insertion_comparison.svg`** — grouped bars on a **log axis**,
  comparing the full rebuild, the row-local lower bound, and Pirsona's
  incremental insert. A linear axis is useless here: the three quantities span
  about four orders of magnitude, so every bar but one would be invisible. Each
  bar carries its value, which is what makes the ratio readable.

Both are drawn by hand-emitted SVG, as in the root `full_protocol_to_latex.py`
— the Python side is stdlib-only, with no plotting dependency. Figures are
rendered *from* the generated LaTeX tables, so

```bash
python3 scripts/zcash_pir_to_latex.py --figures-from-tables
```

redraws them without re-running a single benchmark. `--skip-figures` writes only
the tables.

Heights with no measurements are dropped from the figures rather than plotted as
zero, so a partial sweep renders honestly and fills in as more heights are run.
The comparison figure keeps a height as soon as *any* series has a value, so the
Zcash bars appear before the Pirsona baseline has been run; the breakdown
requires a complete set of stage measurements.

Heights default to what fits on a workstation. Override without editing:

```text
ZCASH_PIR_HEIGHTS="19 20 22 24 26 28"   Tree heights to sweep (default: 19 20 22)
```

The full paper sweep is `19 20 22 24 26 28`. Depth 26 needs roughly 24 GB and
depth 28 roughly 96 GB of RAM, so run those on the same large instance the root
README calls for. `scripts/zcash_pir_to_latex.py` takes `--heights`,
`--cores`, `--criterion-dir`, `--pirsona-criterion-dir`, and `--out-dir`; it
infers the thread count from the Criterion directory names rather than
hardcoding it, which is what silently emptied the archived tables in
`AWS Benchmarks/`.

The `\oursystem Insertion` comparison row is populated from the root crate's
`database insertion height {h}` benchmark, so run `cargo bench --bench database`
first. That group was previously registered but never executed — this branch
re-enables it, which is why the archived `mutations.tex` has empty insertion and
removal cells.

## Depth 19, the deployed configuration

Measured on an M5 Pro (15 threads, arm64, so the scalar PIR path — a server
with AVX-512 will be faster), at full 524,288-leaf occupancy.

| Insertion stage | Time |
|---|---|
| Punctured ranges | 4.2 ms |
| Leaf commitment | 963 ms |
| Tree rebuild | 718 ms |
| Tier 0 export | 12 µs |
| Tier 1 export | 830 µs |
| Tier 1 encode | 63 ms |
| **YPIR precomputation** | **4.98 s** |
| **Full rebuild** | **≈ 6.7 s** |
| Row-local lower bound | 302 µs |
| *Pirsona `add_user`* | *1.26 ms* |

Retrieval is one round trip totalling ≈ 220 ms (Tier 0 search 15 ns, query
generation 69 ms, server evaluation 144 ms, decode 3.8 ms, subtree rebuild
4.7 ms) at 1.65 MB per query.

## What is excluded from the timings, and why

- **Tier 0 search is excluded from the steady-state latency total.** The
  payload is downloaded once and cached, so a returning client never pays it
  again. It is reported separately and counted in `Cold Start (MB)`.
- **The `row_local_update` lower bound excludes any PIR hint update.** No
  implementation in this family exposes one, and whether SimplePIR's rank-one
  hint update survives YPIR's negacyclic-`A` preprocessing is **unverified**.
  The number is therefore a strict lower bound on a minimal update, not a
  measurement of one. Its value is the gap it exposes: how much of the deployed
  insertion cost is inherent to the architecture rather than a consequence of
  rebuilding wholesale.
- **Fleet redeploy and cache invalidation are not measured.** `pir-tree-spec.md`
  requires a new snapshot to be published and the fleet redeployed, so the real
  operational cost of an insertion is strictly higher than what appears here.
- **Nullifier generation is excluded**, but sorting and sentinel merging are
  *included* — an insertion genuinely re-sorts.
- **Communication is computed analytically, not measured off a wire**, matching
  `find_server_network_costs` in the root crate. Two encodings are reported:
  the raw `u64` serialization the deployed server sends, and the compact
  `modulus_log2` packing the upstream measurement harness reports. They differ
  by about 14%, so conflating them is worth flagging.

## Fidelity

Verified against the published specification:

- The tier derivation reproduces `docs/params.md` byte for byte at depth 19,
  split 12 + 7: Tier 0 = 393,184 B, 4,096 rows of 12,288 B, 98,304 item bits,
  Tier 1 = 50,331,648 B, path `7 + 12 + 10 = 29`.
- The YPIR parameters come out as documented: `poly_len` 4096, `db_cols` 2,
  `nu_1` 0, `nu_2` 1, `p = 2^14`.
- The communication accounting reproduces Valar's published **544 KB** Tier 1
  upload exactly (557,056 B = 544 KiB, under the raw `u64` encoding).
- The split-selection policy independently picks **12 + 7** at depth 19, the
  split Valar actually deployed.

Deliberate substitutions, none of which affect cost but all of which affect
digests:

- **Poseidon over BN254 `Fr`, not Pallas.** Both are ~254-bit prime fields and
  the arities are identical, so timings are representative — but roots here are
  **not** byte-identical to Zcash's and must not be presented as reproducing
  them.
- **The tier split is re-derived per height** rather than pinned at 12 + 7.
  That split was chosen for a depth-19 tree; holding it fixed at depth 28 would
  give a 6 MB PIR response and misrepresent the architecture. Each height is
  benchmarked at the split minimising steady-state bytes, and
  `examples/frontier.rs` prints the whole frontier so the choice is auditable.

## Caveats

- **Occupancy matters and is reported both ways.** The Ironwood pool holds
  ~31,000 nullifiers against a 524,288-leaf capacity. Stages that scale with
  occupancy collapse — leaf commitment falls from 963 ms to 31 ms, tree rebuild
  from 718 ms to 25 ms — while the YPIR precomputation is capacity-driven and
  does not move. At real occupancy the precomputation is essentially the entire
  insertion cost. Quoting one number without saying which would mislead.
- **The two systems prove different predicates.** Zcash proves *non-membership*
  of a nullifier; Pirsona proves *presence* of a credential. The retrieval
  mechanism is the comparable part, not the feature set.
- **This targets the shipped architecture, not the ZIP draft.**
  [zcash/zips#1198](https://github.com/zcash/zips/pull/1198) was closed unmerged
  and never assigned a ZIP number, and the deployed code diverged from it
  (depth 19 not 25, two tiers not three, one query not two, ring degree 4096 not
  2048). Cite the repository.
