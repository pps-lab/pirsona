# Pirsona: Privacy-Preserving User Presence Verification for the Web

## Abstract

CAPTCHAs have been the primary defence against automated abuse on the web for the past decade,
but advances in AI are rapidly eroding their effectiveness as machines become increasingly capable of solving them.
Client-side trusted hardware offers a promising alternative, in which an authenticator provides cryptographic evidence that a physical user interaction occurred.
However, using attestation directly for repeated presence checks undermines unlinkability, because attestation can expose device-specific information that links users across sessions.
We present Pirsona, a system that decouples one-time credential attestation from subsequent user-presence checks. At enrollment, the server verifies an attestation once and adds the corresponding public key to an accumulator. To demonstrate presence, a client proves in zero knowledge that it holds an authenticator signature on a fresh challenge under a key contained in the accumulator, without revealing which key. 
To support stateless browser clients, Pirsona needs to privately retrieve their public key and a fresh membership witness from the large, dynamic credential set for every presence check.
We formalize this requirement as keyed blind witness retrieval and construct an efficient two-round protocol for dynamic Merkle-tree accumulators that combines keyword private information retrieval with private Merkle-path retrieval, while supporting incremental insertion without globally re-encoding the database.
Pirsona is compatible with standard WebAuthn authentication as well as alternative attestation mechanisms. Our evaluation shows that, even with stateless clients and credential sets containing hundreds of millions of entries, a presence check completes in 4.2 s and insertion takes 3.1 ms.

## Artifact Contents

PIR and database design:
- [src](./src/) Source code for our implementation of the PIR and database management of Pirsona. Contains a [re-implementation of TreePIR](./src/tree_pir.rs).
- [benches](./benches/) Benchmarks for the full protocol (PIR rounds), insertions, removals, and rescaling.

Zero-Knowledge Proofs:

- [vega](./vega/): The Vega circuit and prover (a git submodule), which the end-to-end deployment uses: a signature proof and an accumulator proof, or both in one proof
- [circuits](./circuits/): Noir circuit for the ECDSA signature
- [accumulator-circuit](./accumulator-circuit/): Noir circuit for the Merkle path
- [benchmarks](./benchmarks/): Benchmark for the two Noir proofs
- [browser-prover](./browser-prover/): Page that runs the Noir and Vega provers in a browser, used for the client-device proving times
- [Passkeys](./Passkeys/): Small WebAuthn test app for registering a passkey and obtaining assertions


Comparison to ZCash:
- [zcash-pir](./zcash-pir/) contains source code and benchmarking scripts for ZCash's merkle proof retrieval.

End-to-end deployment:
- [e2e](./e2e/) The deployment used for the end-to-end measurements: app server, browser widget, PIR service and Oblivious HTTP gateway, with a benchmark page and a headless runner for the end-to-end, constrained-link and Oblivious HTTP measurements. See [e2e/README.md](./e2e/README.md).
- [results/user-study](./results/user-study/) The per-run measurements of the user study (App Clip presence checks on participants' phones) and the script that derives the constrained-link figures from them.

Utilities: 
- [scripts](./scripts/) contains methods for extracting data from the various other components of this repository and turning them into the tables we use in our paper, and [run_all.sh](./scripts/run_all.sh), which runs every benchmark below in order
- [results](./results/) Recorded results that the tables are built from: client-device proving times (Apple M5 Pro, iPhone 17 Pro), native Vega timings and the user study

## Building

### Hardware Requirements

A machine with AVX512 is required to run these benchmarks. To reproduce the key figures from our paper for up to 2^28 users, you will need 512GB of RAM.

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

To run every benchmark and regenerate the tables with one command, from the zk-passkeys directory run

```bash
./scripts/run_all.sh
```

It runs the parts below in order: the PIR benchmarks, the Zcash comparison, the native Vega proofs, the end-to-end measurements, the user-study check and the tables. Useful variants:

```bash
./scripts/run_all.sh --heights "20 22" --threads 12   # smaller trees, for a machine with under 512GB of RAM
./scripts/run_all.sh --laptop                         # only the parts that need no AVX512 server
./scripts/run_all.sh --only e2e,tables                # chosen parts: pir zcash vega e2e user-study tables
./scripts/run_all.sh --dry-run                        # print the commands without running them
```

The parts overwrite the result files that are checked in, so `git diff` shows how a run differs from ours. The rest of this section lists the same steps as individual commands.

To reproduce the PIR, ZK and Zcash figures from our paper by hand, run

```bash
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

The appropriate figures and tables will appear in the [scripts](./scripts) folder. Note that this should take roughly 8 hours. The `bench_split` line measures the native Vega proofs (setup, proving and verification per tree height) and needs no AVX512. The client-device proving times in [results](./results/) were recorded with [browser-prover](./browser-prover/) on the devices themselves and are not re-measured by these commands; [scripts/plots/README.md](./scripts/plots/README.md) describes how they enter the tables.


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

These run on a laptop: they need Rust with the `wasm32-unknown-unknown` target, `wasm-pack`, Node 22 or later and Chrome, and no AVX512. The credential tree has height 20.

```bash
cd e2e
npm install
npm run build
node scripts/bench.js --runs 10                                        # end to end, direct
node scripts/bench.js --runs 10 --profile rebuttal                     # 10 Mbit/s, 100 ms round trip
node scripts/bench.js --runs 10 --transport relay                      # through the Oblivious HTTP relay
node scripts/bench.js --runs 10 --transport relay --profile rebuttal
```

Each command writes a JSON file to `e2e/results/` with the median of every stage and the full record of every run. [e2e/README.md](./e2e/README.md) lists the link profiles and options. To turn the results into the CSV files for the plots (`scripts/plots/data/e2e-latency.csv`, `e2e-requests.csv` and `user-study.csv`), run

```bash
python3 scripts/e2e_to_csv.py
```

### User study

```bash
node results/user-study/slow-network-latency.mjs --check
```

recomputes the constrained-link figures from the 23 recorded runs and compares them with the stored file. [results/user-study/README.md](./results/user-study/README.md) describes the data.
