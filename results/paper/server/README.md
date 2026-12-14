# Server benchmark results

The Criterion output and generated tables behind the PIR, database and Zcash numbers of the
paper. Each run keeps Criterion's `new/estimates.json` and `new/benchmark.json` per benchmark
(mean, median and confidence intervals in nanoseconds); the HTML reports and raw samples are
left out.

| Folder | Machine | Benchmark | Used for |
|---|---|---|---|
| `c8i-96x-2026-12-11/` | AWS c8i.96xlarge, 384 vCPU, 744 GB, Intel Xeon 6975P-C, Linux 7.0 (Ubuntu), rustc 1.99.1, 2026-12-11, commit 6aedddf (`machine-info.json`) | `make server REMOTE=... SKIP=database,zcash,e2e`: `full_protocol` at heights 20 to 28 with mimalloc, the allocator of the PIR service (`server-run.log`, `criterion/`) | **The PIR times of the latency figures and the latency breakdown table; server time and cost per request** (`make paper-data` reads `criterion/` directly; `tables/latency.tex` is this run's) |
| `c8i-96x-2026-12-14/` | AWS c8i.96xlarge, 384 vCPU, 744 GB, Intel Xeon 6975P-C, Linux 7.0 (Ubuntu), rustc 1.99.1, 2026-12-14, commit 3d36900 (`machine-info.json`) | `make server REMOTE=... SKIP=pir,database,e2e`: `zcash-pir`'s benchmarks at heights 19 to 26 (`server-run.log`; `zcash-criterion/` has the estimates of its `insertion` bench), then `database` with the insertion and removal heights empty: rescaling at 20, 22 and 24, then at 26 and 28, 20 timed runs each (`rescaling-run.log`, `criterion/`) | **Rescaling in the maintenance table; the Zcash bars of the Zcash insertion figure** (`tables/zcash_pir_insertion.tex` is this run's) |
| `c8i-96x-2026-12-10b/` | AWS c8i.96xlarge, 384 vCPU, 744 GB, Intel Xeon 6975P-C, Linux 7.0 (Ubuntu), rustc 1.99.1, night of 2026-12-10, commit 49cb8b9 (`machine-info.json`) | `make server REMOTE=... SKIP=database,zcash`: `full_protocol` at heights 20 to 28 (`server-run.log`, with the laptop's end-to-end series against the server), then `database` with the rescaling heights empty, insertion into a full database with one free leaf and removal at 19 to 28 (`database-run.log`); `criterion/` has the estimates of both | **Insertion and removal in the maintenance table; our bars of the Zcash figure** |
| `c8i-96x-2026-12-10/` (superseded by the runs above) | AWS c8i.96xlarge, 384 vCPU, 744 GB, Intel Xeon 6975P-C, Linux 7.0 (Ubuntu), rustc 1.99.1, 2026-12-10, commit 2ef4c6b (`machine-info.json`) | `make server REMOTE=...`: `full_protocol` at heights 20 to 28 and `database` insertion and removal at 19 to 28. `server-run.log` is the whole run, with Criterion's estimates for `full_protocol` (its Criterion files were not fetched); `criterion/` has the `database` estimates | Nothing in the paper any more: its PIR times were replaced by the run of 2026-12-11 and its insertion and removal times by the one of the night of 2026-12-10 |
| `c8i-96x-full-protocol/` (superseded by the runs above) | AWS c8i.96xlarge, 384 vCPU, 743 GiB, Intel Xeon 6975P-C, Ubuntu 24.04, rustc 1.99.1, eu-central-1, 2026-12-09 | `full_protocol` (`scripts/run_all.sh --only pir`), heights 20 to 28, 20 timed runs per operation, `RUSTFLAGS="-C target-cpu=native"`, `--features parallel-query`; 14 minutes including the build | Nothing in the paper any more |
| `tables/` | | The LaTeX tables the scripts generated from the runs above | `network.tex` and `zcash_pir_insertion.tex` are inputs of `scripts/plots/gen_plot_data.py`; `latency.tex` and `mutations.tex` are kept for reference |

Notes on what these runs do and do not cover:

- **The Zcash figure compares on one machine, across two runs.** Zcash's rebuild is the
  c8i.96xlarge run of 2026-12-14; our insertion is the c8i.96xlarge run of the night of
  2026-12-10 (`c8i-96x-2026-12-10b/`), the same numbers as the maintenance table.
- **The stored insertion times are of insertion into a full database** with one free leaf
  (`c8i-96x-2026-12-10b/`). The earlier run of 2026-12-10 inserted into an empty one; the two
  agree within noise up to 2^24, and the full database is slower at 2^26 and 2^28 (5.2 against
  4.3 ms at 2^28).
- **Rescaling is the run of 2026-12-14 at every height**, 20 timed runs each. An earlier
  implementation took 2.8, 12 and 59 s at 2^20, 2^22 and 2^24; that run is no longer stored.
- **The allocator matters.** The PIR benchmark uses mimalloc since 6aedddf, as the PIR service
  does. Against glibc's malloc (`c8i-96x-2026-12-10b/`) it is 30 to 60% slower at 2^20 to 2^24
  and about 30% faster at 2^28, where glibc also varied from 2.4 to 3.2 s across boots; with
  mimalloc the benchmark and the service measure the same.
- **The peak resident memory** of `full_protocol` at height 28 was about 326 GB.
- **`tables/latency.tex` is no longer an input.** It is the table of the run of 2026-12-11, kept
  for reference. The PIR times are read from `c8i-96x-2026-12-11/criterion/` at full precision
  (server time per request: 3.0 s at 2^28; summing the table's two-figure cells gave 3.1 s).
- **`tables/network.tex`** holds message sizes, which do not depend on the machine:
  `cargo test find_server_network_costs -- --nocapture` prints them.

## Reproducing the tables from these files

`tables/latency.tex` is the table of the run of 2026-12-11: its PIR rows are a function of
`c8i-96x-2026-12-11/criterion/`, and this writes the same file again:

```bash
cp results/paper/server/tables/latency.tex results/paper/server/tables/network.tex scripts/
python3 scripts/full_protocol_to_latex.py --pir-only --cores 384 \
    --criterion-dir results/paper/server/c8i-96x-2026-12-11/criterion
diff scripts/latency.tex results/paper/server/tables/latency.tex    # no difference
```

With `c8i-96x-full-protocol/criterion` instead it writes the PIR rows of the run of 2026-12-09.

The plot data, with the numbers of the text, is a function of the Criterion estimates named in
the table above, `tables/` and the client results next to them in `results/paper/` (`make data`
reads only your own runs):

```bash
make paper-data    # remakes scripts/plots/data-paper/
```
