# Pirsona: Privacy-Preserving User Presence Verification for the Web

This is the artifact of the Pirsona paper. It contains the implementation, the benchmarks behind every table and figure of the evaluation, the results we recorded, and the scripts that turn results into figures.

It measures Pirsona in three ways:

- **The PIR protocol and the database**, in process on a server: the Rust crate in [src](./src/), timed with Criterion, with no network in between.
- **The proofs**: the Vega prover natively, and the Vega and Noir provers in the browser of the client devices (a laptop's Chrome, a phone's Safari).
- **A presence check end to end**: a Node.js app server (sessions, the credential tree, the Oblivious HTTP gateway; it verifies the proofs with the Vega verifier built natively), the PIR service (an HTTP service around `src`; the browser runs the same crate's client as WebAssembly), an Oblivious HTTP relay and a proxy that shapes the link, all on a server. A phone opens the benchmark page, which runs complete presence checks and records the time and bytes of every stage and request.

## Reproducing the results

There is one command per place where something runs. Each step stands alone, and its results go into the figures next to the paper's: a figure you have not run the steps for stays empty on your side. The results we recorded are kept apart, in `results/paper/`.

| Step | Where it runs | Command | Time | What it measures |
|---|---|---|---|---|
| [0. Local](#0-local) | your laptop | `make local` | a few minutes to build | Nothing: the whole system on localhost at 2^20 credentials, to click through a presence check |
| [1. Laptop](#1-laptop) | your laptop | `make laptop` | about 20 minutes once built | The Vega proofs and the Noir proofs (appendix) in headless Chrome, the Vega proofs natively, tests |
| [2. Server](#2-server) | an x86-64 Ubuntu server with AVX512 (we used an AWS c8i.96xlarge), driven from your laptop over SSH | `make server REMOTE=ubuntu@<address>` | hours at all heights, under an hour at heights 20 and 22 | The PIR protocol per tree height, database maintenance (insertion, removal, rescaling), Zcash insertion |
| [3. Phone](#3-phone) | an Ubuntu server with a public address (HTTPS), set up from your laptop over SSH, and your phone | `make phone REMOTE=ubuntu@<address>` | about 1.5 hours, one button on the phone | On the phone: the Vega and Noir proofs in the browser, then presence checks end to end on the constrained link at 2^20 to 2^28 credentials, through the Oblivious HTTP relay, and directly at 2^28 |

After any step, [look at the results](#looking-at-the-results) with `make compare`: every figure from the paper's data next to the same figure from your results, or "not run".

> **Clone with the submodule.** `vega/` (the Vega prover) is a git submodule from `https://github.com/pps-lab/vega-passkeys`, and nothing builds without it. Use `git clone --recursive`, wherever you run a step:

```bash
git clone --recursive https://github.com/pps-lab/pirsona.git
cd pirsona
```

Already cloned without it (`vega/` is empty)? Run `git submodule update --init --recursive` in the repository. The steps also fetch it themselves when it is missing.

### 0. Local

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

1. the native Vega proofs (setup, proving, verification per tree height) → `results/native_vega_results.json`: the verification time and proof size of the proof table;
2. the Vega proofs in headless Chrome, as on a client device, at tree heights 2^20 to 2^28 with 8 prover threads (the page `/bench/proofs`, run by `e2e/scripts/proofs.js`) → `results/laptop-chrome_vega_prove_results.json`;
3. the Noir proofs of the appendix in headless Chrome, the same way (the page `/bench/noir/`, `proofs.js --prover noir`; the circuits come compiled in `e2e/noir/public/circuits/`, so no `nargo` is needed) → `results/laptop-chrome_noir_prove_results.json`. `make noir` runs only this;
4. the tests of the PIR crate and of the end-to-end system;
5. the plot data and `compare.pdf` (needs `pdflatex`; skipped without it). On its own, this step fills the laptop rows of the proof tables.

Chrome runs headless; `node e2e/scripts/proofs.js --headful` shows the window instead. The presence checks end to end are not part of this step: they run on the phone, in step 3.

Besides the tools of step 0 it needs Chrome and Python 3.9 or later. Without them installed, `make docker-laptop` runs the same step in the [container](#container).

### 2. Server

The paper's PIR numbers were measured on an AWS c8i.96xlarge (384 vCPU, 768 GB of memory, Ubuntu 24.04). Tree height 28 peaks at about 330 GB; heights 20 and 22 fit a machine with 32 GB. Without AVX512 the benchmarks still run, but their timings are not comparable.

1. **Start the server**: any x86-64 machine running Ubuntu (24.04 is what we used) that you can reach over SSH, with a user that has sudo, and a public IP address with ports 80 and 443 open to the internet (on AWS: allow HTTP and HTTPS from anywhere in the instance's security group; the end-to-end part needs them). For all heights a c8i.96xlarge with 100 GB of disk.
2. **Run it from your laptop**, in the checkout where you ran step 1:
   ```bash
   make server REMOTE=ubuntu@203.0.113.7                              # all heights, 20 to 28
   make server REMOTE=ubuntu@203.0.113.7 HEIGHTS="20 22"              # a machine with 32 GB
   make server REMOTE=ubuntu@203.0.113.7 SKIP=database,zcash          # only the PIR protocol, the shortest part
   ```
   `SSH_OPTS="-i ~/.ssh/key.pem"` passes options to `ssh` (or use `~/.ssh/config`). Over SSH this checks that the machine runs Ubuntu, copies this repository there at the commit you have checked out (sent over SSH, so it need not be pushed; the `vega` submodule is fetched from GitHub), and installs the build tools, Rust, Node, `wasm-pack` and Caddy (`scripts/setup-ubuntu.sh`, which may ask for the sudo password). It then runs the benchmarks on the server ([scripts/remote_server.sh](./scripts/remote_server.sh)): the PIR protocol benchmark (`cargo bench --bench full_protocol`), the database maintenance benchmark (`--bench database`: insertion, removal and rescaling) and the Zcash comparison (`zcash-pir/`), each operation timed 20 times. They run in `tmux` on the server, and the command shows their log as it goes. Last, it measures presence checks end to end with your laptop as the client: the system runs on the server, your laptop's headless Chrome against it, through the Oblivious HTTP relay on the 10 Mbit/s, 100 ms link, at each height (the appendix's laptop figure; 2^20 also direct and unshaped). `SKIP=e2e` leaves these out, `SKIP=pir,database,zcash` runs only them.
3. **The results come back by themselves.** The tables (`scripts/latency.tex`, `network.tex`, `mutations.tex`, `zcash-pir/scripts/zcash_pir_insertion.tex`), the database benchmark (`target/criterion/database*`), the run's log (`results/server-run.log`) and the server's description (`results/server-machine-info.json`) end up in your checkout, and `compare.pdf` is built there. If the connection drops, or you stop following with Ctrl-C, the benchmarks go on: the same command follows them again, and `scripts/remote_server.sh ubuntu@203.0.113.7 --fetch-only` fetches the results of a finished run. Stop the server afterwards (or keep it for step 3).

`scripts/run_all.sh --only e2e` runs the presence checks with the system and Chrome both on your laptop (not in the paper).

To run the benchmarks on the server by hand instead: clone the repository there with `--recursive`, run `scripts/setup-ubuntu.sh && source ~/.cargo/env`, then `make server` (same options) inside `tmux`, and copy the files above into your checkout.

### 3. Phone

The end-to-end figures show a presence check on a phone (iPhone 17 Pro, Safari). A phone only runs passkeys and WebCrypto on an HTTPS page, so the system has to run on a server with a public address; the phone then needs one tap. The server from step 2 can be reused.

1. **A server the phone can reach**: a public IP address with ports 80 and 443 open to the internet (on AWS: allow HTTP and HTTPS from anywhere in the instance's security group). For 2^26 and 2^28 credentials it needs about 100 and 400 GB of memory, so we used the c8i.96xlarge; a small instance is enough for 2^20 to 2^24.
2. **Start the suite** from your own checkout, as in step 2:
   ```bash
   make phone REMOTE=ubuntu@<address>                              # all heights
   make phone REMOTE=ubuntu@<address> SERIES=--heights\ 20,22,24   # a small server
   ```
   Over SSH this sets the server up (`scripts/setup-ubuntu.sh`), builds the system, and starts it with Caddy, which gets the HTTPS certificates from Let's Encrypt by itself. The server's name is its public IP address with dashes under `sslip.io`, which resolves such names, so you need no domain. The command prints the address for the phone and then follows the suite ([scripts/remote_phone.sh](./scripts/remote_phone.sh); it runs in tmux on the server, so the command can be stopped and started again).
3. **On the phone**, open the address it printed, `https://suite.203-0-113-7.sslip.io`, in Safari and press **Start**. Keep Safari in front and the phone on power; set Auto-Lock to Never if the screen turns off. The page runs eight series by itself: first the Vega proofs alone at 2^20 to 2^28 and then the Noir proofs alone (4 prover threads, 10 proofs per height), then presence checks at 2^20 to 2^28 through the Oblivious HTTP relay, and 2^28 direct (the direct-against-relay figure), on the 10 Mbit/s, 100 ms link, 10 each. It shows each series' result as it ends. Before 2^26 and 2^28 the server needs a few minutes to start; the page says so.
4. **The results** come back by themselves when the last series ends, and `compare.pdf` is rebuilt: the proofs in `results/<device>_vega_prove_results.json` and `results/<device>_noir_prove_results.json`, the presence checks in `e2e/results/<device>/h<height>-constrained-<transport>.json`. `make phone REMOTE=... FETCH=1` fetches what is measured so far; after an interruption, `SERIES=--skip-existing` runs only the missing series. `SERIES=--from\ 26` starts further down the list instead: at that height (or `28:direct`, `proofs`, `noir`), leaving out the series before it.

The link is shaped on the server, after the phone's own connection, so the phone measures the shaper's 10 Mbit/s and 100 ms plus whatever its own network adds. Put the phone on a fast Wi-Fi close to the server's region. When the plot data is made, a series whose requests take more than 20% longer on the link than the shaped link predicts gets a warning, with the time its own connection added per request.

On the server itself, without SSH from a checkout: set it up (`scripts/setup-ubuntu.sh`), build (`cd e2e && npm install && npm run build`), run `make phone HOST=203-0-113-7.sslip.io`, and copy `e2e/results/` and `results/*_vega_prove_results.json` back.

`DEVICE=<name>` records another phone under its own name (default `iphone17pro-safari`). [e2e/README.md](./e2e/README.md#on-a-phone) has the other options, such as using the phone's own passkey with Face ID for every check.

### The Noir circuits

The appendix reports the proofs with Noir circuits and barretenberg (UltraHonk) instead of Vega; steps 1 and 3 time them in the browser from the compiled circuits in `e2e/noir/public/circuits/`. Recompiling the circuits (`circuits/`, `accumulator-circuit/`) or timing them in Node ([benchmarks](./benchmarks/)) needs `nargo` 1.0.0-beta.5 with one fix to its sha256 library; no step does either:

```bash
curl -L https://raw.githubusercontent.com/noir-lang/noirup/main/install | bash && noirup -v 1.0.0-beta.5
(cd circuits && nargo check)     # fetches the library
sed -i 's/let (msg_block) = build_msg_block/let msg_block = build_msg_block/' \
    "$HOME/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr"
```

The [container](#container) has this installed.

### Looking at the results

```bash
make compare    # scripts/plots/build/compare.pdf and compare.html
```

`compare.pdf` shows every figure twice (`compare.html` is the same as a static page, to open in a browser without a server): on the left from `scripts/plots/data-paper/`, the data the paper's figures were made from, and on the right from `scripts/plots/data/`, made only from your own runs. Each row says whether the data differs, or that a figure is "not run" because you have not run the steps it needs, and then which command collects it (the table below). It needs `pdflatex` with pgfplots and siunitx; `make data` alone regenerates the plot data.

Your runs are written next to ours, never over them: ours are in `results/paper/`, yours in the places below (ignored by git).

| In the paper | Step that measures it | Results | Figure or table source |
|---|---|---|---|
| Latency of a presence check on the 10 Mbit/s, 100 ms link, 2^20 to 2^28, measured end to end on a phone, with the user's interaction at 2^28 | 3 (phone) | `e2e/results/<device>/h*-constrained-relay.json` | `figure-system-latency-link-phone.tex` |
| Direct against Oblivious HTTP on the constrained link, at 2^28, on the phone | 3 (phone) | `e2e/results/<device>/h28-constrained-{direct,relay}.json` | `figure-e2e-constrained.tex` |
| Latency of a presence check on the 10 Mbit/s, 100 ms link, 2^20 to 2^28, measured end to end with the laptop as the client (appendix) | 2 (server: the laptop's headless Chrome against it) | `e2e/results/laptop-chrome/h*-constrained-relay.json` | `figure-system-latency-link-laptop.tex` |
| Network costs table, with the Oblivious HTTP relay's overhead | 3 (phone: the messages of each series, and the relay's overhead from the direct and relayed series at 2^28) | as above | `table-network.tex` |
| Zcash insertion | 2 (server) | `zcash-pir/scripts/zcash_pir_insertion.tex` | `figure-zcash-insertion.tex` |
| Proof overhead (Vega) | 1 (laptop: in Chrome, and natively for verification and proof size), 3 (phone) | `results/*_vega_prove_results.json`, `results/native_vega_results.json` | `table-zk.tex` |
| Latency breakdown table (appendix) | 3 (phone) | `e2e/results/<device>/h*-constrained-relay.json` | `table-latency.tex` |
| Proof overhead (Noir, appendix) | 1 (laptop, in Chrome), 3 (phone) | `results/*_noir_prove_results.json` | `table-zk-noir.tex` |
| Numbers in the text (database maintenance and rescaling, the relay's overhead, communication, cost per request, ...) | all steps: computed from the plot data of the rows above | `scripts/plots/data/*.csv`, `target/criterion/database*` (step 2) | `data/eval-numbers.tex` (one macro per number, `scripts/numbers_to_tex.py`); listed at the end of `compare.pdf`, the paper's value next to yours |

`compare.pdf` also shows the network costs as a figure (`figure-system-network.tex`), which is not in the paper.

The sources are in [scripts/plots](./scripts/plots/); its [README](./scripts/plots/README.md) describes how each data file is derived.

### What our recorded results cover

They are in [results/paper](./results/paper/); `make data` never reads them, and `scripts/plots/data-paper/` holds the plot data the paper's figures and the numbers of its text were made from (`make paper-data` remakes it from `results/paper/`).

- **Server runs** ([results/paper/server](./results/paper/server/README.md)): the PIR protocol on a c8i.96xlarge on 2026-12-11 (commit 4137367, `c8i-96x-2026-12-11/`, with mimalloc as the PIR service), and credential insertion and removal on one on the night of 2026-12-10 (commit 235ccc6, `c8i-96x-2026-12-10b/`), insertion into a full database with one free leaf. Rescaling at 2^20 to 2^24 is from an earlier c8i.96xlarge run, and the Zcash side of the Zcash comparison from an m8i.24xlarge (our insertion times in that figure are the c8i.96xlarge run's). Those two were recorded before the PIR code was unified into `src` (an earlier implementation with a different Merkle hash), so a fresh run of step 2 differs somewhat there; rescaling in particular is faster now. Rescaling at heights 26 and 28 has no stored run.
- **Proving times on the client devices** (`results/paper/m5_*`, `results/paper/iphone17pro-safari_*`: Apple M5 Pro in Chrome, iPhone 17 Pro in Safari). The M5 Pro's Vega and Noir proofs (`m5_vega_prove_results.json`, `m5_noir_prove_results.json`) are step 1's headless-Chrome runs of 2026-12-10 at commit 235ccc6, with the pinned circuits, stored with `"device": "m5"`. The phone's Vega proofs (`iphone17pro-safari_vega_prove_results.json`) are step 3's run of 2026-12-11 with the pinned circuit. The phone's Noir proofs (`iphone17pro-safari_noir_prove_results.json`) are step 3's Noir series of 2026-12-11 at commit c9ffb6f, all heights on one barretenberg instance. The machines are described in `m5-machine-info.json` (the laptop), `phone-machine-info.json` (the server of the phone's Vega and end-to-end runs) and `phone-noir-machine-info.json` with `phone-noir-run.log` (the Noir series).
- **Native Vega proofs** (`results/paper/native_vega_results.json`): step 1's run of 2026-12-10 at commit 235ccc6, with the pinned circuit (signature proof 84.4 KB).
- **End-to-end runs from the laptop** (`results/paper/e2e/laptop-chrome/`): Apple M5 Pro, headless Chrome, against a c8i.96xlarge on 2026-12-11 (step 2 with `SKIP=pir,database,zcash`, commit 5b46e04: the PIR service built with `parallel-query` and `-C target-cpu=native`, as the benchmark), with the app server verifying natively: 2^20 unshaped and on the 10 Mbit/s, 100 ms link, direct and relayed, and 2^22 to 2^28 relayed on the link. The laptop's own connection to the server (residential, to eu-central-1) added 70 to 100 ms per request on top of the shaped link, and is all of the network in the unshaped series. 2^22 was rerun alone at dfc887e, after a run of the first series stalled on the network for 15 s.
- **End-to-end runs on the phone** (`results/paper/e2e/iphone17pro-safari/`): iPhone 17 Pro, Safari, against a c8i.96xlarge on 2026-12-11 (step 3 at commit 4e909c8, the PIR service built with `parallel-query` and `-C target-cpu=native`, the app server verifying natively): 2^20 to 2^28 through the relay and 2^28 direct, on the 10 Mbit/s, 100 ms link. The phone's own Wi-Fi added 120 to 190 ms per request on top of the shaped link.
- Both sets of end-to-end runs pass the relay to the gateway over a hop of 20 ms round trip ([e2e/README.md](./e2e/README.md#oblivious-http)).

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
| Chrome | 158 was used | step 1, on your laptop |
| Python | 3.9 or later; matplotlib only for the Zcash figures | tables and plot data |
| Caddy | 2 | steps 2 and 3, on the server (installed by `scripts/setup-ubuntu.sh`) |
| TeX | `pdflatex`, `pdfcrop`, pgfplots, siunitx | `compare.pdf` |
| poppler | `pdftocairo` | `compare.html` |
| Noir | `nargo` 1.0.0-beta.5 | only to recompile the Noir circuits; no step needs it |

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
