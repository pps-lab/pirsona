# Spiral’s failure bound for the 268 MB parameter set

The default estimator and network search use the original independence heuristic
from `src/independence_heuristic.rs`. It adds homomorphic noise variances and
uses the historical Gaussian secret distribution. The pinned implementation
generates ternary secrets. The table reports single-response model estimates.
The height-28 candidate `(9,12,3,22)` illustrates their practical limitation:
the model estimates about $2^{-55.46}$, yet sparse boundary queries returned
incorrect bytes in repeated tests.

The following shared-noise analysis is available through the separate
`shared_noise_envelope` diagnostic. The worst-case certificate is available
through `log2_query_failure_certificate`.

The revised heuristic uses the pinned implementation's fresh fixed-weight
ternary keys, unsigned gadget digits, and Gaussian innovations in the paper's
width convention. It assumes uniform-radix digits for nonzero masks and
independent centered residuals. These distributional assumptions, including
independent centered modulus-switching residues, are heuristic. The paper's
concrete analysis also invokes an independence heuristic (§5.1 and Remark 2.18);
it is distinct from its worst-case correctness theorems.

The missing shared term arises from the nonzero means of unsigned digits. Let
$J=1+X+\cdots+X^{d-1}$. A conversion digit with maximum $B_c$ contributes a mean
term $(B_c/2)Je$ from a conversion-key error $e$. All GSW columns use the same
conversion key. If one branch in a fold is zero, its difference of unsigned
digits can have mean $\pm B_g/2$, rather than zero. Thus the same error is
convolved with $J$ twice, and weights across columns and folds add *before*
squaring. The old calculation replaced both convolutions with independent
coefficient variance factors, missing this shared $J^2e$ contribution.

The new model keeps the earlier worst-digit white variance as an additional
allowance, plus the shared $J$ and $J^2$ contributions. It bounds their maximum
over the whole response using Fourier inversion, not a separate independent
tail for every correlated coefficient. At the negacyclic roots $\zeta_k$,
$|J(\zeta_k)|=1/|\sin(\pi(2k+1)/(2d))|$ and
$\sum_k|J(\zeta_k)|^2=d^2$. For a white Gaussian innovation of width $\sigma$,

$$
\mathbb E\|He\|_\infty\le
\frac{\sigma}{2\sqrt{2d}}\sum_k|H(\zeta_k)|.
$$

Triangle inequalities account for source reuse, and Gaussian Lipschitz
concentration gives a one-sided tail above this expected global envelope.
These bounds are intentionally weak, but are nontrivial for every old size
preset and reject the previously failing `(9,12,3,22)` candidate. They do not
establish a $2^{-40}$ system failure target for the current presets. They are
**bounds within the stated Gaussian independence model**, not unconditional
guarantees for arbitrary databases. No empirical safety factor is fitted.
See [Spiral §5.1](https://www.cs.utexas.edu/~dwu4/papers/Spiral.pdf#page=23) and
[Gaussian concentration, Eq. (2.56)](https://www.stat.yale.edu/~hz68/680/BookAugust29-2011.pdf#page=53).

The separate unconditional certificate works as follows.

The replacement conditions on every fresh error coefficient having magnitude
at most an integer $b$. Write $d$ for the ring degree and $D(t)$ for $d$ times
the sum of the maximum unsigned gadget digits. Negacyclic convolution then
gives a deterministic error bound; it does not require independence between
digits, errors, reused keys, or rounding residues. An expansion round maps an
error multiplier $R$ to $2R+D(t)$. If the odd GSW columns have multiplier $O$,
conversion bounds the even columns by $E=dO+2D(t_{\rm conv})$. Each fold adds
at most $D(t_{\rm gsw})(E+O)$: the errors in the selector and its complement
cancel into a difference of unsigned digits. Packing adds $nD(t_{\rm conv})$.
The first database multiplication contributes
$2^{\nu_1}d(p/2)R$. Their sum is the response error multiplier $A$.

For $q_1=4p$ and the actual response prime $q_2$, a sufficient decoding
condition is

$$
\frac{q_1}{q}Ab
+\frac{q_1}{q_2}\frac d2
+\frac12
+\frac{q_1}{q}\frac{q\bmod p}{2}<2.
$$

The last three terms cover rounding the first row against a ternary secret,
rounding each lower row, and the floor in the plaintext embedding. The code
checks this strict inequality with checked integer arithmetic. It counts all
fresh setup and query error coefficients and union-bounds their exact sampler
tails using the implemented inclusive integer CDF. The same maximum-coefficient
event covers all response instances, regardless of shared randomness. System
bounds union over TreePIR and KPIR queries; retries do not receive an
independence-based improvement.

If this sufficient condition cannot certify a parameter set, that API's returned
logarithmic upper bound is $0$ (probability at most $1$). This is **not** a
prediction that every retrieval fails. The existing expanded presets currently
receive this trivial bound. Some smaller direct-query configurations can be
certified for every outcome in the sampler's finite support. Unsupported shapes
and arithmetic overflow also fail closed. See `src/response_bounds.rs` for the
implementation and `tests/response_bound_regressions.rs` for retrieval checks.

The remainder of this document preserves the historical analysis for reference.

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
