# Evaluation plots

The evaluation bar plots are generated from the AWS benchmark results rather
than hand-drawn, so they stay in sync with the numbers in the result tables.

```
AWS Benchmarks/{latency,network}.tex   (pirsona, produced by
          |                             scripts/full_protocol_to_latex.py)
          v  plots/gen_plot_data.py
plots/data/system-{latency,network}.csv
          |
          v  pgfplots
plots/figure-system-{latency,network}.tex

zcash-pir/scripts/zcash_pir_insertion.tex   (pirsona, produced by
          |                                  zcash-pir/scripts/zcash_pir_to_latex.py)
          v  plots/gen_plot_data.py --zcash-tables
plots/data/zcash-insertion.csv
          |
          v  pgfplots
plots/figure-zcash-insertion.tex
```

## The Zcash baseline

`zcash-pir` is a separate crate in the pirsona repository that benchmarks
the architecture of `valargroup/vote-nullifier-pir`. Its tables are generated
output and are not checked in there, so `gen_plot_data.py` skips that figure
rather than failing when they are absent — `plots/data/zcash-insertion.csv` is
committed, so the paper still builds from a fresh checkout.

Only heights where *both* systems have a measurement are emitted. The sweep is
expected to be filled in over several benchmark runs, so a partial run produces
a shorter figure rather than one with holes in it.

Its bars are on a log axis, because the two systems differ by more than three
orders of magnitude. Bars run from one decade below the smallest measurement,
since zero does not exist in log space, which means bar *lengths* are not
proportional to the values — each bar is labelled, and the caption says the
scale is logarithmic.

## Regenerating

From the root of this repository:

```sh
make data       # scripts/plots/data/ from your own runs only
make compare    # scripts/plots/build/compare.pdf: each figure from data-paper/ next to data/
```

`data-paper/` is the plot data as it went into the paper (`make paper` refreshes it when it
copies `data/` there). `compare.py` builds every figure of `figures.tex` once from each folder
and puts the two next to each other, marking the figures whose data differs, so after a run of
your own you see your figures beside the paper's.

`make data` empties `data/` and fills it from your own runs only: the server tables in `scripts/`
and `zcash-pir/scripts/`, the database benchmark in `target/criterion/`, the device proving runs
and native Vega results in `results/`, and the end-to-end runs in `e2e/results/`. A file whose
inputs are not all there is not written, and `compare.pdf` shows its figure as not run. The
paper's runs are kept in `results/paper/` (same layout: `server/tables/`, the device files,
`e2e/`); point the scripts at them with their options (`--benchmarks`, `--device-results`,
`--vega-native`, `--e2e-results`, `--zcash-tables`, and `database_to_csv.py --insertion-dir`
and `--maintenance-dir`) to remake the paper's data. A laptop run without a server run
starts from a copy of the paper's tables; `scripts/.paper-pir-rows` then marks the PIR rows as
the paper's, and only the proof tables are made from them.

`figures.tex` is a small standalone document that loads the same packages as the paper,
`plotstyle.tex` and every figure and table source in this folder. The sources are the ones the
paper `\input`s (paths are relative to `scripts/` here and to the paper's root there), so the
PDF shows what the paper shows; citations and references into the paper's text stay unresolved.

`gen_plot_data.py` parses the generated LaTeX tables (not the raw Criterion
JSON) so that the figures and the breakdown tables in the paper always report
identical numbers. It fails loudly if a table still has unmeasured columns.

## Client-side proving

Proof *generation* is a client cost, so `sig_proof` and `acc_proof` come from
client-device runs rather than from the server table. Proof *verification* stays
with the server numbers, because the relying party verifies.

`--device-results` points at a result file or at a directory of them (default:
the repository's `results/` directory, where `*prove_results*.json|txt` files are picked up
automatically). Two producers are supported and auto-detected:

| Producer | Height field | Device |
| --- | --- | --- |
| `benchmarks/zk-proof.mjs` (node) | `configuration.merklePathLength` | from the `device` field the run script adds |
| `e2e/scripts/proofs.js` (the `/bench/proofs` page; the paper's recordings came from its predecessor) | `merklePathLength` (top level) | the `device` field, else inferred from `userAgent` |

Every device found is reported in the table. The latency *figure* needs a single
client, chosen with `--plot-device` (default `m5-vega`, the laptop), and the figure on the
constrained link another, chosen with `--link-device` (default `iphone-vega`, the iPhone 17
Pro in Safari); the `prover` column of each records
where each row's proving numbers came from:

| Value | Meaning |
| --- | --- |
| `device` | A run for the plot device exists at this tree height |
| `device-est` | Reused from the nearest measured height (`--device-fallback nearest`, the default) |
| `server` | No device run at all, or `--device-fallback server` |

Add a device by giving its runs a `device` field (node) or a recognisable
`userAgent` (browser), and a display name in `DEVICE_LABELS`.

## Thermal throttling

Client proving is long enough to heat a device up, and a hot device is slower.
That turns the mean into a function of how long the machine has been working
rather than of the workload — and if runs are done in monotonic height order it
shows up as a fake trend with tree height.

The generator therefore compares the first quarter of each run's signature-proof
samples against the last quarter and warns when the run slows by more than 10%.
Two things keep it honest at collection time: visit heights in a shuffled order
so drift cannot correlate with `h`, and idle between runs. The node sweep used
for the `m5` numbers does both.

The generator warns for every height it had to estimate, and for any run
recorded with `stayedVisible: false` — a backgrounded tab is throttled, so those
timings are pessimistic.

A result file may hold a single JSON object, a JSON array of them, or several
objects separated by commas with a trailing comma left on the end — whichever
shape you get from appending runs. Each run is keyed by its own
`merklePathLength`, so heights can be filled in one at a time.

## Vega

`vega/` is the pps-lab/vega-passkeys submodule, the same prover verena.se runs.
The recorded device runs prove the **split**
pair, a signature proof and an accumulator proof linked by a blinded commitment,
mirroring the Noir circuits. A run with `"prover": "vega"` is keyed `<device>-vega` (e.g. `m5-vega`),
gets its own block in the ZK table and never feeds the latency figure. Browser runs
on a Mac aren't recognised from the user agent, so the result file carries
`"device": "m5"` explicitly (`results/paper/m5_vega_prove_results.json`, 8 threads).

Per device, the block shows `Sig. proof` and `Accum. proof` (from
`signatureProofMs` / `accumulatorProofMs`) and `Combined proof` (from `proofMs`),
leaving out any row with no data. Verification and proof size are shared rows, taken
from the **native** Rust benchmark, because the relying party verifies natively:

```sh
(cd vega/core && cargo run --release --example bench_split -- 10 > ../../results/native_vega_results.json)
```

They report the split pair: the sum of the signature and accumulator verification
medians (a ~20 ms native verify is sensitive to single outliers), and both proofs'
bytes.

iPhone Vega numbers are runs in Safari (4 threads, split pair),
in `results/paper/iphone17pro-safari_vega_prove_results.json` (the proving series of `make phone`,
2026-12-10); its device name, `iphone17pro-safari`, is the paper's iPhone (`PAPER_DEVICE_NAMES`). Combined-only runs (e.g. from the proof-of-person iOS app) can
be added the same way with `proofMs`, and fill `Combined proof`.

## Two proof systems

The paper reports Vega in the evaluation and the Noir circuits in the appendix. One call of
`gen_plot_data.py` (with the default `--prover vega`) writes both: `data/zk-table.tex` and
`data/zk-results.csv` for Vega, `data/zk-table-noir.tex` and `data/zk-results-noir.csv` for
Noir. The latency figure and the proof size in `data/system-network.csv` use the proof system
named by `--prover`.

## The ZK table

`table-zk.tex` is split in two on purpose: `gen_plot_data.py` writes only the
tabular *body* to `data/zk-table.tex`, while the `table` environment, column
spec, caption and label stay hand-written in `table-zk.tex`. Regenerating the
data never clobbers caption edits.

Unlike the latency figure, the table shows **only measured values** — a height
with no recorded device run leaves its client-side cells blank instead of
borrowing a neighbour's numbers, so it is obvious what still needs running. The
figure uses the `device-est` fallback so its bars stay comparable; the two agree
once every height has been measured.

The CSVs are committed, so the paper builds without the benchmark repository
present.

## Files

| File | Purpose |
| --- | --- |
| `gen_plot_data.py` | Benchmark tables and client results → CSV and table bodies |
| `../database_to_csv.py` | Criterion output of the `database` benchmark → `data/database-maintenance.csv` |
| `../e2e_to_csv.py` | End-to-end results → `data/e2e-*.csv`, `data/e2e-numbers.tex` |
| `../numbers_to_tex.py` | The plot data in `data/` → `data/eval-numbers.tex`: one macro per number the text reports, and the cost per request |
| `figures.tex` | Preamble and figure list that `compare.py` builds each figure from; also a standalone document with every figure and table, given a complete `data/` |
| `figure-e2e-constrained.tex` | `\label{fig:e2e:constrained}`: presence check on a 10 Mbit/s, 100 ms link, direct and through the Oblivious HTTP relay |
| `data/e2e-constrained.csv` | Its data, in seconds |
| `figure-e2e-interaction.tex` | `\label{fig:e2e:interaction}`: timeline at 2^28 on the link through Oblivious HTTP, the parameter generation and upload overlapping a `\interactiontime` s interaction; data in `data/system-latency-link.csv` |
| `data/e2e-numbers.tex` | Macros for the end-to-end numbers used in the text, including the unshaped runs |
| `table-zk-noir.tex` | `\label{tab:zk:noir}`: the Noir proofs, for the appendix; body in `data/zk-table-noir.tex`, values in `data/zk-results-noir.csv` |
| `data/database-maintenance.csv` | Insertion, removal and rescaling per tree height |
| `figure-zcash-insertion.tex` | The Zcash comparison; data in `data/zcash-insertion.csv` |
| `data/system-latency.csv` | Per-phase authentication latency, seconds |
| `data/system-network.csv` | Per-message communication cost, megabytes |
| `plotstyle.tex` | Shared colors, axis style, helper macros (`\input` from `paper.tex`) |
| `figure-system-latency.tex` | `\label{fig:system:latency}`: computation only, laptop proofs |
| `figure-system-latency-link-phone.tex` | `\label{fig:system:latency:link}`: on the constrained link through Oblivious HTTP, measured end to end on a phone; data in `data/system-latency-link-phone.csv` |
| `figure-system-latency-link-laptop.tex`, `-server.tex` | the same figure from the other sources (`data/system-latency-link-laptop.csv`, `-server.csv`): only the laptop's end-to-end series; every height composed from the server's PIR tables, the device's proving times and the link model |
| `figure-system-latency-link.tex` | the body the three input, after setting `\linklatencydata`, `\linklatencycaption` and `\linklatencylabel`; not a figure of its own |
| `figure-system-network.tex` | `\label{fig:system:network}` |
| `table-network.tex` | `\label{fig:network-costs}`; body `data/network-table.tex`: the messages of `system-network.csv` and the bytes the Oblivious HTTP relay adds to them (relay minus direct, laptop at 2^20; a constant per request), left out without an end-to-end run |
| `data/zk-results.csv` | Per-height zero-knowledge costs |
| `data/zk-table.tex` | **Generated** tabular body for the ZK table |
| `table-zk.tex` | `\label{tab:zk}`; hand-written environment and caption |
| `table-latency.tex` | `\label{fig:latency-benchmarks}`: the latency breakdown of the appendix; body `data/latency-table.tex`, the rows of `data/system-latency.csv` in milliseconds |

## Numbers in the text

The text of the evaluation (and the abstract, introduction and conclusion) takes its numbers from
`data/eval-numbers.tex`, which the paper `\input`s: one macro per number, named `\eval<What><Height>`
with the tree height spelled out (`\evalLinkTotalTwentyEight` is the latency on the link at 2^28).
The latency on the link (`\evalLink...`) comes only from the end-to-end series measured on a phone
(`data/system-latency-link-phone.csv`, `make phone`): a height without one has no number.
`numbers_to_tex.py` computes them from the CSV files in the same folder, the data of the figures
and tables, so the text and the figures agree by construction; it runs last in `make data`. Each
line of the file ends in a comment with the unit, what the number is, and the file and columns it
comes from. Maxima that the text states as bounds ("below", "under", "at most") are rounded up.

A number whose data is missing (a step that was not run; rescaling at 2^26 and 2^28) is
`\evalmissing`, a red ??, so the paper builds with any subset of the runs. `\evalq{<number>}{<unit>}`,
`\evalnumq{<number>}` and `\evalrange{<from>}{<to>}{<unit>}` are `\SI`, `\num` and `\SIrange`
that accept a missing number; the file defines them.

`compare.pdf` ends with a table of every macro (these and the ones of `e2e-numbers.tex`): what it
is, the paper's value from `data-paper/`, and yours from `data/`, marked where they differ.
`data-paper/` itself is a function of the paper's runs: `make paper-data` remakes it from
`results/paper/`.

### Cost per request

The server answers the two PIR requests of a presence check one after the other, each on all
cores. The estimate bills the whole machine for that time at the on-demand price:

    cost = (KPIR evaluation + TreePIR evaluation) x price per hour / 3600

with the evaluation times of `data/system-latency.csv` (`\evalServerSeconds...`) and the price of
the benchmark's instance (`--price-per-hour`, default 18 USD for a c8i.96xlarge; `\evalCostCents...`).
This is an upper bound: one request at a time, no sharing of idle cores, on-demand pricing. Proof
verification (about 40 ms on one core) would add less than 0.001 cent and is left out. Traffic is
billed for what leaves the server, the two PIR responses of `data/system-network.csv`, at
`--egress-per-gb` (default 0.09 USD; `\evalCostEgressCents...`); uploads are free.
`\evalCostTotalCents...` is the sum.

## Literature baselines

The latency figure also shows two numbers that are *not* ours, both means
reported by Whalen et al., [Let The Right One In: Attestation as a Usable
CAPTCHA Alternative](https://www.usenix.org/conference/soups2022/presentation/whalen)
(SOUPS 2022, `cloudflare_soups`):

| Macro | Value | Source |
| --- | --- | --- |
| `\interactiontime` | 10.6 s | Mean CAP challenge completion time, button click to completed validation (§5.2.1) |
| `\captchatime` | 24.5 s | Mean hCaptcha solving time over 8262 logged interactions (§5.2.1) |

Both are defined in `plotstyle.tex` and used by the figure *and* the evaluation
prose, so the plot and the text can never disagree. Whalen et al.'s smaller
pilot study reports 13.5 s / 25.0 s for the same pair; we use the deployment
numbers.

## Notes

`figure-system-latency.tex` draws its bars by hand instead of using
`ybar stacked`, because the Merkle-path PIR and the signature proof run
concurrently and are shown as two half-width bars sharing one slot. pgfplots
replays the axis body after computing the axis limits, so each rectangle is
`\edef`-ed with its coordinates already expanded to numbers; using the loop
macros directly would draw every bar with the last row's values.

`figure-system-latency-link-server.tex` (`data/system-latency-link-server.csv`) adds the transfers on a constrained link (10 Mbit/s each way, 100 ms
round trip, `--link-mbit`, `--link-rtt-ms`) through the Oblivious HTTP relay: each request
costs its bytes (from `network.tex`, the proof's from the Vega runs, plus the relay's byte
overhead measured by a pair of direct and relayed series, a phone's at 2^28 first, else the laptop's at 2^20) over the link plus one round trip. The
parameters (`upload`), the keyword-PIR request (`net_kpir`), the Merkle-path request
(`net_treepir`) and the proof (`net_proof`) are separate columns.
The y axis breaks between 14 s and the CAPTCHA line at `\captchatime`.

`data/system-latency-link.csv` is that composition with the heights measured end to end
replaced (only `figure-e2e-interaction.tex` reads it; the `-phone` and `-laptop` files hold one
device's series alone): `gen_plot_data.py` looks for a
series with the split proof on the constrained link through the relay,
`e2e/results/<device>/h<H>-constrained-relay.json`, trying the devices of `--e2e-device` in order
(default `iphone17pro-safari,laptop-chrome`), and takes its segments from `e2e_to_csv.py`. Such a
row has `source` = `measured:<device>` and `measured` = 1, its `total` is the measured median
from tap to verified, and the figure marks its total with a *. Heights without a series keep
`source` = `model`; the script prints which is which.

Column meanings match the row labels of the source tables. The `total` column is
recomputed from the components (for latency, `pubparams + kpir + max(treepir, sig_proof) +
acc_proof + verify`; on the link, `pubparams + upload + kpir + net_kpir + max(treepir +
net_treepir, sig_proof) + acc_proof + net_proof + verify`, with `compute_total` the same
without the transfers) so that the bar height always equals the sum of the drawn segments.
