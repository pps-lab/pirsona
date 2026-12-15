# Evaluation plots

The evaluation bar plots are generated from the AWS benchmark results rather
than hand-drawn, so they stay in sync with the numbers in the result tables.

```
e2e/results/<device>/*.json            (the end-to-end runs, e2e/scripts/suite.js)
          |
          v  plots/gen_plot_data.py
plots/data/system-latency-link-*.csv, system-{latency,network}.csv
          |
          v  pgfplots
plots/figure-system-latency-link*.tex, table-{latency,network}.tex

e2e/results/<device>/*.json, network.tex   (the same phone series; the message sizes)
          |
          v  plots/gen_plot_data.py
plots/data/server-pir.csv              (server time and cost per request, in the text)

zcash-pir/scripts/zcash_pir_insertion.tex   (pirsona, produced by
          |                                  zcash-pir/scripts/zcash_pir_to_latex.py)
          v  plots/gen_plot_data.py --zcash-tables
plots/data/zcash-insertion.csv
          |
          v  pgfplots
plots/figure-zcash-insertion.tex

target/criterion/database*             (the database benchmark's estimates)
          |
          v  database_to_csv.py
plots/data/database-maintenance.csv
          |
          v  numbers_to_tex.py
plots/data/eval-numbers.tex            (the cells, as macros)
          |
          v
plots/table-db-maintenance.tex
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

`data-paper/` is the plot data as it went into the paper: `make paper-data` makes it from the
stored runs in `results/paper/`, and `make paper` copies it into the paper. `compare.py` builds every figure of `figures.tex` once from each folder
and puts the two next to each other, marking the figures whose data differs, so after a run of
your own you see your figures beside the paper's.

`make data` empties `data/` and fills it from your own runs only: the server tables in `scripts/`
and `zcash-pir/scripts/`, the database benchmark in `target/criterion/`, the device proving runs
and native Vega results in `results/`, and the end-to-end runs in `e2e/results/`. A file whose
inputs are not all there is not written, and `compare.pdf` shows its figure as not run. The
paper's runs are kept in `results/paper/` (same layout: `server/tables/`, the device files,
`e2e/`); point the scripts at them with their options (`--benchmarks`, `--device-results`,
`--vega-native`, `--e2e-results`, `--zcash-tables`, `--pirsona-insertion`, and
`database_to_csv.py --criterion-dir` and `--rescaling-dir`) to remake the paper's data.

`figures.tex` is a small standalone document that loads the same packages as the paper,
`plotstyle.tex` and every figure and table source in this folder. The sources are the ones the
paper `\input`s (paths are relative to `scripts/` here and to the paper's root there), so the
PDF shows what the paper shows; citations and references into the paper's text stay unresolved.

The server's time per request (`data/server-pir.csv`) is the sum of the two PIR evaluations of
the latency table (`data/system-latency.csv`: the PIR service's own timing, median over the
phone's end-to-end series), at full precision, so the text agrees with the table's two rows; the
response sizes next to it are the message sizes in `network.tex` (`--benchmarks`).

## Client-side proving

Proof *generation* is a client cost, so `sig_proof` and `acc_proof` come from
client-device runs rather than from the server table. Proof *verification* is
measured on the server, because the relying party verifies.

`--device-results` points at a result file of `e2e/scripts/proofs.js` (the `/bench/proofs` page)
or at a directory of them (default: the repository's `results/` directory, where
`*prove_results*.json` files are picked up automatically). A run's device is its `device` field,
else inferred from `userAgent`. Every device found is reported in the table.

The latency breakdown table (`data/system-latency.csv`) and the network table
(`data/system-network.csv`) are the phone's alone, from its series through the relay on the
constrained link (`e2e/results/<device>/h<H>-constrained-relay.json`), each value the median over
the series' verified runs; a height without a phone series shows --. The latency steps come from
the events the page records: the parameter generation (`pir_keygen`), per PIR round the query
generation (the round on the phone less its request), the server's evaluation (the request's
Server-Timing `answer`) and the extraction (`pir_decode`), the two proofs, the verification (the
proof request's Server-Timing `verify`), and the total from tap to verified. The messages are the
requests' bytes as sent and received through the relay; the Oblivious HTTP row is what the relay
adds to one authentication over all its requests (the phone's direct and relayed series at 2^28).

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

`vega/` is the pps-lab/vega-passkeys submodule.
The recorded device runs prove the **split**
pair, a signature proof and an accumulator proof linked by a blinded commitment,
mirroring the Noir circuits. A run with `"prover": "vega"` is keyed `<device>-vega` (e.g. `m5-vega`),
gets its own block in the ZK table and never feeds the latency figure. Browser runs
on a Mac aren't recognised from the user agent, so the result file carries
`"device": "m5"` explicitly (`results/paper/m5_vega_prove_results.json`, 8 threads).

Per device, the block shows `Sig. proof` and `Accum. proof` (from
`signatureProofMs` / `accumulatorProofMs`). Verification and proof size are shared rows. Verification is the time the server measured for
both proofs in the phone's end-to-end series (the proof request's Server-Timing `verify`, the
median over the series; the latency table's row), -- at a height without a phone series. The
proof size comes from the native Rust benchmark:

```sh
(cd vega/core && cargo run --release --example bench_split -- 10 > ../../results/native_vega_results.json)
```

The size is that of the split pair: both proofs' bytes.

iPhone Vega numbers are runs in Safari (4 threads, split pair),
in `results/paper/iphone17pro-safari_vega_prove_results.json` (the proving series of `make phone`);
its device name, `iphone17pro-safari`, is the paper's iPhone (`PAPER_DEVICE_NAMES`).

## Two proof systems

The paper reports Vega in the evaluation and the Noir circuits in the appendix of its full version. One call of
`gen_plot_data.py` writes both: `data/zk-table.tex` and `data/zk-results.csv` for Vega,
`data/zk-table-noir.tex` for Noir (its verification time and proof size as the browser run
measured them).

## The ZK table

`table-zk.tex` is split in two on purpose: `gen_plot_data.py` writes only the
tabular *body* to `data/zk-table.tex`, while the `table` environment, column
spec, caption and label stay hand-written in `table-zk.tex`. Regenerating the
data never clobbers caption edits.

The table shows **only measured values** — a height with no recorded device run
leaves its client-side cells blank instead of borrowing a neighbour's numbers, so
it is obvious what still needs running.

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
| `data/e2e-numbers.tex` | Macros for the end-to-end numbers used in the text, including the unshaped runs |
| `table-zk-noir.tex` | `\label{tab:zk:noir}`: the Noir proofs, for the appendix of the full version; body in `data/zk-table-noir.tex` |
| `table-db-maintenance.tex` | `\label{fig:db-maintenence-benchmarks}`: insertion and removal of one credential, and rescaling, per tree height; cells are the macros of `data/eval-numbers.tex`, from `data/database-maintenance.csv` |
| `data/database-maintenance.csv` | Insertion, removal and rescaling per tree height |
| `figure-zcash-insertion.tex` | The Zcash comparison; data in `data/zcash-insertion.csv` |
| `data/system-latency.csv` | Per-step authentication latency on the phone, seconds |
| `data/system-network.csv` | Per-message communication on the phone, megabytes |
| `data/server-pir.csv` | The PIR evaluation times of the latency table and the PIR responses, for the cost per request |
| `plotstyle.tex` | Shared colors, axis style, helper macros (`\input` from `paper.tex`) |
| `figure-system-latency-link-phone.tex` | `\label{fig:system:latency:link}`: on the constrained link through Oblivious HTTP, measured end to end on a phone; data in `data/system-latency-link-phone.csv` |
| `figure-system-latency-link-laptop.tex` | `\label{fig:system:latency:link:laptop}` (appendix): the same figure with the laptop as the client, measured end to end from its headless Chrome against the server (`make server REMOTE=...`); data in `data/system-latency-link-laptop.csv` |
| `figure-system-latency-link.tex` | the body both input, after setting `\linklatencydata`, `\linklatencycaption` and `\linklatencylabel`; not a figure of its own |
| `figure-system-network.tex` | `\label{fig:system:network}` |
| `table-network.tex` | `\label{fig:network-costs}`; body `data/network-table.tex`: the phone's messages (`system-network.csv`) and the bytes the Oblivious HTTP relay adds to one authentication over all its requests (relay minus direct, the phone's at 2^28), -- without the phone's series |
| `data/zk-results.csv` | Per-height zero-knowledge costs |
| `data/zk-table.tex` | **Generated** tabular body for the ZK table |
| `table-zk.tex` | `\label{tab:zk}`; hand-written environment and caption |
| `table-latency.tex` | `\label{fig:latency-benchmarks}`: the latency breakdown of the appendix; body `data/latency-table.tex`, the rows of `data/system-latency.csv` in milliseconds, measured on the phone |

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

A number whose data is missing (a step that was not run) is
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

with the evaluation times of the latency table (`data/server-pir.csv`, `\evalServerSeconds...`) and the price of
the benchmark's instance (`--price-per-hour`, default 18 USD for a c8i.96xlarge; `\evalCostCents...`).
This is an upper bound: one request at a time, no sharing of idle cores, on-demand pricing. Proof
verification (about 40 ms on one core) would add less than 0.001 cent and is left out. Traffic is
billed for what leaves the server, the two PIR responses (`data/server-pir.csv`), at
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

The link figure's y axis breaks between 14 s and the CAPTCHA line at `\captchatime`.

`data/system-latency-link-phone.csv`, the paper's, holds the phone's series alone:
`gen_plot_data.py` looks for series with the split proof on the constrained link through the
relay, `e2e/results/<device>/h<H>-constrained-relay.json`, on the devices other than the laptop
(`--e2e-device` first), and takes their segments from `e2e_to_csv.py`. A height without a series
has `missing` = 1 and no bar.

Column meanings match the row labels of the source tables. The `total` column is
recomputed from the components (for latency, `pubparams + kpir + max(treepir, sig_proof) +
acc_proof + verify`; on the link, `pubparams + upload + kpir + net_kpir + max(treepir +
net_treepir, sig_proof) + acc_proof + net_proof + verify`, with `compute_total` the same
without the transfers) so that the bar height always equals the sum of the drawn segments.
