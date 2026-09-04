# Pirsona: Privacy-Preserving User Presence Verification for the Web

On a computer which already has Rust, Noir, and npm installed, to run all benchmarks and generate the figures seen in the paper, run:

```bash
export RUSTFLAGS="-C target-cpu=native"
cargo bench --package zk-passkeys --features parallel-query --bench full_protocol
cargo bench --package zk-passkeys --features parallel-query --bench database
(cd benchmarks; npm ci)
python3 ./scripts/full_protocol_to_latex.py --cores "$(nproc)"
```

Note that this should take ~8 hours, and will require a machine with 512 GB of RAM. The python script will automatically handle running the ZK benchmarks and computing the network costs for the protocol.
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

### `--features parallel-query`

`spiral_rs::server::process_query` parallelises only over `params.instances`,
which is `1` for every parameter set in `spiral_db_utils`. One sub-database query
therefore runs on a single core, and since KPIR fans out over 11 sub-databases
and TreePIR over `height`, a request uses at most 11 or `height` cores no matter
how large the machine is.

This feature swaps in `src/parallel_query.rs`, which returns byte-identical
responses but also parallelises the `n*n` trial loop, the first-dimension
multiply and the folding tree. On 384 vCPUs at `h = 28` it is worth 7.8x on the
KPIR evaluation and 4.3x on TreePIR; below `h = 22` it makes little difference,
because there is not enough serial work to spread.

The equivalence against upstream is asserted in
`src/parallel_query.rs`'s tests:

```bash
cargo test --features parallel-query --lib parallel_query
cargo test --features parallel-query --lib parallel_query -- --ignored  # adds h=26, allocates 2.1 GB
```

### `PIR_BENCH_HEIGHTS`

`full_protocol` builds a database for every height in its list before Criterion's
name filter applies, so a filter alone does not save you the memory or the time.
Restrict the list instead:

```bash
PIR_BENCH_HEIGHTS=24,26 cargo bench --package zk-passkeys --features parallel-query --bench full_protocol
```

Defaults to `20,22,24,26,28`. `h = 28` peaks at about 330 GB resident.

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

Connecting:
```bash
ssh -i "Boyan Pirsona Testing.pem" ec2-user@ec2-18-223-32-90.us-east-2.compute.amazonaws.com
```


```bash
sudo yum install git -y
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
sudo yum install npm
sudo yum install gcc
curl -L https://raw.githubusercontent.com/noir-lang/noirup/main/install | bash
source ~/.bashrc
noirup -v 1.0.0-beta.5
source ~/.bashrc

git clone https://github.com/pps-lab/zk-passkeys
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
date
python3 ./scripts/full_protocol_to_latex.py --cores "$(nproc)"
```

Copying results. From my local terminal in Downloads folder:
```sh
MACHINE=ec2-user@ec2-18-223-32-90.us-east-2.compute.amazonaws.com
FOLDER=c8i-96x
mkdir ./$FOLDER
scp -r -i "Boyan Pirsona Testing.pem" $MACHINE:~/zk-passkeys/target/criterion ./$FOLDER/criterion
scp -r -i "Boyan Pirsona Testing.pem" $MACHINE:~/zk-passkeys/scripts ./$FOLDER/scripts
```



## Future Optimizations:

- Stop re-initializing memory to 0 in make_db_with_hashes, and make it so comparing databases only compares the hashes that have actually been set
- Instead of hashes, store raw public keys in Merkle leaves. Update ZK circuit to have one fewer hash.

## High-level description

For now just ask me (Boyan), or see [intro presentation](https://docs.google.com/presentation/d/18ryxeKsO_EQYx3ZTe3tkHtVp1FkdR9TCyd3kmgLw_QQ/edit)




<!-- ## TODOs

Write more documentation about what's going on here, as it's finished.

### ZK
- Write some Noir code just to see how it works?
- Figure out how to write an ECDSA signature checker
 - Find an ECDSA library
 - Make a test suite
 - Test some Noir code
 - Find something more optimized than Noir?
- Same as above for SHA256


### Passkeys / Browser Things

- Examine how calling passkeys API works.
- Check if there are other possibilities for accessing the hardware enclave

### Protocol

- Finish intro slides
- Specify all key protocol functions/handoffs in Rust -->


### Resources
(for Boyan so he doesn't forget)

- [Rust Benchmarking](https://www.compilenrun.com/docs/language/rust/rust-testing/rust-benchmark-tests/)
- [Comparison of PIR Schemes](https://github.com/0xalizk/PIR-Eng-Notes/blob/main/research/Group.1a.Stateless.Client.Stateful.Server/whispir_2024/WhisPIR_2024_notes.md#toc)