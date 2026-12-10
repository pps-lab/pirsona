# Pirsona: Privacy-Preserving User Presence Verification for the Web

This is the artifact of the Pirsona paper. It contains the implementation, the benchmarks behind every table and figure of the evaluation, the results we recorded, and the scripts that turn results into figures.

It measures Pirsona in three ways:

- **The PIR protocol and the database**, in process on a server: the Rust crate in [src](./src/), timed with Criterion, with no network in between.
- **The proofs**: the Vega prover natively, and in the browser of the client device as part of a presence check.
- **A presence check end to end**: a Node.js app server (sessions, proof verification, the credential tree, the Oblivious HTTP gateway), the PIR service (an HTTP service around `src`; the browser runs the same crate's client as WebAssembly), an Oblivious HTTP relay and a proxy that shapes the link. A browser (headless Chrome on a laptop, or Safari on a phone) opens the benchmark page, which runs complete presence checks and records the time and bytes of every stage and request.

## Reproducing the results

There is one command per place where something runs. Each step stands alone: the tables and figures use our stored results for every part you do not run.

| Step | Where it runs | Command | Time | What it measures |
|---|---|---|---|---|
| [0. Try it](#0-try-it) | your laptop | `make local` | a few minutes to build | Nothing: the system on localhost, to click through |
| [1. Laptop](#1-laptop) | your laptop | `make laptop` | about 20 minutes once built | Tests, Vega proofs natively and in Chrome, presence checks end to end in headless Chrome (direct and Oblivious HTTP, unshaped and constrained link) |
| [2. Server](#2-server) | an x86-64 server with AVX512 (we used an AWS c8i.96xlarge) | `make server` | hours at all heights; under an hour at heights 20 and 22 | The PIR protocol per tree height, database maintenance (insertion, removal, rescaling), the Zcash comparison |
| [3. Phone](#3-phone) | a server with a public address (HTTPS), and your phone | `make phone HOST=...` | about 1 hour, one button on the phone | Presence checks end to end on the phone at 2^20 to 2^28 credentials: the data of the end-to-end figures |
| [Optional: Noir](#optional-the-noir-proofs) | your laptop | `make noir` | about 30 minutes | The Noir proofs of the appendix |

After any step, [look at the results](#looking-at-the-results) with `make compare`: every figure from the paper's data next to the same figure from your results.

> **Clone with the submodule.** `vega/` (the Vega prover) is a git submodule from `https://github.com/pps-lab/vega-passkeys`, and nothing builds without it. Use `git clone --recursive`, wherever you run a step:

```bash
git clone --recursive https://github.com/pps-lab/zk-passkeys.git
cd zk-passkeys
```

Already cloned without it (`vega/` is empty)? Run `git submodule update --init --recursive` in the repository. The steps also fetch it themselves when it is missing.

### 0. Try it

```bash
make local
```

builds the system (the first time) and starts it on this machine with 2^20 credentials (`HEIGHT=22` for more). Open `http://localhost:3400/bench/e2e` and run presence checks with the software key, or register your own passkey or security key on the page and confirm each check yourself ([e2e/README.md](./e2e/README.md#with-your-own-passkey-or-security-key)). Nothing is recorded.

Needs Rust (`rustup`; `rust-toolchain.toml` pins the version), `wasm-pack` and Node 22 or later; see [Tools](#tools), or use the [container](#container).

### 1. Laptop

```bash
make laptop            # RUNS=2 for a shorter run
```

Any laptop; no AVX512 needed. It runs, in order:

1. the native Vega proofs (setup, proving, verification per tree height) → `results/native_vega_results.json`;
2. the Vega proofs in headless Chrome, as on a client device, at tree heights 2^20 to 2^28 with 8 prover threads (the page `/bench/proofs`, run by `e2e/scripts/proofs.js`) → `results/laptop-chrome_vega_prove_results.json`. The figures then use these proving times in place of the paper's Apple M5 Pro recording;
3. the tests of the PIR crate and of the end-to-end system;
4. presence checks in headless Chrome at 2^20 credentials, 10 per configuration: direct and through the Oblivious HTTP relay, on an unshaped link and on the constrained one (10 Mbit/s, 100 ms) → `e2e/results/laptop-chrome/`;
5. the plot data, `figures.pdf` and `compare.pdf` (the last two need `latexmk`; skipped without it).

Besides the tools of step 0 it needs Chrome and Python 3.9 or later. Without them installed, `make docker-laptop` runs the same step in the [container](#container).

### 2. Server

The paper's PIR numbers were measured on an AWS c8i.96xlarge (384 vCPU, 768 GB of memory, Ubuntu 24.04). Tree height 28 peaks at about 330 GB; heights 20 and 22 fit a machine with 32 GB. Without AVX512 the benchmarks still run, but their timings are not comparable.

1. **Start the server** (for all heights a c8i.96xlarge with 100 GB of disk) and log in over SSH.
2. **Set it up**:
   ```bash
   git clone --recursive https://github.com/pps-lab/zk-passkeys.git && cd zk-passkeys
   scripts/setup-ubuntu.sh && source ~/.cargo/env
   ```
   The script installs the build tools, Rust, Node, `wasm-pack` and Caddy on Ubuntu 24.04. On another system install [the tools](#tools) yourself, or use the [container](#container).
3. **Run** inside `tmux`, so it survives a dropped connection:
   ```bash
   make server                          # all heights, 20 to 28
   make server HEIGHTS="20 22"          # a machine with 32 GB
   make server SKIP=database,zcash      # only the PIR protocol, the shortest part
   ```
   It runs the PIR protocol benchmark (`cargo bench --bench full_protocol`), the database maintenance benchmark (`--bench database`) and the Zcash comparison (`zcash-pir/`), each operation timed 20 times, and then regenerates the tables and plot data from this run.
4. **Look at the results.** The run leaves the Criterion output in `target/criterion/` and `zcash-pir/target/criterion/`, and the plot data made from it in `scripts/plots/data/`. Fetch the plot data into your own checkout and build the comparison there:
   ```bash
   rsync -a <server>:zk-passkeys/scripts/plots/data/ scripts/plots/data/
   python3 scripts/plots/compare.py      # not make compare, which regenerates the data from the stored runs
   ```
   (With `scripts/setup-ubuntu.sh --tex` the server builds `scripts/plots/build/compare.pdf` itself.) Stop the server afterwards.

### 3. Phone

The end-to-end figures show a presence check on a phone (iPhone 17 Pro, Safari). A phone only runs passkeys and WebCrypto on an HTTPS page, so the system has to run on a server with a public address; the phone then needs one tap. The server from step 2 can be reused.

1. **A server the phone can reach**: a public IP address with ports 80 and 443 open to the internet (on AWS: allow HTTP and HTTPS from anywhere in the instance's security group). For 2^26 and 2^28 credentials it needs about 100 and 400 GB of memory, so we used the c8i.96xlarge; a small instance is enough for 2^20 to 2^24.
2. **Set it up** as in step 2 (`scripts/setup-ubuntu.sh`), then build the system:
   ```bash
   (cd e2e && npm install && npm run build)
   ```
3. **Start the suite**, with the server's public IP address written with dashes (`sslip.io` resolves such names, so you need no domain):
   ```bash
   make phone HOST=203-0-113-7.sslip.io                       # all heights
   make phone HOST=203-0-113-7.sslip.io SERIES=--heights\ 20,22,24   # a small server
   ```
   This starts the system and Caddy, which gets the HTTPS certificates from Let's Encrypt by itself.
4. **On the phone**, open `https://suite.203-0-113-7.sslip.io` in Safari and press **Start**. Keep Safari in front and the phone on power; set Auto-Lock to Never if the screen turns off. The page runs seven series by itself: first the Vega proofs alone at 2^20 to 2^28 (4 prover threads, 10 proofs per height), then presence checks at 2^20 to 2^28 through the Oblivious HTTP relay, and 2^28 direct, on the 10 Mbit/s, 100 ms link, 10 each. It shows each series' result as it ends. Before 2^26 and 2^28 the server needs a few minutes to start; the page says so.
5. **Collect the results.** Each finished series is written on the server: the proofs to `results/<device>_vega_prove_results.json`, the presence checks to `e2e/results/<device>/h<height>-constrained-<transport>.json`. After an interruption, add `SERIES=--skip-existing` to run only the missing ones. Then, in your own checkout:
   ```bash
   rsync -a <server>:zk-passkeys/e2e/results/ e2e/results/
   rsync -a '<server>:zk-passkeys/results/*_vega_prove_results.json' results/
   make compare
   ```

`DEVICE=<name>` records another phone under its own name (default `iphone17pro-safari`). [e2e/README.md](./e2e/README.md#on-a-phone) has the other options, such as using the phone's own passkey with Face ID for every check.

### Optional: the Noir proofs

The appendix reports the proofs with Noir circuits instead of Vega. No other step needs Noir.

```bash
make noir
```

compiles the two circuits per tree height and times proving and verification in Node ([benchmarks](./benchmarks/)). It needs `nargo` 1.0.0-beta.5 with one fix to its sha256 library:

```bash
curl -L https://raw.githubusercontent.com/noir-lang/noirup/main/install | bash && noirup -v 1.0.0-beta.5
(cd circuits && nargo check)     # fetches the library
sed -i 's/let (msg_block) = build_msg_block/let msg_block = build_msg_block/' \
    "$HOME/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr"
```

The [container](#container) has this installed. To run the Noir proofs in a browser, on a laptop or a phone: `(cd e2e && npm run build:noir)`, then the link on the benchmark page (`/bench/noir/`).

### Looking at the results

```bash
make compare    # scripts/plots/build/compare.pdf
make figures    # scripts/plots/build/figures.pdf: every figure and table on its own
```

`compare.pdf` shows every figure twice: on the left from `scripts/plots/data-paper/`, the data the paper's figures were made from, and on the right from `scripts/plots/data/`, regenerated from the results in your checkout. Each row says whether the data differs. Both need `latexmk` with pgfplots and siunitx; `make data` alone regenerates the plot data.

The steps overwrite result files that are checked in, so `git diff` also shows how your numbers differ from ours.

| In the paper | Step that measures it | Results | Figure or table source |
|---|---|---|---|
| Latency of a presence check on the 10 Mbit/s, 100 ms link, 2^20 to 2^28 | 3 (phone); a height without a phone series is composed from steps 1 and 2 and the link model | `e2e/results/<device>/h*-constrained-relay.json` | `figure-system-latency-link.tex` |
| Direct against Oblivious HTTP on the constrained link | 3 (phone), else 1 (laptop) | `e2e/results/<device>/h*-constrained-*.json` | `figure-e2e-constrained.tex` |
| Timeline with the user's interaction | 3 (phone), else composed | same | `figure-e2e-interaction.tex` |
| End-to-end numbers in the text | 1 (laptop) | `e2e/results/laptop-chrome/` | `data/e2e-numbers.tex` |
| Latency, computation only | 2 (server); proving times from 1 (laptop), else the paper's Apple M5 Pro recording | `results/server/`, `results/*prove_results*` | `figure-system-latency.tex` |
| Network costs | 2 (server), 1 (proof size) | `results/server/tables/network.tex` | `figure-system-network.tex` |
| Database maintenance | 2 (server) | Criterion output of `database` | `data/database-maintenance.csv` |
| Zcash insertion | 2 (server) | Criterion output of `zcash-pir` | `figure-zcash-insertion.tex` |
| Proof overhead (Vega) | 1 (laptop: native, and in Chrome), 3 (phone) | `results/native_vega_results.json`, `results/*prove_results*` | `table-zk.tex` |
| Proof overhead (Noir, appendix) | optional | `results/server/tables/latency.tex` | `table-zk-noir.tex` |

The sources are in [scripts/plots](./scripts/plots/); its [README](./scripts/plots/README.md) describes how each data file is derived.

### What the stored results cover

- **Server runs** ([results/server](./results/server/README.md)): the PIR protocol and database maintenance on a c8i.96xlarge, insertion and the Zcash comparison on an m8i.24xlarge. They were recorded before the PIR code was unified into `src` (an earlier implementation with a different Merkle hash), so a fresh run of step 2 differs somewhat; rescaling in particular is faster now. Rescaling at heights 26 and 28 has no stored run.
- **Proving times on the client devices** (`results/m5_*`, `results/ios17_*`: Apple M5 Pro in Chrome, iPhone 17 Pro in Safari): recorded in the devices' browsers with an earlier version of the Vega circuit (below), whose signature proof was faster: about 350 ms on the M5 Pro, against about 540 ms for the pinned circuit on the same machine. Steps 1 and 3 measure the pinned circuit on your devices and add them to the proof table as rows of their own.
- **Native Vega proofs** (`results/native_vega_results.json`): recorded with an earlier version of the Vega circuit. The pinned version, which the end-to-end system uses and which accepts a longer `clientDataJSON`, has a signature proof of 84.4 KB instead of 79.9 KB.
- **End-to-end runs** (`e2e/results/laptop-chrome/`): Apple M5 Pro, Chrome, 2^20 credentials.

## Contents

| | |
|---|---|
| [src](./src/), [benches](./benches/), [tests](./tests/) | The PIR implementation (keyword PIR and [TreePIR](./src/tree_pir.rs) on Spiral): client, database with insertion, removal and rescaling, and its benchmarks |
| [e2e](./e2e/) | The complete system: app server, browser widget, PIR service, Oblivious HTTP gateway and relay, benchmark page and runners. [e2e/README.md](./e2e/README.md) |
| [vega](./vega/) | The Vega circuit and prover (git submodule): a signature proof and an accumulator proof |
| [circuits](./circuits/), [accumulator-circuit](./accumulator-circuit/), [benchmarks](./benchmarks/) | The Noir circuits of the appendix and their benchmark |
| [zcash-pir](./zcash-pir/) | Model of Zcash's nullifier PIR, for the comparison |
| [scripts](./scripts/) | [run_all.sh](./scripts/run_all.sh) (what the `make` targets call; `--help` lists its parts and options), the scripts that turn results into tables and plot data, and the figure sources in [scripts/plots](./scripts/plots/) |
| [results](./results/), `e2e/results` | The results we recorded |

## Tools

| Tool | Version | Needed for |
|---|---|---|
| Rust | 1.99.1, with the `wasm32-unknown-unknown` target (`rust-toolchain.toml`; `rustup` installs it on first use) | everything |
| Node | 24 (22 or later works) | steps 0, 1, 3 |
| wasm-pack | 0.15.0 | steps 0, 1, 3 |
| Chrome | 158 was used | step 1 |
| Python | 3.9 or later; matplotlib only for the Zcash figures | tables and plot data |
| Caddy | 2 | step 3 |
| TeX | `latexmk`, pgfplots, siunitx | `figures.pdf`, `compare.pdf` |
| Noir | `nargo` 1.0.0-beta.5 | optional Noir step |

Before a step runs, a preflight prints the machine and tool versions, warns about differences from this list (no AVX512, less memory than the chosen heights need) and stops if a tool is missing. The same information is written to `results/machine-info.json`.

### Container

A container with all of the above except Caddy:

```bash
make docker           # docker build -t pirsona-artifact .
make docker-laptop    # step 1 inside it, on this checkout
docker run --rm -v "$PWD":/artifact pirsona-artifact scripts/run_all.sh --server --heights "20 22"
docker run --rm -it -v "$PWD":/artifact pirsona-artifact bash
```

Mount a clone that has not been built on the host, since `node_modules` and `target/` hold binaries for the platform that built them. The first run compiles the WebAssembly packages, which takes about 20 minutes. On Apple silicon, Docker Desktop presents performance and efficiency cores alike and proofs run 2 to 4 times slower on efficiency cores; `make docker-laptop` therefore passes `--threads` with the number of performance cores.

## Running parts by hand

`scripts/run_all.sh --only <parts>` runs chosen parts (`pir database zcash vega noir test e2e tables figures`); `--dry-run` prints the commands of any step without running them. The benchmarks themselves are:

```bash
(cd vega && sh scripts/fetch-vega-prover.sh)   # once: the Merkle tree hashes with Vega's Poseidon
export RUSTFLAGS="-C target-cpu=native"
PIR_BENCH_HEIGHTS="20 22" cargo bench --features parallel-query --bench full_protocol
PIR_MUTATION_HEIGHTS="20 22" PIR_REMOVAL_HEIGHTS="20 22" PIR_RESCALING_HEIGHTS_SMALL="20 22" PIR_RESCALING_HEIGHTS_LARGE="" \
  cargo bench --features parallel-query --bench database
(cd zcash-pir && cargo bench)
(cd vega/core && cargo run --release --example bench_split -- 10 > ../../results/native_vega_results.json)
(cd e2e && node scripts/bench.js --profile constrained --transport relay)   # one end-to-end series
```

Without the height variables the PIR benchmarks sweep heights 20 to 28. [e2e/README.md](./e2e/README.md) has the end-to-end commands, link profiles and result format.
