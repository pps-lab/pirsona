# Pirsona: Privacy-Preserving User Presence Verification for the Web

This artifact measures Pirsona in three ways:

- **The PIR protocol and the database**, in process on a server: the Rust implementation in [src](./src/), timed with Criterion (`cargo bench`), with no network in between.
- **The proofs**: the Vega prover, natively (`cargo run --example bench_split`) and, for the client devices in the paper, in a browser on the device.
- **A presence check end to end**, on one machine: a Node.js app server (sessions, proof verification, the credential tree, the Oblivious HTTP gateway), a PIR service in Rust ([e2e/pir](./e2e/pir/), an HTTP service around the implementation in `src`; the browser runs the same code's client as WebAssembly), a local Oblivious HTTP relay and a proxy that shapes the link. Headless Chrome opens the benchmark page, which runs complete presence checks with a software passkey and records the time and bytes of every stage and request.

Scripts turn the results into the paper's tables and figures and check them against the numbers the paper states.

## Artifact Contents

PIR and database design:
- [src](./src/) Source code for our implementation of the PIR and database management of Pirsona: the client, and the database with insertion, removal and rescaling. Contains a [re-implementation of TreePIR](./src/tree_pir.rs). The end-to-end system ([e2e/pir](./e2e/pir/)) uses this same crate.
- [benches](./benches/) Benchmarks for the full protocol (PIR rounds), insertions, removals, and rescaling.

Zero-Knowledge Proofs:

- [vega](./vega/): The Vega circuit and prover (a git submodule), which the end-to-end system uses: a signature proof and an accumulator proof, or both in one proof
- [circuits](./circuits/): Noir circuit for the ECDSA signature
- [accumulator-circuit](./accumulator-circuit/): Noir circuit for the Merkle path
- [benchmarks](./benchmarks/): Benchmark for the two Noir proofs
- [browser-prover](./browser-prover/): Page that runs the Noir and Vega provers in a browser. The client-device proving times in [results](./results/) were recorded with it; no benchmark tier runs it


Comparison to ZCash:
- [zcash-pir](./zcash-pir/) contains source code and benchmarking scripts for ZCash's merkle proof retrieval.

End to end:
- [e2e](./e2e/) The complete system: app server, browser widget, PIR service and Oblivious HTTP gateway, with a benchmark page and a headless runner for the end-to-end, constrained-link and Oblivious HTTP measurements. See [e2e/README.md](./e2e/README.md).

Utilities: 
- [scripts](./scripts/) contains methods for extracting data from the various other components of this repository and turning them into the tables and figures we use in our paper, [run_all.sh](./scripts/run_all.sh), which runs every benchmark below in order, and [check_claims.py](./scripts/check_claims.py), which checks the results against the paper
- [results](./results/) Recorded results that the tables are built from: the server runs ([results/server](./results/server/README.md)), client-device proving times (Apple M5 Pro, iPhone 17 Pro), native Vega timings and the end-to-end runs
- [CLAIMS.md](./CLAIMS.md) Every number the paper states, where it comes from and how to check it

## Evaluating the artifact

### Try it yourself locally

```bash
make local
```

builds the system (the first time, a few minutes) and starts it on this machine with 2^20 credentials (`HEIGHT=22` for more). Open `http://localhost:3400/bench/e2e` and run presence checks with the software key, or register your own passkey or security key on the page and confirm each check yourself ([e2e/README.md](./e2e/README.md#with-your-own-passkey-or-security-key)). Nothing is recorded or checked. It needs Rust with the `wasm32-unknown-unknown` target, `wasm-pack` and Node 22 or later ([e2e/README.md](./e2e/README.md#build)).

### Benchmarking

The tiers below go from a quick check on a laptop to the full reproduction on the paper's server, and the measurements on a phone. Each is one command. Quick, reduced, full and protocol evaluation end by checking the results against the numbers in the paper and building the figures.

| Tier | Command | Machine | Time | What it runs |
|---|---|---|---|---|
| Quick | `make quick` | Any laptop (no AVX512 needed) | about 5 minutes once built; the first build compiles the Rust and wasm code and takes longer | Builds everything, runs the tests, 2 presence checks per end-to-end configuration, the native Vega proofs; PIR and Zcash numbers come from the stored server runs |
| Reduced | `make reduced` | x86-64 with AVX512, 32 GB RAM (our estimate, scaled from the measured peak at height 28) | under an hour | The PIR protocol at tree heights 20 and 22, the native Vega proofs, the tests and the end-to-end series |
| Full | `make full` | AWS c8i.96xlarge (384 vCPU, 512 GB; about $18 per hour on demand) | about 1 to 2 hours (estimate) | The same, with the PIR protocol at heights 20 to 28 |
| Protocol evaluation | `make protocol` | x86-64 with AVX512; up to 512 GB for height 28 | several hours | Database maintenance (insertion, removal, rescaling) and the Zcash comparison. The other tiers leave them out and use the stored runs in `results/server/` |
| Phone | `make phone HOST=...` | A server the phone can reach, plus your phone; heights 26 and 28 need the c8i.96xlarge | about 1 hour, one button on the phone | The end-to-end series on the phone at heights 20 to 28 through the Oblivious HTTP relay, and 2^28 direct, on the 10 Mbit/s, 100 ms link: the data of the two end-to-end figures. See [Measuring on a phone](#measuring-on-a-phone) |

Every benchmark is timed 20 times (one run per criterion sample, after one untimed warm-up).

`make` targets call [scripts/run_all.sh](./scripts/run_all.sh); `scripts/run_all.sh --help` lists its parts and options (`--only`, `--skip`, `--heights`, `--threads`, `--dry-run`).

#### On a remote server

The reduced, full and protocol tiers need a server. The repository has to be on it: nothing is deployed from your machine.

1. **Start a server** and log in over SSH: for the full tier an AWS c8i.96xlarge with Ubuntu 24.04 and 100 GB of disk; any x86-64 machine with AVX512 for the reduced tier.
2. **Get the code** there, with its submodule: `git clone --recursive https://github.com/pps-lab/zk-passkeys.git && cd zk-passkeys`.
3. **Install the tools**: either Docker (`make docker` builds the image with the pinned toolchain), or the tools themselves as under [Setup](#setup).
4. **Run the tier** inside `tmux` or `screen`, so it survives a dropped connection: `make full`, or in the container `docker run --rm -v "$PWD":/artifact pirsona-artifact scripts/run_all.sh`. The claims check prints at the end.
5. **Fetch the results** to your own checkout to look at the figures: `rsync -a <server>:zk-passkeys/{results,e2e/results,scripts/plots/data,scripts/plots/build} .`, then `make compare`. Stop the server afterwards.

#### Measuring on a phone

The two end-to-end figures show a presence check on a phone (iPhone 17 Pro, Safari). To measure them on your phone, you run the system on a server and press one button on the phone; the phone then runs every series by itself.

1. **A server the phone can reach.** It needs a public IP address with ports 80 and 443 open to the internet (Caddy gets a Let's Encrypt certificate, which Safari needs for passkeys and WebCrypto), and SSH for you. For heights 26 and 28 it needs about 100 and 400 GB of memory: we used an AWS c8i.96xlarge (Ubuntu 24.04). A laptop with a public address is enough for `SERIES=--heights\ 20,22,24`.
2. **Install and build** on the server: the Rust toolchain (`rustup`; `rust-toolchain.toml` pins the version), Node.js 22 or later, [Caddy](https://caddyserver.com/docs/install), then this repository and `cd e2e && npm install && npm run build`.
3. **Start the suite**, with the server's public IP written with dashes (`sslip.io` resolves it, so no DNS is needed):
   ```bash
   make phone HOST=203-0-113-7.sslip.io
   ```
   and, in a second terminal, the HTTPS front:
   ```bash
   cd e2e && caddy run --config Caddyfile.local
   ```
4. **On the phone**, open `https://suite.203-0-113-7.sslip.io` in Safari and press **Start**. Keep Safari in front and the phone on power; set Auto-Lock to Never if the screen turns off. The page runs six series, 10 presence checks each, with 5 s between checks and 30 s between series against heat throttling. Before heights 26 and 28 the server needs a few minutes to start, and the page says so. The suite page lists each series and its median as it ends; the whole suite takes about an hour.
5. **Collect the results.** They are written on the server as each series ends, to `e2e/results/iphone17pro-safari/h<height>-constrained-<transport>.json`. A series only counts once all its 10 checks are done; after an interruption, add `SERIES=--skip-existing` to run only the missing series. Copy the folder to your checkout and run `make compare`: the figures from your phone appear next to the paper's.

`DEVICE=<name>` records a different phone under its own name. With `SERIES=--authenticator\ platform` the checks use the phone's own passkey: register it on the page first, and confirm every check with Face ID, so the times include your interaction. [e2e/README.md](./e2e/README.md#on-a-phone) has the other options.

#### What a run prints

1. **Preflight.** The machine and tool versions, with a warning for anything that differs from the pinned environment (no AVX512, less memory than the chosen heights need, another Noir version) and an error for a missing tool. The same information is written to `results/machine-info.json`.
2. **The benchmarks and tests**, part by part.
3. **The claims check.** One line per number the paper states: `PASS`, `FAIL` or `PENDING` (no data), then a summary such as `63 passed, 0 failed, 2 pending`. A run exits with a non-zero status if a claim fails.
4. **The figures**, in `scripts/plots/build/figures.pdf` (needs `latexmk`; skipped without it).

A run overwrites the result files that are checked in (`results/native_vega_results.json`, `e2e/results/laptop-chrome/*.json`, `scripts/plots/data/*`), so `git diff` shows how your numbers differ from ours.

#### Claims

[CLAIMS.md](./CLAIMS.md) lists every number the paper's evaluation states, with the place it is stated, the value in this repository and the part that produces it. [scripts/check_claims.py](./scripts/check_claims.py) checks them:

```bash
make claims                   # strict: the stored results round to the paper's numbers
make claims TOLERANCE=0.25    # after a re-run: timings within 25%
```

What to expect per tier:

- **Stored results, no run:** all claims pass strictly, except two rescaling cells (heights 26 and 28) whose measurements are not in the repository yet and are reported as pending.
- **Quick:** the PIR, database, Zcash and client-device claims are checked against the stored runs and pass. **Known difference:** the stored Vega results and the paper's proof table were measured with an earlier version of the Vega circuit (`vega` at `b480cdf`). The pinned version (`b6533a3`, the one the end-to-end system uses, which accepts a longer `clientDataJSON`) has a signature proof of 84.4 KB instead of 79.9 KB, so a fresh Vega run reports 158 KB for both proofs and fails the two claims that depend on the proof size (`P-size`, `N-total-22`). The end-to-end and Vega claims are checked against your machine with a tolerance of 25%. The request times on the constrained link are set by the link and reproduce on any machine. Vega verification (bound: 45 ms) and the Oblivious HTTP overhead depend on your CPU.
- **Reduced:** only the claims about heights 20 and 22 are checked. Message sizes and proof sizes are exact on any machine. Timings were measured on a c8i.96xlarge, where each request has all 384 cores; on a smaller machine expect the same ordering and scaling, not the same values, and expect timing claims to fail the 25% tolerance.
- **Full:** on a c8i.96xlarge all claims should pass with the default tolerance. Insertion and the Zcash comparison were measured on an m8i.24xlarge ([results/server](./results/server/README.md)), so those differ by the ratio of the two machines.

The proving times on the client devices (Apple M5 Pro, iPhone 17 Pro) were recorded in browsers with [browser-prover](./browser-prover/) and are in [results](./results/); the script does not re-measure them.

#### Figures and tables

```bash
make data       # regenerate scripts/plots/data/ from the results in the repository
make figures    # scripts/plots/build/figures.pdf
make compare    # scripts/plots/build/compare.pdf: each figure from the paper's data next to yours
```

After you add results of your own (a server run, end-to-end series on your phone), `make compare` shows every figure twice, side by side: on the left from `scripts/plots/data-paper/`, the plot data the paper's figures were made from, and on the right from `scripts/plots/data/` as regenerated from the results in your checkout. Each row says whether the figure's data differs.

##### Where the latency numbers come from

There are two ways the artifact gets a latency, and the figures do not yet all use the same one:

- **Measured end to end** (`e2e/`): the complete system, timed in a browser from the tap to the
  server's verdict. Every request's time, the server's own time (Server-Timing) and its bytes
  are recorded, so these runs contain all the stages. This is meant to be the main source.
- **Composed from component benchmarks**: the server's PIR timings (`results/server/tables`),
  the proving times measured on a device (M5 laptop, iPhone 17 Pro), the message sizes, and a
  model of the link (bytes ÷ bandwidth + round trip), added up stage by stage.

What each figure uses now:

| Figure | Built from now | Measured end to end? |
|---|---|---|
| Latency, computation only (`figure-system-latency.tex`) | component benchmarks | no |
| Latency on the 10 Mbit/s, 100 ms link through Oblivious HTTP, 2^20 to 2^28 (`figure-system-latency-link.tex`) | per height, the measured series `e2e/results/<device>/h<H>-constrained-relay.json` of the phone (`iphone17pro-safari`) or else the laptop (`laptop-chrome`); a height with neither is composed from the component benchmarks and the link model. The `source` column of `system-latency-link.csv` says which, and the figure marks measured bars with a *. | **2^20 yes** (laptop, Chrome); 2^22 to 2^28 not yet, composed |
| Direct against Oblivious HTTP on the constrained link (`figure-e2e-constrained.tex`) | `e2e/results/<device>/h<H>-constrained-{direct,relay}.json`, the phone if measured, else the laptop, at the largest height with both | yes, laptop, Chrome, 2^20 |
| End-to-end numbers in the text (`e2e-numbers.tex`) | `e2e/results/` | yes |

To measure the rest on a phone, run `make phone HOST=<this machine's public name>` on a machine
the phone can reach (2^26 and 2^28 need a large one, such as the c8i.96xlarge; see `e2e/README.md`,
"On a phone"), open `https://suite.<HOST>` on the phone and press Start: it records every series
the figures use, one after the other. Then `make data` (or `make compare`); each measured height
replaces its composed bar. The two differ: at 2^20 the composed bar is 7.5 s, the measured one 9.0 s. The end-to-end system
generates the PIR parameters in the browser (0.80 s against 0.23 s natively), verifies both
proof halves in the Node server (0.37 s against 0.04 s natively), and its PIR service runs on
the laptop rather than the benchmark server.

| Paper | Source | Data |
|---|---|---|
| End-to-end latency figure, computation only (laptop proofs) | `scripts/plots/figure-system-latency.tex` | `system-latency.csv` ← server run, M5 Vega runs |
| End-to-end latency figure on a 10 Mbit/s, 100 ms link through Oblivious HTTP (iPhone proofs) | `scripts/plots/figure-system-latency-link.tex` | `system-latency-link.csv` ← server run, iPhone Vega runs, message sizes, `e2e/results/constrained-*.json` (relay overhead); measured `e2e/results/iphone17pro-safari/h<H>-constrained-relay.json` replace the model at their heights |
| End to end on a constrained link, direct and Oblivious HTTP | `scripts/plots/figure-e2e-constrained.tex` | `e2e-constrained.csv` ← `e2e/results/constrained-*.json` |
| Timeline at 2^28 on the link through Oblivious HTTP, the parameter upload overlapping the user's interaction | `scripts/plots/figure-e2e-interaction.tex` | `system-latency-link.csv` |
| End-to-end numbers in the text, including the unshaped link | macros in `e2e-numbers.tex` | `e2e/results/*.json` |
| Proof overhead table (Vega) | `scripts/plots/table-zk.tex` | `zk-table.tex`, `zk-results.csv` |
| Proof overhead table (Noir, appendix) | `scripts/plots/table-zk-noir.tex` | `zk-table-noir.tex`, `zk-results-noir.csv` |
| Network costs table | values in `system-network.csv` | server tables, Vega proof size |
| Database maintenance table | values in `database-maintenance.csv` | server runs |
| Zcash insertion figure | `scripts/plots/figure-zcash-insertion.tex` | `zcash-insertion.csv` |

All data files are in `scripts/plots/data/`. [scripts/plots/README.md](./scripts/plots/README.md) describes how each is derived. `make paper PAPER=<path to the paper>` copies them into the paper's `plots/data/` (`FIGURES=--figures` also replaces the figure sources there).

#### Environment

The stored results were produced with the versions below; the repository pins what it can.

| Tool | Version | Pinned by |
|---|---|---|
| Rust | 1.99.1 (server runs: 1.98.0), with the `wasm32-unknown-unknown` target | `rust-toolchain.toml` |
| Node | 24 (22 or later works) | `.nvmrc` |
| wasm-pack | 0.15.0 | `Dockerfile` |
| Noir | 1.0.0-beta.5, with the sha256 fix under Setup | `Dockerfile` |
| Chrome | 158 (end-to-end runs) | recorded in each result file |
| Python | 3.9 or later; matplotlib only for the Zcash figures | `scripts/requirements.txt` |
| TeX | `latexmk`, pgfplots, siunitx (figures only) | `Dockerfile` |

A container with this toolchain:

```bash
make docker          # docker build -t pirsona-artifact .
make docker-quick    # the quick tier inside it, on this checkout
docker run --rm -it -v "$PWD":/artifact pirsona-artifact bash
```

Mount a clone that has not been built on the host, since `node_modules` and `target/` hold binaries for the platform that built them. The PIR benchmarks use the host's CPU and memory as they are. The first run compiles the three WebAssembly packages, which takes about 20 minutes. On Apple silicon, Docker Desktop presents performance and efficiency cores alike, and proofs run 2 to 4 times slower when their threads land on efficiency cores. `make docker-quick` therefore passes `--threads` with the number of performance cores; when you call `docker run` yourself, add `--threads $(sysctl -n hw.perflevel0.physicalcpu)` to the `run_all.sh` arguments. The preflight warns when this is missing.

## Building

### Hardware Requirements

The paper's PIR and database numbers were measured on a machine with AVX512, and 2^28 users need 512GB of RAM. The benchmarks also build and run without AVX512 (for example on Apple Silicon), with timings that are not comparable. The end-to-end and Vega parts run on a laptop.

### Setup

Our tests require Rust, Noir (version 1.0.0-beta.5, with a bugfix for sha256), and npm. From a fresh install of Amazon Linux on an EC2 instance, the steps are:

```bash
sudo yum install git -y
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
sudo yum install gcc
sudo yum install npm
curl -L https://raw.githubusercontent.com/noir-lang/noirup/main/install | bash
source ~/.bashrc
noirup -v 1.0.0-beta.5
source ~/.bashrc
```

Get the code with its `vega` submodule:
```bash
git clone --recursive https://github.com/pps-lab/zk-passkeys.git
cd zk-passkeys
```

To fix the Noir bug from this version, run
```bash
sed -i \
    's/let (msg_block) = build_msg_block/let msg_block = build_msg_block/' \
    "$HOME/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr"
```

### Running

To run every benchmark, regenerate the tables and figures and check the claims with one command, from the zk-passkeys directory run

```bash
./scripts/run_all.sh
```

It runs the parts below in order: the PIR benchmarks, the Zcash comparison, the native Vega proofs, the tests, the end-to-end measurements, the tables, the claims check and the figures. Useful variants:

```bash
./scripts/run_all.sh --heights "20 22" --threads 12   # smaller trees, for a machine with under 512GB of RAM
./scripts/run_all.sh --laptop                         # only the parts that need no AVX512 server
./scripts/run_all.sh --only e2e,tables                # chosen parts: pir zcash vega test e2e tables check figures
./scripts/run_all.sh --dry-run                        # print the commands without running them
```

The parts overwrite the result files that are checked in, so `git diff` shows how a run differs from ours. The rest of this section lists the same steps as individual commands.

To reproduce the PIR, ZK and Zcash figures from our paper by hand, run

```bash
(cd vega && sh scripts/fetch-vega-prover.sh)   # the Merkle tree hashes with Vega's Poseidon
export RUSTFLAGS="-C target-cpu=native"
cargo bench --package zk-passkeys --features parallel-query --bench full_protocol
cargo bench --package zk-passkeys --features parallel-query --bench database
(cd benchmarks; npm ci)
python3 ./scripts/full_protocol_to_latex.py --cores "$(nproc)"   # also runs the Noir proof benchmark

(cd zcash-pir; cargo bench --package zcash-pir)
python3 -m venv venv
source venv/bin/activate
pip install -r scripts/requirements.txt
python3 ./zcash-pir/scripts/zcash_pir_to_latex.py

(cd vega/core && cargo run --release --example bench_split -- 10 > ../../results/native_vega_results.json)
python3 ./scripts/plots/gen_plot_data.py
```

The appropriate figures and tables will appear in the [scripts](./scripts) folder. The `database` and `zcash-pir` lines take the longest (the database maintenance and the Zcash comparison, `make protocol`). The `bench_split` line measures the native Vega proofs (setup, proving and verification per tree height) and needs no AVX512. The client-device proving times in [results](./results/) were recorded with [browser-prover](./browser-prover/) on the devices themselves and are not re-measured by these commands; [scripts/plots/README.md](./scripts/plots/README.md) describes how they enter the tables.


If using a machine with under 512GB of RAM, you can reproduce the results for our smaller database sizes by using the following syntax instead of the first three lines above
```bash
export RUSTFLAGS="-C target-cpu=native"

RAYON_NUM_THREADS=12 PIR_BENCH_HEIGHTS="20 22" cargo bench --package zk-passkeys --features parallel-query --bench full_protocol
PIR_MUTATION_HEIGHTS="20 22" PIR_REMOVAL_HEIGHTS="20 22" PIR_RESCALING_HEIGHTS_SMALL="20 22" PIR_RESCALING_HEIGHTS_LARGE="26" cargo bench --package zk-passkeys --features parallel-query --bench database
```
Where "x y ..." indicates that those trials will be performed on databases of size 2^x, 2^y, ...

To run profiling with samply 
```bash
cargo samply --bench database
RAYON_NUM_THREADS=1 cargo samply --bench database
```

### End-to-end, constrained link and Oblivious HTTP

These run on a laptop and need no AVX512. [e2e/README.md](./e2e/README.md) has the build, the commands for each configuration, the link profiles and the result format; `python3 scripts/e2e_to_csv.py` turns the results into the plot data.
