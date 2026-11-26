# Spiral’s failure bound for the 268 MB parameter set

Spiral §5.1 sets a per-query correctness target of $2^{-40}$, and this project’s 268 MB preset matches the authors’ published **SpiralPack** configuration for $2^{20}$ records of 256 bytes. **Most of the gap comes from the response modulus $q_2$.** A smaller part comes from how our estimator bounds noise before modulus switching. [Spiral paper, §5.1](https://eprint.iacr.org/2022/368.pdf) · [Authors’ parameter table](https://github.com/menonsamir/spiral/blob/main/all_parameter_choices.txt#L673-L686) · [Project preset](src/spiral_db_utils.rs#L125)

I recalculated the whole-response bound, changing one input at a time. The noise column is the log₂ of the squared noise width before modulus switching.

| Calculation | Noise | $q_2$ | log₂ failure bound |
|---|---:|---:|---:|
| Published noise, first search-grid value meeting the target | 87.6294 | ≈912,838 | **−41.04** |
| Published noise, actual runtime modulus | 87.6294 | 786,433 | **−35.53** |
| Local noise estimate, actual runtime modulus | 87.7149 | 786,433 | **−33.75** |

**Why the modulus changes.** The authors’ search tests candidate moduli in 0.1-bit increments, then saves only the bit count rounded up. Using the published noise value, the first passing candidate is $2^{19.8}$, which gets recorded as **20 bits**. Both the original C++ implementation and `spiral-rs` 0.2.0 map that setting to the prime **786,433**. The modulus-switching noise term scales as $1/q_2^2$, so substituting the runtime prime alone costs about **5.51 bits** in the failure bound. The first row is a reconstruction from the published noise value and search grid. [Parameter search](https://github.com/menonsamir/spiral/blob/main/generate_all_schemes.py#L248-L268) · [Bit-count rounding](https://github.com/menonsamir/spiral/blob/main/generate_all_schemes.py#L397-L406) · [C++ modulus table](https://github.com/menonsamir/spiral/blob/main/include/values.h#L67-L79) · [Rust modulus table](https://docs.rs/spiral-rs/0.2.0/src/spiral_rs/params.rs.html#8-46)

**Why the local estimate changes further.** Our estimator recomputes noise using the crate’s unsigned gadget digits, expansion rounds, and bounded dense Gaussian secret. Together those choices give a **6.1% larger squared noise width** than the value in the authors’ table. At the same runtime prime, that accounts for the remaining **1.78 bits**. [Local estimator](src/noise_estimates.rs#L67)

So even substituting the authors’ published noise estimate into the runtime calculation gives $2^{-35.53}$. The $2^{-33.75}$ result is our model-based upper bound for the running configuration. The actual failure rate could still be below $2^{-40}$.
