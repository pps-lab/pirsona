# Pirsona: Privacy-Preserving User Presence Verification for the Web

This is the artifact of the Pirsona paper, whose full version is [paper/pirsona-full.pdf](./paper/pirsona-full.pdf). It contains the implementation, the benchmarks behind every table and figure of the evaluation, the results we recorded, and the scripts that turn results into figures.

The evaluation measures three things:

- **The PIR protocol and the database.** The Rust crate in [src](./src/), benchmarked with Criterion on a server, without a network.
- **The proofs.** The Vega prover natively, and the Vega and Noir provers in the browser of a laptop (Chrome) and a phone (Safari).
- **A presence check end to end.** The full system runs on a server: the app server, the PIR service, an Oblivious HTTP relay and a proxy that shapes the link. A phone opens a benchmark page that runs presence checks and records the time and bytes of every stage.

## Getting the code

`vega/` (the Vega prover) is a git submodule. Clone with `--recursive` on every machine you use:

```bash
git clone --recursive https://github.com/pps-lab/pirsona.git
cd pirsona
```

If `vega/` is empty, run `git submodule update --init --recursive`. The steps below also fetch it when it is missing.

The archive on Zenodo ([10.5281/zenodo.25212861](https://doi.org/10.5281/zenodo.25212861)) holds the same files with `vega/` in it. It is not a git checkout: extract it and run the steps below in the extracted directory.

## Reproducing the results

There is one command per machine. Each step stands on its own. Its results appear in the figures next to the paper's; a figure whose steps you have not run stays empty. The results we recorded are in `results/paper/`, and your runs never overwrite them.

| Step | Runs on | Command | Time | Measures |
|---|---|---|---|---|
| [0. Local](#0-local) | your laptop | `make local` | a few minutes to build | - |
| [1. Laptop](#1-laptop) | your laptop | `make laptop` | about 20 minutes once built | Vega and Noir proofs in headless Chrome, Vega proofs natively, tests |
| [2. Server](#2-server) | an x86-64 Ubuntu server with AVX512, driven over SSH | `make server REMOTE=ubuntu@<address>` | hours at all heights, under an hour at 2^20 and 2^22 | PIR protocol, database maintenance, Zcash comparison, end to end from the laptop |
| [3. Phone](#3-phone) | an Ubuntu server with a public address, and your phone | `make phone REMOTE=ubuntu@<address>` | about 1.5 hours | Vega and Noir proofs on the phone, presence checks end to end on the phone |

After any step, `make compare` shows every figure from the paper's data next to the same figure from your data ([Looking at the results](#looking-at-the-results)).

### 0. Local

```bash
make local
```

This builds the system and starts it on your machine with capacity for 2^20 credentials (`HEIGHT=22` for more). Open `http://localhost:3400/bench/e2e` and run presence checks with the built-in software key. You can also register your own passkey or security key on the page ([e2e/README.md](./e2e/README.md#with-your-own-passkey-or-security-key)). Nothing is recorded.

Registration on this server is deliberately less strict than a deployment's, so that the flow can also be tested with a laptop's password manager: it stores a credential that comes without an attestation, and does not check who issued an attestation it does get. A real deployment must check that the attesting entity is one it trusts: require an `x5c` certificate chain, validate it against trust anchors (the FIDO Metadata Service or explicit roots), and reject self attestation.

You need Rust, `wasm-pack` and Node 22 or later ([Tools](#tools)), or the [container](#container).

### 1. Laptop

```bash
make laptop            # RUNS=2 for a shorter run
```

Any laptop works; AVX512 is not needed. The step runs:

1. **Native Vega proofs**: setup, proving and verification at each tree height. Output: `results/native_vega_results.json` (proof size in the proof table).
2. **Vega proofs in headless Chrome**, at 2^20 to 2^28 with 8 prover threads. Output: `results/laptop-chrome_vega_prove_results.json`.
3. **Noir proofs in headless Chrome** (appendix), from the precompiled circuits in `e2e/noir/public/circuits/`, so `nargo` is not needed. Output: `results/laptop-chrome_noir_prove_results.json`. `make noir` runs only this part.
4. **Tests** of the PIR crate and of the end-to-end system.
5. **Plot data and `compare.pdf`**, if `pdflatex` is installed.

`node e2e/scripts/proofs.js --headful` shows the Chrome window. On top of the tools for step 0 you need Chrome and Python 3.9 or later; `make docker-laptop` runs this step in the [container](#container) instead.

### 2. Server

We used an AWS c8i.96xlarge (384 vCPU, 768 GB, Ubuntu 24.04) with 100 GB of disk. Height 2^28 needs about 330 GB of memory; 2^20 and 2^22 fit in 32 GB. Without AVX512 the benchmarks run, but the times are not comparable to the paper's.

1. **Start a server.** It needs Ubuntu, SSH access as a user with sudo, and a public IP address with ports 80 and 443 open (on AWS: allow HTTP and HTTPS in the security group). The end-to-end part uses those ports.
2. **Run the step from your laptop**, in the checkout where you ran step 1:
   ```bash
   make server REMOTE=ubuntu@203.0.113.7                       # all heights, 2^20 to 2^28
   make server REMOTE=ubuntu@203.0.113.7 HEIGHTS="20 22"       # a server with 32 GB
   make server REMOTE=ubuntu@203.0.113.7 SKIP=database,zcash   # skip the slow parts
   ```
   Pass SSH options with `SSH_OPTS="-i ~/.ssh/key.pem"`, or use `~/.ssh/config`.

   The command copies your checkout to the server over SSH (it need not be pushed) and installs the build tools with `scripts/setup-ubuntu.sh`, which may ask for the sudo password. It then runs these parts in `tmux` on the server ([scripts/remote_server.sh](./scripts/remote_server.sh)):

   | Part | What | `SKIP` name |
   |---|---|---|
   | PIR protocol | `cargo bench --bench full_protocol`, 20 runs per operation | `pir` |
   | Database maintenance | `cargo bench --bench database`: insertion, removal, rescaling | `database` |
   | Zcash comparison | `zcash-pir/` | `zcash` |
   | End to end from the laptop | the system on the server and your laptop's headless Chrome as the client, through the relay on the 10 Mbit/s, 100 ms link at each height (appendix figure). | `e2e` |

3. **The results are copied back** to your checkout when the run ends: the tables in `scripts/` and `zcash-pir/scripts/`, the Criterion data in `target/criterion/`, the log in `results/server-run.log` and the machine description in `results/server-machine-info.json`. `compare.pdf` is rebuilt.

If the connection drops or you press Ctrl-C, the benchmarks keep running. Run the same command again to follow them, or `scripts/remote_server.sh ubuntu@203.0.113.7 --fetch-only` to fetch the results of a finished run. Stop the server when you are done, or keep it for step 3.

To run the step on the server by hand: clone there with `--recursive`, run `scripts/setup-ubuntu.sh && source ~/.cargo/env`, run `make server` inside `tmux`, and copy the files above back.

### 3. Phone

The end-to-end figures show presence checks on an iPhone 17 Pro in Safari. A phone allows passkeys and WebCrypto only on HTTPS pages, so the system runs on a server with a public address. The server from step 2 can be reused.

1. **Start a server** with a public IP address and ports 80 and 443 open. 2^26 and 2^28 need about 100 and 400 GB of memory, so we used the c8i.96xlarge. A small instance is enough for 2^20 to 2^24.
2. **Start the suite from your laptop:**
   ```bash
   make phone REMOTE=ubuntu@<address>                              # all heights
   make phone REMOTE=ubuntu@<address> SERIES=--heights\ 20,22,24   # a small server
   ```
   This sets up the server, builds the system and starts it behind Caddy, which gets an HTTPS certificate from Let's Encrypt. The server's name is its IP address under `sslip.io` (for example `203-0-113-7.sslip.io`), so you need no domain. The command prints the address for the phone and then follows the suite ([scripts/remote_phone.sh](./scripts/remote_phone.sh)). The suite runs in `tmux` on the server, so you can stop the command and start it again.
3. **On the phone**, open the printed address (for example `https://suite.203-0-113-7.sslip.io`) in Safari and press **Start**. Keep Safari in front and the phone charging, and set Auto-Lock to Never. The page runs eight series and shows each result as it finishes:
   - Vega proofs at 2^20 to 2^28 (4 prover threads, 10 proofs per height);
   - Noir proofs, the same way;
   - presence checks through the relay at 2^20 to 2^28, 10 per height;
   - presence checks without the relay at 2^28.

   All presence checks use the 10 Mbit/s, 100 ms link. The server takes a few minutes to start at 2^26 and 2^28; the page says when.
4. **The results are copied back** when the last series ends, and `compare.pdf` is rebuilt. Proofs go to `results/<device>_{vega,noir}_prove_results.json`, presence checks to `e2e/results/<device>/h<height>-constrained-<transport>.json`.

Options:

| Option | Effect |
|---|---|
| `FETCH=1` | fetch what has been measured so far |
| `SERIES=--skip-existing` | after an interruption, run only the missing series |
| `SERIES=--from\ 26` | start at a later series: a height, `28:direct`, `proofs` or `noir` |
| `DEVICE=<name>` | record under another device name (default `iphone17pro-safari`) |

The link is shaped on the server, so the phone sees the shaped 10 Mbit/s and 100 ms plus whatever its own network adds. Use fast Wi-Fi. If a series' requests take more than 20% longer than the shaped link predicts, generating the plot data prints a warning with the added time per request.

To run the step on the server by hand: run `scripts/setup-ubuntu.sh`, build with `cd e2e && npm install && npm run build`, run `make phone HOST=203-0-113-7.sslip.io`, and copy `e2e/results/` and `results/*_prove_results.json` back. [e2e/README.md](./e2e/README.md#on-a-phone) has more options, such as using the phone's own passkey for every check.

### Recompiling the Noir circuits

Steps 1 and 3 time the Noir circuits from the compiled copies in `e2e/noir/public/circuits/`. No step recompiles them. To recompile the circuits (`circuits/`, `accumulator-circuit/`), you need `nargo` 1.0.0-beta.5 with one fix to its sha256 library:

```bash
curl -L https://raw.githubusercontent.com/noir-lang/noirup/main/install | bash && noirup -v 1.0.0-beta.5
(cd circuits && nargo check)     # fetches the library
sed -i 's/let (msg_block) = build_msg_block/let msg_block = build_msg_block/' \
    "$HOME/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr"
```

The [container](#container) has this set up.

## Looking at the results

```bash
make compare    # scripts/plots/build/compare.pdf and compare.html
```

`compare.pdf` shows every figure twice. The left one is drawn from `scripts/plots/data-paper/`, the data behind the paper. The right one is drawn from `scripts/plots/data/`, made only from your runs. Each row says whether the data differs, or that the figure is *not run* and which step produces it. The last pages list every number in the paper's text, the paper's value next to yours. `compare.html` is the same as a single static page.

`make compare` needs `pdflatex` with pgfplots and siunitx. `make data` regenerates only the plot data.

| In the paper | Step | Your results | Figure source |
|---|---|---|---|
| Latency on the 10 Mbit/s, 100 ms link, 2^20 to 2^28, on the phone | 3 | `e2e/results/<device>/h*-constrained-relay.json` | `figure-system-latency-link-phone.tex` |
| Direct against Oblivious HTTP at 2^28, on the phone | 3 | `e2e/results/<device>/h28-constrained-{direct,relay}.json` | `figure-e2e-constrained.tex` |
| Latency on the link with the laptop as the client (appendix) | 2 | `e2e/results/laptop-chrome/h*-constrained-relay.json` | `figure-system-latency-link-laptop.tex` |
| Network costs, with the relay's overhead | 3 | as for the phone above | `table-network.tex` |
| Latency breakdown (appendix) | 3 | as for the phone above | `table-latency.tex` |
| Zcash insertion | 2 | `zcash-pir/scripts/zcash_pir_insertion.tex` | `figure-zcash-insertion.tex` |
| Database maintenance: insertion, removal, rescaling | 2 | `target/criterion/database*` | `table-db-maintenance.tex` |
| Proof costs, Vega | 1, 3 | `results/*_vega_prove_results.json`, `results/native_vega_results.json`; verification from the phone's series above | `table-zk.tex` |
| Proof costs, Noir (appendix) | 1, 3 | `results/*_noir_prove_results.json` | `table-zk-noir.tex` |
| Numbers in the text (database maintenance, relay overhead, cost per request, ...) | all | the plot data above, and `target/criterion/database*` | `data/eval-numbers.tex`, from `scripts/numbers_to_tex.py` |

The figure sources are in [scripts/plots](./scripts/plots/), whose [README](./scripts/plots/README.md) explains how each data file is derived.

## Our recorded results

The results behind the paper are in [results/paper](./results/paper/). `make paper-data` turns them into `scripts/plots/data-paper/`; `make data` never reads them.

| Results | In `results/paper/` | Run |
|---|---|---|
| PIR protocol | [server](./results/paper/server/README.md)`/c8i-96x-2026-12-11/` | c8i.96xlarge, commit 6aedddf |
| Credential insertion and removal | `server/c8i-96x-2026-12-10b/` | c8i.96xlarge, commit 49cb8b9 |
| Rescaling, Zcash comparison | `server/c8i-96x-2026-12-14/` | c8i.96xlarge, commit 3d36900 |
| Native Vega proofs | `native_vega_results.json` | M5 Pro, commit 49cb8b9 |
| Vega and Noir proofs on the laptop | `m5_{vega,noir}_prove_results.json` | M5 Pro in headless Chrome, commit 49cb8b9 (Vega), c1a986b (Noir) |
| Vega proofs on the phone | `iphone17pro-safari_vega_prove_results.json` | iPhone 17 Pro in Safari |
| Noir proofs on the phone | `iphone17pro-safari_noir_prove_results.json` | iPhone 17 Pro in Safari, commit dea8b06 |
| End to end from the laptop | `e2e/laptop-chrome/` | M5 Pro against a c8i.96xlarge, commit 5e41edf |
| End to end on the phone | `e2e/iphone17pro-safari/` | iPhone 17 Pro against a c8i.96xlarge, commit 9685a6b |

## Contents

| | |
|---|---|
| [src](./src/), [benches](./benches/), [tests](./tests/) | The PIR implementation: keyword PIR and [TreePIR](./src/tree_pir.rs) on Spiral, the client, the database with insertion, removal and rescaling, and the benchmarks |
| [e2e](./e2e/) | The full system: app server, browser widget, PIR service, Oblivious HTTP gateway and relay, benchmark pages and runners ([e2e/README.md](./e2e/README.md)) |
| [vega](./vega/) | The Vega circuit and prover (git submodule): the signature proof and the accumulator proof |
| [circuits](./circuits/), [accumulator-circuit](./accumulator-circuit/) | The Noir circuits of the appendix |
| [zcash-pir](./zcash-pir/) | A model of Zcash's nullifier PIR, for the comparison |
| [scripts](./scripts/) | [run_all.sh](./scripts/run_all.sh), which the `make` targets call (`--help` lists its options), the scripts that turn results into tables and plot data, and the figure sources in [scripts/plots](./scripts/plots/) |
| [results/paper](./results/paper/) | The results we recorded. Your runs go to `results/`, `e2e/results/` and `scripts/`. |

## Tools

| Tool | Version | Needed for |
|---|---|---|
| [Rust](https://rustup.rs/) | 1.99.1; `wasm32-unknown-unknown` target | everything; pinned in `rust-toolchain.toml` |
| Rust nightly | `nightly-2026-10-01`; `rust-src` and wasm target | multithreaded browser prover |
| [Node](https://nodejs.org/en/download) | 24 with npm (22+ works) | local builds and browser runners |
| [wasm-pack](https://github.com/wasm-bindgen/wasm-pack/releases/tag/v0.15.0) | 0.15.0 | WebAssembly builds, including `make laptop` |
| [Chrome](https://www.google.com/chrome/) or Chromium | Chrome 158 was used | laptop proofs and remote end-to-end runs |
| [Python](https://www.python.org/downloads/) | 3.9+ | preflight, tables and plot data |
| Caddy | 2 | server HTTPS; installed by `setup-ubuntu.sh` |
| TeX | `pdflatex`, `pdfcrop`, pgfplots, siunitx | `compare.pdf` |
| poppler | `pdftocairo` | `compare.html` |
| Noir | `nargo` 1.0.0-beta.5 | only [recompiling circuits](#recompiling-the-noir-circuits) |

`make local` and `make laptop` install project dependencies, **not host tools**. Install rustup, Node (with npm), Chrome and Python using the links above. Remote commands run `scripts/setup-ubuntu.sh` on the server only.

Native build prerequisites:

- **Ubuntu:** `sudo apt-get update`, then `sudo apt-get install build-essential pkg-config libssl-dev clang cmake curl git python3 python3-venv`.
- **macOS:** `xcode-select --install`, then `brew install cmake pkgconf python` with [Homebrew](https://brew.sh/).
- **Remote runs:** the laptop also needs `ssh` and `rsync` (`sudo apt-get install openssh-client rsync` on Ubuntu).

After installing rustup, run from the repository root:

```bash
. "$HOME/.cargo/env"
rustup toolchain install 1.99.1 --profile minimal --target wasm32-unknown-unknown
rustup toolchain install nightly-2026-10-01 --profile minimal --component rust-src --target wasm32-unknown-unknown
cargo install wasm-pack --version 0.15.0 --locked
```

Keep `~/.cargo/bin` on `PATH`; set `CHROME_PATH` if the browser is outside its usual location. Preflight records versions in `results/machine-info.json` and stops when a required tool is missing. `make laptop` uses precompiled Noir circuits, so it does not need `nargo`.

Optional figure tools on Ubuntu:

```bash
sudo apt-get install texlive-latex-extra texlive-extra-utils texlive-pictures \
  texlive-science texlive-fonts-recommended poppler-utils
```

On macOS, install [MacTeX](https://tug.org/mactex/), run `brew install poppler`, and reopen the terminal. Benchmarks run without TeX; figures are skipped. The runner installs matplotlib when needed for Zcash figures.

### Container

With [Docker](https://docs.docker.com/get-started/get-docker/) installed, these targets provide the build, browser and figure tools. Caddy and remote SSH/rsync clients are separate:

```bash
make docker           # docker build -t pirsona-artifact .
make docker-laptop    # step 1 inside the container, on this checkout
docker run --rm -v "$PWD":/artifact pirsona-artifact scripts/run_all.sh --server --heights "20 22"
docker run --rm -it -v "$PWD":/artifact pirsona-artifact bash
```

The record on Zenodo holds the built image for x86-64 and arm64, next to the archive of this repository. Load it instead of building it:

```bash
docker load -i pirsona-artifact-amd64.tar.gz    # or pirsona-artifact-arm64.tar.gz
```

The image holds the tools. The first run still downloads the Rust crates, the npm packages and the Vega prover.

Mount a clone that has not been built on the host: `node_modules`, `target/` and `vega/pkg/native/` contain binaries for the platform that built them. The first run compiles the WebAssembly packages, which takes about 20 minutes.

On Apple silicon, Docker Desktop does not distinguish performance from efficiency cores, and proofs run 2 to 4 times slower on efficiency cores. `make docker-laptop` therefore sets `--threads` to the number of performance cores.

## Running parts by hand

`scripts/run_all.sh --only <parts>` runs selected parts: `pir`, `database`, `zcash`, `vega`, `proofs`, `noir`, `test`, `e2e`, `tables`, `figures`. `--dry-run` prints a step's commands without running them.

The benchmarks themselves:

```bash
(cd vega && sh scripts/fetch-vega-prover.sh)   # once: the Merkle tree uses Vega's Poseidon hash
export RUSTFLAGS="-C target-cpu=native"
PIR_BENCH_HEIGHTS="20 22" cargo bench --features parallel-query --bench full_protocol
PIR_MUTATION_HEIGHTS="20 22" PIR_REMOVAL_HEIGHTS="20 22" PIR_RESCALING_HEIGHTS_SMALL="20 22" PIR_RESCALING_HEIGHTS_LARGE="" \
  cargo bench --features parallel-query --bench database
(cd zcash-pir && cargo bench)
(cd vega/core && cargo run --release --example bench_split -- 10 > ../../results/native_vega_results.json)
(cd e2e && node scripts/bench.js --profile constrained --transport relay)   # one end-to-end series
```

Without the height variables, the PIR benchmarks run heights 2^20 to 2^28. [e2e/README.md](./e2e/README.md) describes the end-to-end commands, link profiles and result format.
