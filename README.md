# Pirsona: Privacy-Preserving User Presence Verification for the Web

On a computer which already has Rust, Noir (version 1.0.0-beta.5), and npm installed, to run all benchmarks and generate the figures seen in the paper, run:

```bash
export RUSTFLAGS="-C target-cpu=native"
cargo bench --package zk-passkeys --features parallel-query --bench full_protocol
cargo bench --package zk-passkeys --features parallel-query --bench database
(cd benchmarks; npm ci)
python3 ./scripts/full_protocol_to_latex.py --cores "$(nproc)"
```

Note that this should take ~8 hours, and will require a machine with 512 GB of RAM. The python script will automatically handle running the ZK benchmarks and computing the network costs for the protocol. It will also automatically generate some of the key tables from our paper.

The version of Noir + the sha library we use have a bug; it can be fixed by running 
```
python3 ./scripts/full_protocol_to_latex.py --cores "$(nproc)"
sed -i \
    's/let (msg_block) = build_msg_block/let msg_block = build_msg_block/' \
    [folder in which nargo is]/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr
```
(The first line here is just so that Noir first fetches the library so the file that needs to be changed can be changed)

To run partial benchmarks on a smaller machine, set ``PIR_BENCH_HEIGHTS`` (see below) rather than editing the benches; ``database.rs`` still needs its ranges edited at the top of the file.

If Nargo isn't installed, the last line can be replaced with
```bash
python3 ./scripts/full_protocol_to_latex.py --cores "$(nproc)" --precompiled-zk
```

## Server benchmark configuration

Three settings change how fast the server answers a PIR query. None of them
change the protocol, the parameters, or any message on the wire, so the network
costs are identical either way. Leave any of them out and the numbers get worse,
in one case silently.

### `RUSTFLAGS="-C target-cpu=native"`

`spiral-rs` gates its vectorised NTT and polynomial routines behind
`#[cfg(target_feature = "avx2")]`, which is a **compile-time** check. The default
`x86_64-unknown-linux-gnu` target enables only SSE2, so a plain `cargo bench`
takes the scalar fallback on every one of them.

Worth 1.7x on both PIR evaluations at `h = 20`, falling to about 1.1x at
`h = 28` — the gain shrinks as the tree grows because
`multiply_reg_by_database`, which dominates at large `h`, has no vector path at
all. It also cuts client-side public parameter generation by about 1.3x.

Use a named target such as `-C target-cpu=x86-64-v4` instead if the machine that
builds is not the machine that runs.


### `--cores` when generating the tables

Criterion names its groups `full_protocol_h_<height>_c_<cores>`, so
`full_protocol_to_latex.py` has to be told the core count of the machine the
results came from; it defaults to 128. **Getting this wrong is silent** — the
script finds no matching directory and writes a table of empty cells rather than
failing. It warns about a fully blank row, but pass `--cores` and check the
output:

```bash
python3 ./scripts/full_protocol_to_latex.py --cores 384
python3 ./scripts/full_protocol_to_latex.py --cores 384 --criterion-dir /path/to/criterion
```

Use `--pir-only` to refresh the PIR and public-parameter rows while keeping
existing ZK measurements, which avoids re-running the prover.

## Running on AWS cluster:


```bash
sudo yum install git -y
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
sudo yum install npm
sudo yum install gcc
curl -L https://raw.githubusercontent.com/noir-lang/noirup/main/install | bash
source ~/.bashrc
noirup -v 1.0.0-beta.5
source ~/.bashrc

git clone [repo name]
cd zk-passkeys/
git checkout zk_proof
(cd benchmarks; npm ci)

export RUSTFLAGS="-C target-cpu=native"

date
cargo bench --package zk-passkeys --features parallel-query --bench full_protocol
date
cargo bench --package zk-passkeys --features parallel-query --bench database
date
python3 ./scripts/full_protocol_to_latex.py --cores "$(nproc)"
sed -i \
    's/let (msg_block) = build_msg_block/let msg_block = build_msg_block/' \
    /home/ec2-user/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr
python3 ./scripts/full_protocol_to_latex.py --cores "$(nproc)"
```
