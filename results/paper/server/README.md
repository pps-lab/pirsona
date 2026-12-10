# Server benchmark results

The Criterion output and generated tables behind the PIR, database and Zcash numbers of the
paper. Each run keeps Criterion's `new/estimates.json` and `new/benchmark.json` per benchmark
(mean, median and confidence intervals in nanoseconds); the HTML reports and raw samples are
left out.

| Folder | Machine | Benchmark | Used for |
|---|---|---|---|
| `c8i-96x-full-protocol/` | AWS c8i.96xlarge, 384 vCPU, 743 GiB, Intel Xeon 6975P-C, Ubuntu 24.04, rustc 1.99.1, eu-central-1, 2026-12-09 | `full_protocol` (`scripts/run_all.sh --only pir`), heights 20 to 28, 20 timed runs per operation, `RUSTFLAGS="-C target-cpu=native"`, `--features parallel-query`; 14 minutes including the build | Latency figure; latency breakdown table |
| `c8i-96x-database/` | AWS c8i.96xlarge | `database`: removal at heights 20 to 28, rescaling at 20, 22 and 24 (and insertion, superseded by the run below) | Database maintenance table: removal and rescaling rows |
| `m8i-24x-zcash/` | AWS m8i.24xlarge, 96 vCPU, 384 GiB, Amazon Linux 2023, rustc 1.98.0, eu-central-1, 2026-08-25/26 | `zcash-pir`'s `insertion` bench (`zcash-criterion/`) and the root crate's `database` bench, insertion only (`pirsona-criterion/`), heights 19 to 28 | Zcash insertion figure; insertion row of the maintenance table; the abstract's insertion time |
| `tables/` | | The LaTeX tables the scripts generated from the runs above | Input of `scripts/plots/gen_plot_data.py` |

Notes on what these runs do and do not cover:

- **Both sides of the Zcash comparison were measured on the m8i.24xlarge**, so the insertion row
  of the maintenance table comes from that machine, not from the c8i.96xlarge.
- **Rescaling at heights 26 and 28 has no stored run.** The paper reports 390 s and 1800 s (five
  trials each); those cells of the maintenance table stay empty until a run provides them.
- **The peak resident memory** of `full_protocol` at height 28 was about 326 GB.
- **`tables/latency.tex` carries Noir proof times measured on the server** in its three
  zero-knowledge rows. The paper's latency figure replaces them with the client-device Vega
  runs in `results/` (see `scripts/plots/README.md`).
- **`tables/network.tex`** holds message sizes, which do not depend on the machine:
  `cargo test find_server_network_costs -- --nocapture` prints them.

## Reproducing the tables from these files

The latency table is a function of `c8i-96x-full-protocol/criterion`:

```bash
cp results/paper/server/tables/latency.tex results/paper/server/tables/network.tex scripts/
python3 scripts/full_protocol_to_latex.py --pir-only --cores 384 \
    --criterion-dir results/paper/server/c8i-96x-full-protocol/criterion
diff scripts/latency.tex results/paper/server/tables/latency.tex    # no difference
```

and the plot data is a function of `tables/` and the client results next to it in `results/paper/`
(`make data` reads only your own runs, so name these explicitly):

```bash
P=results/paper; O=/tmp/paper-data; mkdir -p $O
python3 scripts/plots/gen_plot_data.py --benchmarks $P/server/tables --zcash-tables $P/server/tables \
    --device-results $P --vega-native $P/native_vega_results.json --e2e-results $P/e2e --plot-device m5-vega --out $O
python3 scripts/database_to_csv.py --insertion-dir $P/server/m8i-24x-zcash/pirsona-criterion \
    --maintenance-dir $P/server/c8i-96x-database/criterion --out $O/database-maintenance.csv
python3 scripts/e2e_to_csv.py --e2e-results $P/e2e --out $O
```
