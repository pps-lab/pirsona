# Server benchmark results

The Criterion output and generated tables behind the PIR, database and Zcash numbers of the
paper. Each run keeps Criterion's `new/estimates.json` and `new/benchmark.json` per benchmark
(mean, median and confidence intervals in nanoseconds); the HTML reports and raw samples are
left out.

| Folder | Machine | Benchmark | Used for |
|---|---|---|---|
| `c8i-96x-2026-12-11/` | AWS c8i.96xlarge, 384 vCPU, 744 GB, Intel Xeon 6975P-C, Linux 7.0 (Ubuntu), rustc 1.99.1, 2026-12-11, commit 4137367 (`machine-info.json`) | `make server REMOTE=... SKIP=database,zcash,e2e`: `full_protocol` at heights 20 to 28 with mimalloc, the allocator of the PIR service (`server-run.log`, `criterion/`) | **Latency breakdown table, server time and cost per request** (`tables/latency.tex` is this run's) |
| `c8i-96x-2026-12-10b/` | AWS c8i.96xlarge, 384 vCPU, 744 GB, Intel Xeon 6975P-C, Linux 7.0 (Ubuntu), rustc 1.99.1, night of 2026-12-10, commit 235ccc6 (`machine-info.json`) | `make server REMOTE=... SKIP=database,zcash`: `full_protocol` at heights 20 to 28 (`server-run.log`, with the laptop's end-to-end series against the server), then `database` with the rescaling heights empty, insertion into a full database with one free leaf and removal at 19 to 28 (`database-run.log`); `criterion/` has the estimates of both | Insertion and removal rows of the maintenance table; our bars of the Zcash figure |
| `c8i-96x-2026-12-10/` (superseded by the run above) | AWS c8i.96xlarge, 384 vCPU, 744 GB, Intel Xeon 6975P-C, Linux 7.0 (Ubuntu), rustc 1.99.1, 2026-12-10, commit 8b52d76 (`machine-info.json`) | `make server REMOTE=...`: `full_protocol` at heights 20 to 28 and `database` insertion and removal at 19 to 28. `server-run.log` is the whole run, with Criterion's estimates for `full_protocol` (its Criterion files were not fetched); `criterion/` has the `database` estimates | **Latency figures, latency breakdown table, server time and cost per request** (`tables/latency.tex` is this run's); insertion and removal rows of the maintenance table; the insertion time of the introduction and conclusion |
| `c8i-96x-full-protocol/` (superseded by the run above) | AWS c8i.96xlarge, 384 vCPU, 743 GiB, Intel Xeon 6975P-C, Ubuntu 24.04, rustc 1.99.1, eu-central-1, 2026-12-09 | `full_protocol` (`scripts/run_all.sh --only pir`), heights 20 to 28, 20 timed runs per operation, `RUSTFLAGS="-C target-cpu=native"`, `--features parallel-query`; 14 minutes including the build | Latency figure; latency breakdown table |
| `c8i-96x-database/` | AWS c8i.96xlarge | `database`: removal at heights 20 to 28, rescaling at 20, 22 and 24 (and insertion) | Database maintenance table: rescaling row (insertion and removal are superseded by the run of 2026-12-10) |
| `m8i-24x-zcash/` | AWS m8i.24xlarge, 96 vCPU, 384 GiB, Amazon Linux 2023, rustc 1.98.0, eu-central-1, 2026-08-25/26 | `zcash-pir`'s `insertion` bench (`zcash-criterion/`) and the root crate's `database` bench, insertion only (`pirsona-criterion/`), heights 19 to 28 | Zcash insertion figure: the Zcash bars (`pirsona-criterion/` is superseded by the run of 2026-12-10) |
| `tables/` | | The LaTeX tables the scripts generated from the runs above | Input of `scripts/plots/gen_plot_data.py` |

Notes on what these runs do and do not cover:

- **The Zcash figure compares across two machines.** Zcash's rebuild was measured on the
  m8i.24xlarge (96 vCPU); our insertion is the c8i.96xlarge run of 2026-12-10 (384 vCPU), the same
  numbers as the maintenance table. A fresh run of step 2 measures both on one machine.
- **The stored insertion times are of insertion into a full database** with one free leaf
  (`c8i-96x-2026-12-10b/`). The earlier run of 2026-12-10 inserted into an empty one; the two
  agree within noise up to 2^24, and the full database is slower at 2^26 and 2^28 (5.2 against
  4.3 ms at 2^28).
- **Rescaling at heights 26 and 28 has no stored run.** The paper reports 390 s and 1800 s (five
  trials each); those cells of the maintenance table stay empty until a run provides them.
- **The allocator matters.** The PIR benchmark uses mimalloc since 4137367, as the PIR service
  does. Against glibc's malloc (`c8i-96x-2026-12-10b/`) it is 30 to 60% slower at 2^20 to 2^24
  and about 30% faster at 2^28, where glibc also varied from 2.4 to 3.2 s across boots; with
  mimalloc the benchmark and the service measure the same.
- **The peak resident memory** of `full_protocol` at height 28 was about 326 GB.
- **`tables/latency.tex` carries Noir proof times measured on the server** in its three
  zero-knowledge rows. The paper's latency figure replaces them with the client-device Vega
  runs in `results/` (see `scripts/plots/README.md`).
- **`tables/network.tex`** holds message sizes, which do not depend on the machine:
  `cargo test find_server_network_costs -- --nocapture` prints them.

## Reproducing the tables from these files

`tables/latency.tex` is the table the run of 2026-12-10 wrote on the server (its PIR rows; the
estimates are in `c8i-96x-2026-12-11/criterion/` and its `server-run.log`). The earlier table is a function of
`c8i-96x-full-protocol/criterion`:

```bash
cp results/paper/server/tables/latency.tex results/paper/server/tables/network.tex scripts/
python3 scripts/full_protocol_to_latex.py --pir-only --cores 384 \
    --criterion-dir results/paper/server/c8i-96x-full-protocol/criterion
git diff --stat scripts/latency.tex    # the PIR rows of the earlier run
```

and the plot data, with the numbers of the text, is a function of `tables/` and the client results
next to it in `results/paper/` (`make data` reads only your own runs):

```bash
make paper-data    # remakes scripts/plots/data-paper/
```
