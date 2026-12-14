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
python3 scripts/zcash_pir_to_latex.py      # LaTeX tables and PDF figures
```

The latency table puts both systems side by side, so the Pirsona half has to be
measured on the **same machine** -- Criterion's group name embeds rayon's thread
count, and the script reads one thread count for both halves:

```bash
cd ..                                              # the root crate
PIR_BENCH_HEIGHTS=19 cargo bench --bench full_protocol
cd zcash-pir
ZCASH_PIR_HEIGHTS=19 cargo bench --bench nullifier_pir
python3 scripts/zcash_pir_to_latex.py --heights 19
```

Restrict both height lists to what you intend to measure. Each bench builds the
database for every height in its list before Criterion's name filter applies,
so a name filter alone does not save the setup cost.

## Figures

`scripts/zcash_pir_to_latex.py` writes two PDF figures alongside the tables:

- **`zcash_pir_insertion_breakdown.pdf`** — stacked bars showing each rebuild
  stage as a **share** of the total, with the absolute total above each bar.
  Shares rather than seconds because rebuild time grows by roughly 4x every two
  levels: on an absolute axis every height below the largest collapses into a
  sliver and the composition, which is the whole point, becomes invisible.
- **`zcash_pir_insertion_comparison.pdf`** — the headline. Grouped bars on a
  **log axis** against Pirsona's incremental insert. Log because the two differ
  by more than three orders of magnitude, so on a linear axis the Pirsona bar
  would be invisible.

Both come from the shared style module at `../scripts/plotstyle.py`, so every
figure in the paper uses one typeface, palette and set of weights. It uses the
Okabe-Ito palette (colourblind-safe and legible in greyscale), serif type
matching LaTeX body text, and PDF output with embedded TrueType so figure text
stays selectable in the compiled paper. **This is the only part of the pipeline
with a non-stdlib dependency**: `pip install -r ../scripts/requirements.txt`.

Figures are rendered *from* the generated LaTeX tables, so

```bash
python3 scripts/zcash_pir_to_latex.py --figures-from-tables
```

redraws them without re-running a single benchmark. `--skip-figures` writes only
the tables; `--png` also emits PNG for quick eyeballing.

Heights with no measurements are dropped rather than plotted as zero, so a
partial sweep renders honestly and fills in as more heights are run. The
comparison figure keeps a height as soon as *either* system has a value; the
breakdown needs a complete set of stage measurements.

## What is excluded from the timings, and why

- **Tier 0 search is excluded from the steady-state latency total.** The
  payload is downloaded once and cached, so a returning client never pays it
  again. It is reported separately and counted in `Cold Start (MB)`.
- **The `row_local_update` figure (545 µs at depth 19) is an aspirational floor, not this
  design's floor**, and appears as a table footnote only, never as a bar. It
  presumes an incremental PIR hint update, which no implementation in this
  family provides and whose soundness under YPIR's negacyclic-`A` preprocessing
  is **unverified**; and a leaf layout stable under insertion, which the sorted
  punctured-range layout is not — inserting one nullifier shifts every
  downstream row, not the two the figure counts.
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
  occupancy collapse — leaf commitment falls from 317 ms to 10 ms, tree rebuild
  from 236 ms to 9.6 ms — while the YPIR precomputation is capacity-driven and
  does not move. At real occupancy the precomputation is essentially the entire
  insertion cost. Quoting one number without saying which would mislead.
- **The latency table is compute only; no byte crosses a wire.** Read it
  alongside the communication numbers, which run the other way. At depth 19
  Zcash finishes its online path in roughly a quarter of Pirsona's time but
  sends 1.7 MB per query against Pirsona's 0.72 MB, almost all of it the CDKS
  packing key that YPIR re-sends on every request because it keeps no client
  state. On a constrained uplink that gap closes, and Pirsona additionally pays
  a second sequential round trip that its total does not show. Neither figure
  alone settles which is faster in the field.
- **Zcash buys its fast online path with its slow offline one.** The server
  evaluation is quick because the SimplePIR hint is precomputed; that
  precomputation is the dominant term in the insertion table. The two results
  are the same trade seen from opposite ends and should be quoted together.
- **Pirsona's depth-19 parameters are our choice, not the authors'.** Neither
  `get_spiral_treepir_params` nor `get_cuckoo_params` covered height 19, which
  is Valar's evaluation point rather than one Pirsona's parameter search
  targeted. The Spiral preset continues the existing doubling progression
  (2 MB, against 4 MB at height 20) and the cuckoo table halves; both pass the
  repository's own `compatible_params` check, but they were not tuned.
- **The two systems prove different predicates.** Zcash proves *non-membership*
  of a nullifier; Pirsona proves *presence* of a credential. The retrieval
  mechanism is the comparable part, not the feature set.
- **This targets the shipped architecture, not the ZIP draft.**
  [zcash/zips#1198](https://github.com/zcash/zips/pull/1198) was closed unmerged
  and never assigned a ZIP number, and the deployed code diverged from it
  (depth 19 not 25, two tiers not three, one query not two, ring degree 4096 not
  2048). Cite the repository.
