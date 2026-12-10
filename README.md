# Pirsona: Privacy-Preserving User Presence Verification for the Web

This is the artifact of the Pirsona paper. It contains the implementation, the benchmarks behind every table and figure of the evaluation, the results we recorded, and the scripts that turn results into figures.

It measures Pirsona in three ways:

- **The PIR protocol and the database**, in process on a server: the Rust crate in [src](./src/), timed with Criterion, with no network in between.
- **The proofs**: the Vega prover natively, and in the browser of the client device as part of a presence check.
- **A presence check end to end**: a Node.js app server (sessions, the credential tree, the Oblivious HTTP gateway; it verifies the proofs with the Vega verifier built natively), the PIR service (an HTTP service around `src`; the browser runs the same crate's client as WebAssembly), an Oblivious HTTP relay and a proxy that shapes the link, all on the server. A browser on a client device (headless Chrome on your laptop, or Safari on a phone) opens the benchmark page, which runs complete presence checks and records the time and bytes of every stage and request.

## Reproducing the results

There is one command per place where something runs. Each step stands alone, and its results go into the figures next to the paper's: a figure you have not run the steps for stays empty on your side. The results we recorded are kept apart, in `results/paper/`.

| Step | Where it runs | Command | Time | What it measures |
|---|---|---|---|---|
| [0. Try it](#0-try-it) | your laptop | `make local` | a few minutes to build | Nothing: the system on localhost, to click through |
| [1. Laptop](#1-laptop) | your laptop | `make laptop` | about 15 minutes once built | Tests, Vega proofs natively and in Chrome |
| [2. Server](#2-server) | an x86-64 Ubuntu server with AVX512 (we used an AWS c8i.96xlarge), driven from your laptop over SSH; then the server and your laptop's Chrome | `make server REMOTE=ubuntu@<address>` | hours at all heights, under an hour at heights 20 and 22; then about 30 minutes end to end | The PIR protocol per tree height, database maintenance (insertion, removal, rescaling), the Zcash comparison; then presence checks end to end from your laptop's headless Chrome against the server (direct and Oblivious HTTP, unshaped and constrained link) |
| [3. Phone](#3-phone) | a server with a public address (HTTPS), driven from your laptop over SSH, and your phone | `make phone REMOTE=ubuntu@<address>` | about 1 hour, one button on the phone | Presence checks end to end on the phone at 2^20 to 2^28 credentials: the data of the end-to-end figures |
| [Optional: Noir](#optional-the-noir-proofs) | your laptop | `make noir` | about 30 minutes | The Noir proofs of the appendix |

After any step, [look at the results](#looking-at-the-results) with `make compare`: every figure from the paper's data next to the same figure from your results, or "not run".

> **Clone with the submodule.** `vega/` (the Vega prover) is a git submodule from `https://github.com/pps-lab/vega-passkeys`, and nothing builds without it. Use `git clone --recursive`, wherever you run a step:

```bash
git clone --recursive https://github.com/pps-lab/pirsona.git
cd pirsona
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
2. the Vega proofs in headless Chrome, as on a client device, at tree heights 2^20 to 2^28 with 8 prover threads (the page `/bench/proofs`, run by `e2e/scripts/proofs.js`) → `results/laptop-chrome_vega_prove_results.json`. These are the client's proving times in your latency figures;
3. the tests of the PIR crate and of the end-to-end system;
4. the plot data and `compare.pdf` (needs `pdflatex`; skipped without it). On its own, this step fills the proof table; the latency and network figures also need step 2.

The presence checks end to end are not part of this step: they run against the server, in step 2.

Besides the tools of step 0 it needs Chrome and Python 3.9 or later. Without them installed, `make docker-laptop` runs the same step in the [container](#container).

### 2. Server

The paper's PIR numbers were measured on an AWS c8i.96xlarge (384 vCPU, 768 GB of memory, Ubuntu 24.04). Tree height 28 peaks at about 330 GB; heights 20 and 22 fit a machine with 32 GB. Without AVX512 the benchmarks still run, but their timings are not comparable.

1. **Start the server**: any x86-64 machine running Ubuntu (24.04 is what we used) that you can reach over SSH, with a user that has sudo, and a public IP address with ports 80 and 443 open to the internet (on AWS: allow HTTP and HTTPS from anywhere in the instance's security group; the end-to-end part needs them). For all heights a c8i.96xlarge with 100 GB of disk.
2. **Run it from your laptop**, in the checkout where you ran step 1:
   ```bash
   make server REMOTE=ubuntu@203.0.113.7                              # all heights, 20 to 28, then end to end
   make server REMOTE=ubuntu@203.0.113.7 HEIGHTS="20 22"              # a machine with 32 GB
   make server REMOTE=ubuntu@203.0.113.7 SKIP=database,zcash,e2e      # only the PIR protocol, the shortest part
   make server REMOTE=ubuntu@203.0.113.7 SKIP=pir,database,zcash      # only the presence checks end to end
   ```
   `SSH_OPTS="-i ~/.ssh/key.pem"` passes options to `ssh` (or use `~/.ssh/config`). Over SSH this checks that the machine runs Ubuntu, copies this repository there at the commit you have checked out (sent over SSH, so it need not be pushed; the `vega` submodule is fetched from GitHub), and installs the build tools, Rust, Node, `wasm-pack` and Caddy (`scripts/setup-ubuntu.sh`, which may ask for the sudo password). It then runs two parts, one after the other ([scripts/remote_server.sh](./scripts/remote_server.sh)):
   1. **The benchmarks, on the server.** The PIR protocol benchmark (`cargo bench --bench full_protocol`), the database maintenance benchmark (`--bench database`) and the Zcash comparison (`zcash-pir/`), each operation timed 20 times. They run in `tmux` on the server, and the command shows their log as it goes.
   2. **Presence checks end to end: the system on the server, the browser on your laptop.** The command builds the system on the server and, for each series, starts it there (the PIR service, the app server, the Oblivious HTTP relay and the link shaper, behind Caddy for HTTPS at `203-0-113-7.sslip.io`; Caddy gets the certificates from Let's Encrypt by itself). Your laptop's headless Chrome then runs 10 presence checks against it (`e2e/scripts/bench.js --url`), each in a new browser context, as a first visit, with the prover on 4 threads as on the phone (the proofs alone in step 1 use 8). Four series at 2^20 credentials: direct and through the relay, on an unshaped link and on the constrained one (10 Mbit/s, 100 ms, shaped on the server). This needs Node and Chrome on your laptop, as step 1 does.
3. **The results come back by themselves.** The tables (`scripts/latency.tex`, `network.tex`, `mutations.tex`, `zcash-pir/scripts/zcash_pir_insertion.tex`), the database benchmark (`target/criterion/database*`), the run's log (`results/server-run.log`), the presence checks (`e2e/results/laptop-chrome/`) and the server's description (`results/server-machine-info.json`) end up in your checkout, and `compare.pdf` is built there, so the latency and network figures combine this run with the proofs of step 1. If the connection drops, or you stop following with Ctrl-C, the benchmarks go on: the same command follows them again, and `scripts/remote_server.sh ubuntu@203.0.113.7 --fetch-only` fetches the results of a finished run. The end-to-end part runs from your laptop, so it stops with the command; `SKIP=pir,database,zcash` runs it again on its own. Stop the server afterwards.

The link between your laptop and the server adds to the shaped one: the "unshaped" series measure your own connection to the server, and the constrained ones its round trip on top of the shaper's 100 ms. `bench.js` records the deployment it measured against in each results file (`deployment`).

To run the benchmarks on the server by hand instead: clone the repository there with `--recursive`, run `scripts/setup-ubuntu.sh && source ~/.cargo/env`, then `make server` (same options) inside `tmux`, and copy the files above into your checkout, except the end-to-end series: those need a browser, so run them from your laptop afterwards with `make server REMOTE=... SKIP=pir,database,zcash`. `scripts/run_all.sh --only e2e` runs the end-to-end series with the system and Chrome on one machine instead, without a network in between.

### 3. Phone

The end-to-end figures show a presence check on a phone (iPhone 17 Pro, Safari). A phone only runs passkeys and WebCrypto on an HTTPS page, so the system has to run on a server with a public address; the phone then needs one tap. The server from step 2 can be reused.

1. **A server the phone can reach**: a public IP address with ports 80 and 443 open to the internet (on AWS: allow HTTP and HTTPS from anywhere in the instance's security group). For 2^26 and 2^28 credentials it needs about 100 and 400 GB of memory, so we used the c8i.96xlarge; a small instance is enough for 2^20 to 2^24.
2. **Start the suite** from your own checkout, as in step 2:
   ```bash
   make phone REMOTE=ubuntu@<address>                              # all heights
   make phone REMOTE=ubuntu@<address> SERIES=--heights\ 20,22,24   # a small server
   ```
   Over SSH this sets the server up (`scripts/setup-ubuntu.sh`), builds the system, and starts it with Caddy, which gets the HTTPS certificates from Let's Encrypt by itself. The server's name is its public IP address with dashes under `sslip.io`, which resolves such names, so you need no domain. The command prints the address for the phone and then follows the suite ([scripts/remote_phone.sh](./scripts/remote_phone.sh); it runs in tmux on the server, so the command can be stopped and started again).
3. **On the phone**, open the address it printed, `https://suite.203-0-113-7.sslip.io`, in Safari and press **Start**. Keep Safari in front and the phone on power; set Auto-Lock to Never if the screen turns off. The page runs seven series by itself: first the Vega proofs alone at 2^20 to 2^28 (4 prover threads, 10 proofs per height), then presence checks at 2^20 to 2^28 through the Oblivious HTTP relay, and 2^28 direct, on the 10 Mbit/s, 100 ms link, 10 each. It shows each series' result as it ends. Before 2^26 and 2^28 the server needs a few minutes to start; the page says so.
4. **The results** come back by themselves when the last series ends, and `compare.pdf` is rebuilt: the proofs in `results/<device>_vega_prove_results.json`, the presence checks in `e2e/results/<device>/h<height>-constrained-<transport>.json`. `make phone REMOTE=... FETCH=1` fetches what is measured so far; after an interruption, `SERIES=--skip-existing` runs only the missing series. `SERIES=--from\ 26` starts further down the list instead: at that height (or `28:direct`, or `proofs`), leaving out the series before it.

On the server itself, without SSH from a checkout: set it up (`scripts/setup-ubuntu.sh`), build (`cd e2e && npm install && npm run build`), run `make phone HOST=203-0-113-7.sslip.io`, and copy `e2e/results/` and `results/*_vega_prove_results.json` back.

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
```

`compare.pdf` shows every figure twice: on the left from `scripts/plots/data-paper/`, the data the paper's figures were made from, and on the right from `scripts/plots/data/`, made only from your own runs. Each row says whether the data differs, or that a figure is "not run" because you have not run the steps it needs (the table below). It needs `pdflatex` with pgfplots and siunitx; `make data` alone regenerates the plot data.

Your runs are written next to ours, never over them: ours are in `results/paper/`, yours in the places below (ignored by git).

| In the paper | Step that measures it | Results | Figure or table source |
|---|---|---|---|
| Latency of a presence check on the 10 Mbit/s, 100 ms link, 2^20 to 2^28, measured end to end on a phone | 3 (phone) | `e2e/results/<device>/h*-constrained-relay.json` | `figure-system-latency-link-phone.tex` |
| The same figure from the other sources: measured end to end from the laptop; composed from the server's PIR tables, the device's proofs and the link model | 2 (server, end to end); 2 and 1 | `e2e/results/laptop-chrome/`, and as below | `figure-system-latency-link-laptop.tex`, `-server.tex` |
| Direct against Oblivious HTTP on the constrained link | 3 (phone), else 2 (server, end to end) | `e2e/results/<device>/h*-constrained-*.json` | `figure-e2e-constrained.tex` |
| Timeline with the user's interaction | 3 (phone), else composed | same | `figure-e2e-interaction.tex` |
| End-to-end numbers in the text | 2 (server, end to end) | `e2e/results/laptop-chrome/` | `data/e2e-numbers.tex` |
| Every other number in the text, and the cost per request | all steps: computed from the plot data of the rows above and below | `scripts/plots/data/*.csv` | `data/eval-numbers.tex` (one macro per number, `scripts/numbers_to_tex.py`); listed at the end of `compare.pdf`, the paper's value next to yours |
| Latency, computation only | 2 (server) and 1 (laptop: proving and verification) | `scripts/latency.tex`, `results/*prove_results*`, `results/native_vega_results.json` | `figure-system-latency.tex` |
| Latency breakdown table (appendix) | as above | as above | `table-latency.tex` |
| Network costs | 2 (server), 1 (proof size) | `scripts/network.tex`, `results/native_vega_results.json` | `figure-system-network.tex` |
| Network costs table, with the Oblivious HTTP relay's overhead | 2 (server; the relay's overhead from its end-to-end series), 1 (proof size) | as above, and `e2e/results/laptop-chrome/h20-constrained-*.json` | `table-network.tex` |
| Database maintenance | 2 (server) | `target/criterion/database*` | `data/database-maintenance.csv` |
| Zcash insertion | 2 (server) | `zcash-pir/scripts/zcash_pir_insertion.tex` | `figure-zcash-insertion.tex` |
| Proof overhead (Vega) | 1 (laptop: native, and in Chrome), 3 (phone) | `results/native_vega_results.json`, `results/*prove_results*` | `table-zk.tex` |
| Proof overhead (Noir, appendix) | optional | `scripts/latency.tex`, `results/*prove_results*` | `table-zk-noir.tex` |

The sources are in [scripts/plots](./scripts/plots/); its [README](./scripts/plots/README.md) describes how each data file is derived.

### What our recorded results cover

They are in [results/paper](./results/paper/); `make data` never reads them, and `scripts/plots/data-paper/` holds the plot data the paper's figures and the numbers of its text were made from (`make paper-data` remakes it from `results/paper/`).

- **Server runs** ([results/paper/server](./results/paper/server/README.md)): the PIR protocol and database maintenance on a c8i.96xlarge, insertion and the Zcash comparison on an m8i.24xlarge. They were recorded before the PIR code was unified into `src` (an earlier implementation with a different Merkle hash), so a fresh run of step 2 differs somewhat; rescaling in particular is faster now. Rescaling at heights 26 and 28 has no stored run.
- **Proving times on the client devices** (`results/paper/m5_*`, `results/paper/ios17_*`: Apple M5 Pro in Chrome, iPhone 17 Pro in Safari): recorded in the devices' browsers with an earlier version of the Vega circuit (below), whose signature proof was faster: about 350 ms on the M5 Pro, against about 540 ms for the pinned circuit on the same machine. Steps 1 and 3 measure the pinned circuit on your devices.
- **Native Vega proofs** (`results/paper/native_vega_results.json`): recorded with an earlier version of the Vega circuit. The pinned version, which the end-to-end system uses and which accepts a longer `clientDataJSON`, has a signature proof of 84.4 KB instead of 79.9 KB.
- **End-to-end runs from the laptop** (`results/paper/e2e/laptop-chrome/`): Apple M5 Pro, Chrome, 2^20 credentials, with the system on the same laptop (no network between browser and server) and the app server verifying proofs in WebAssembly, about 0.3 s slower than the native verifier it uses now. Step 2 measures them against the server instead.
- **End-to-end runs on the phone** (`results/paper/e2e/iphone17pro-safari/`): iPhone 17 Pro, Safari, against a c8i.96xlarge, 2^20 to 2^24 through the relay, with the app server verifying proofs in WebAssembly (about 0.6 s per check on that server, against tens of milliseconds natively).

## Contents

| | |
|---|---|
| [src](./src/), [benches](./benches/), [tests](./tests/) | The PIR implementation (keyword PIR and [TreePIR](./src/tree_pir.rs) on Spiral): client, database with insertion, removal and rescaling, and its benchmarks |
| [e2e](./e2e/) | The complete system: app server, browser widget, PIR service, Oblivious HTTP gateway and relay, benchmark page and runners. [e2e/README.md](./e2e/README.md) |
| [vega](./vega/) | The Vega circuit and prover (git submodule): a signature proof and an accumulator proof |
| [circuits](./circuits/), [accumulator-circuit](./accumulator-circuit/), [benchmarks](./benchmarks/) | The Noir circuits of the appendix and their benchmark |
| [zcash-pir](./zcash-pir/) | Model of Zcash's nullifier PIR, for the comparison |
| [scripts](./scripts/) | [run_all.sh](./scripts/run_all.sh) (what the `make` targets call; `--help` lists its parts and options), the scripts that turn results into tables and plot data, and the figure sources in [scripts/plots](./scripts/plots/) |
| [results/paper](./results/paper/) | The results we recorded; your runs are written to `results/`, `e2e/results/` and `scripts/` |

## Tools

| Tool | Version | Needed for |
|---|---|---|
| Rust | 1.99.1, with the `wasm32-unknown-unknown` target (`rust-toolchain.toml`; `rustup` installs it on first use) | everything |
| Node | 24 (22 or later works) | steps 0 to 3 (on your laptop; step 2 and 3 install it on the server) |
| wasm-pack | 0.15.0 | steps 0, 1 (step 2 and 3 install it on the server) |
| Chrome | 158 was used | steps 1 and 2, on your laptop |
| Python | 3.9 or later; matplotlib only for the Zcash figures | tables and plot data |
| Caddy | 2 | steps 2 and 3, on the server (installed by `scripts/setup-ubuntu.sh`) |
| TeX | `pdflatex`, `pdfcrop`, pgfplots, siunitx | `compare.pdf` |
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

Mount a clone that has not been built on the host, since `node_modules`, `target/` and `vega/pkg/native/` hold binaries for the platform that built them. The first run compiles the WebAssembly packages, which takes about 20 minutes. On Apple silicon, Docker Desktop presents performance and efficiency cores alike and proofs run 2 to 4 times slower on efficiency cores; `make docker-laptop` therefore passes `--threads` with the number of performance cores.

## Running parts by hand

`scripts/run_all.sh --only <parts>` runs chosen parts (`pir database zcash vega proofs noir test e2e tables figures`; `e2e` with the system and Chrome on this machine); `--dry-run` prints the commands of any step without running them. The benchmarks themselves are:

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
