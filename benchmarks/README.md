# ZK proof benchmarks

This folder benchmarks the two linked UltraHonk proofs used by the pipelined
Proof of Person protocol. The signature proof can run in parallel with TreePIR;
the accumulator proof runs after the Merkle witness arrives.

## Run

Compile the circuit, install the benchmark dependencies, and run the benchmark:

```bash
cd circuits
nargo compile
cd ../accumulator-circuit
nargo compile
cd ../benchmarks
npm install
npm run benchmark
```

The defaults are three measured iterations and no warmup iterations. Proof
generation is expensive, so start with one iteration on constrained machines:

```bash
npm run benchmark -- --iterations 1
```

Available options:

```text
--iterations N  Number of measured runs for each operation (default: 3)
--warmup N      Number of unmeasured runs for each operation (default: 0)
--prover-threads N    Workers per proving backend (default: up to 8)
--verifier-threads N  Workers per verifier (default: half the CPUs, up to 64)
--height N      Merkle path length; must match the compiled circuit (default: 20)
--signature-circuit PATH    Compiled signature circuit JSON
--accumulator-circuit PATH  Compiled accumulator circuit JSON
--json          Print machine-readable JSON
--help          Show usage
```

Initialization, key generation, test-vector construction, and Merkle-tree
construction are deliberately excluded from timings. In particular, both
verification keys are derived up front and passed to `BarretenbergVerifier`, so
the measured verification region contains only the UltraHonk verifier. Timing
`UltraHonkBackend.verifyProof()` instead would re-derive the verification key
from the circuit bytecode on every call, which costs roughly a second for the
signature circuit and dwarfs the verification itself. The benchmark reports each
operation separately in milliseconds, along with proof size and public-input
count. The proving CRS is downloaded once and cached in `benchmarks/.bb-crs/`.
Proof generation uses at most eight workers. The two proof verifiers run
concurrently and split up to 128 allocated CPUs (64 workers per verifier).
Use the thread options to reduce these values on memory-constrained machines.
Run it on an otherwise idle machine and compare results only when using the same
Noir circuit and dependency versions.
