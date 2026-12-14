# Server benchmark results

The Criterion output and generated tables behind the PIR, database and Zcash numbers of the
paper. Each run keeps Criterion's `new/estimates.json` and `new/benchmark.json` per benchmark
(mean, median and confidence intervals in nanoseconds); the HTML reports and raw samples are
left out.

All runs are on an AWS c8i.96xlarge (384 vCPU, 744 GB, Intel Xeon 6975P-C, Ubuntu, rustc 1.99.1);
each folder's `machine-info.json` has the details.

| Folder | Benchmark | Used for |
|---|---|---|
| `c8i-96x-2026-12-11/` | `make server REMOTE=... SKIP=database,zcash,e2e`: `full_protocol` at heights 20 to 28 (`server-run.log`, `criterion/`) | The PIR times of the latency figures and the latency breakdown table; server time and cost per request |
| `c8i-96x-2026-12-10b/` | `make server REMOTE=... SKIP=database,zcash`, then `database` with the rescaling heights empty: insertion into a full database with one free leaf and removal at 19 to 28 (`database-run.log`, `criterion/`) | Insertion and removal in the maintenance table; our bars of the Zcash figure |
| `c8i-96x-2026-12-14/` | `make server REMOTE=... SKIP=pir,database,e2e`: `zcash-pir`'s benchmarks at heights 19 to 26 (`server-run.log`, `zcash-criterion/`), then `database` with the insertion and removal heights empty: rescaling at 20 to 28, 20 timed runs each (`rescaling-run.log`, `criterion/`) | Rescaling in the maintenance table; the Zcash bars of the Zcash insertion figure |
| `tables/` | The LaTeX tables the scripts generated from these runs | `network.tex` and `zcash_pir_insertion.tex` are inputs of `scripts/plots/gen_plot_data.py`; `make server` writes its own tables into a copy of `latency.tex` and `network.tex` |

Notes:

- **The PIR times are read from `c8i-96x-2026-12-11/criterion/`** at full precision, not from
  `tables/latency.tex`.
- **`tables/network.tex`** holds message sizes, which do not depend on the machine:
  `cargo test find_server_network_costs -- --nocapture` prints them.
- **The peak resident memory** of `full_protocol` at height 28 was about 326 GB.

The plot data, with the numbers of the text, is a function of the Criterion estimates named in
the table above, `tables/` and the client results next to them in `results/paper/` (`make data`
reads only your own runs):

```bash
make paper-data    # remakes scripts/plots/data-paper/
```
