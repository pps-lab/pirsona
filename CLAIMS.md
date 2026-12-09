# Claims

Every number the paper's evaluation states, where it is stated, the value in this repository
and the part of `scripts/run_all.sh` that produces it. This file is generated
(`make claims-table`) from the list in `scripts/check_claims.py`, which is also what checks
the numbers:

```bash
make claims                   # strict: the stored results against the paper
make claims TOLERANCE=0.25    # after re-running benchmarks on comparable hardware
```

How to read the table:

- **Expected** is the paper's number at the paper's precision, or the bound it states. A value
  passes the strict check if it rounds to that number, or satisfies the bound.
- **Kind** `exact` values do not depend on the machine (message and proof sizes, counts,
  orderings). `timing` values do; with a tolerance, a timing passes within that fraction of
  the expected value.
- **Part** is what produces the data: `pir`, `zcash`, `vega` and `e2e` are parts of
  `scripts/run_all.sh`; `device` values were recorded in browsers on the client devices
  (an Apple M5 Pro and an iPhone 17 Pro, files in `results/`) and are not re-measured by the
  script; `derived` values are arithmetic on the others.
- **Timings are tied to hardware.** The `pir` timings are from an AWS c8i.96xlarge
  (384 vCPU), the insertion and Zcash timings from an m8i.24xlarge; see
  `results/server/README.md`. On other machines expect the same shape, not the same numbers.
  The `e2e` request times on the constrained link are set by the link and carry over.
- "no data yet" marks a claim whose measurement is not in the repository; the check reports
  it as pending.

Sources per part:

- `pir`: `scripts/plots/data/system-*.csv`, `database-maintenance.csv` ← `results/server/`
- `zcash`: `scripts/plots/data/zcash-insertion.csv` ← `results/server/m8i-24x-zcash/`
- `vega`: `scripts/plots/data/zk-results.csv` ← `results/native_vega_results.json`
- `device`: `scripts/plots/data/zk-results.csv` ← `results/*prove_results*`
- `e2e`: `scripts/plots/data/e2e-latency.csv` ← `e2e/results/*.json`
- `derived`: computed from the rows above

| Id | Claim | Where in the paper | Expected | In the artifact | Kind | Part |
|---|---|---|---|---|---|---|
| L-20 | Latency of a presence check at 2^20 credentials | §Evaluation, End-to-End Latency; latency figure | 1.0 s | 0.9579 s | timing | pir |
| L-22 | Latency of a presence check at 2^22 credentials | §Evaluation, End-to-End Latency; latency figure | 1.1 s | 1.138 s | timing | pir |
| L-24 | Latency of a presence check at 2^24 credentials | §Evaluation, End-to-End Latency; latency figure | 1.5 s | 1.534 s | timing | pir |
| L-26 | Latency of a presence check at 2^26 credentials | §Evaluation, End-to-End Latency; latency figure | 2.4 s | 2.36 s | timing | pir |
| L-28 | Latency of a presence check at 2^28 credentials | §Evaluation, End-to-End Latency; latency figure | 4.2 s | 4.168 s | timing | pir |
| L-below-2s | Latency stays below two seconds up to 2^24 credentials | §Evaluation, End-to-End Latency | ≤ 2 s | 1.534 s | timing | pir |
| L-sig-hidden | From 2^22 on, the signature proof finishes before the Merkle-path PIR | §Evaluation, End-to-End Latency | holds | yes | exact | pir |
| K-20 | Latency at 2^20 credentials on 10 Mbit/s, 100 ms, Oblivious HTTP, iPhone proofs | §Evaluation, End-to-End Latency; latency figure on the link | 7.5 s | 7.499 s | timing | pir |
| K-22 | Latency at 2^22 credentials on 10 Mbit/s, 100 ms, Oblivious HTTP, iPhone proofs | §Evaluation, End-to-End Latency; latency figure on the link | 8.6 s | 8.641 s | timing | pir |
| K-24 | Latency at 2^24 credentials on 10 Mbit/s, 100 ms, Oblivious HTTP, iPhone proofs | §Evaluation, End-to-End Latency; latency figure on the link | 9.2 s | 9.18 s | timing | pir |
| K-26 | Latency at 2^26 credentials on 10 Mbit/s, 100 ms, Oblivious HTTP, iPhone proofs | §Evaluation, End-to-End Latency; latency figure on the link | 10.6 s | 10.57 s | timing | pir |
| K-28 | Latency at 2^28 credentials on 10 Mbit/s, 100 ms, Oblivious HTTP, iPhone proofs | §Evaluation, End-to-End Latency; latency figure on the link | 12.6 s | 12.64 s | timing | pir |
| K-sig-hidden | The phone's signature proof finishes before the Merkle-path PIR round | §Evaluation, End-to-End Latency; latency figure on the link | holds | yes | exact | pir |
| K-link-model | Link model (bytes over the link plus one round trip) against the transfers measured through the relay at 2^20 | §Evaluation, End-to-End Latency; latency figure on the link | ≤ 5 % | 3.765 % | timing | derived |
| K-with-interaction-20 | On the link, interaction (10.6 s) overlapping the parameter upload, then the check, at 2^20 | §Evaluation, End-to-End Latency; interaction timeline | 12.3 s | 12.33 s | timing | derived |
| K-with-interaction | On the link, interaction (10.6 s) overlapping the parameter upload, then the check, at 2^28 | §Evaluation, End-to-End Latency | 16.2 s | 16.22 s | timing | derived |
| K-vs-captcha | On the link, faster than an hCaptcha (24.5 s) at 2^28 | §Evaluation, End-to-End Latency | 34 % | 33.8 % | timing | derived |
| N-params-20 | Spiral public parameters at 2^20 | Table: network costs | 6.8 MB | 6.8 MB | exact | pir |
| N-total-20 | Total communication at 2^20 | Table: network costs | 7.7 MB | 7.699 MB | exact | pir |
| N-params-22 | Spiral public parameters at 2^22 | Table: network costs | 7.8 MB | 7.8 MB | exact | pir |
| N-total-22 | Total communication at 2^22 | Table: network costs | 8.7 MB | 8.749 MB | exact | pir |
| N-params-24 | Spiral public parameters at 2^24 | Table: network costs | 7.9 MB | 7.9 MB | exact | pir |
| N-total-24 | Total communication at 2^24 | Table: network costs | 8.9 MB | 8.889 MB | exact | pir |
| N-params-26 | Spiral public parameters at 2^26 | Table: network costs | 8.1 MB | 8.1 MB | exact | pir |
| N-total-26 | Total communication at 2^26 | Table: network costs | 9.6 MB | 9.624 MB | exact | pir |
| N-params-28 | Spiral public parameters at 2^28 | Table: network costs | 8.3 MB | 8.3 MB | exact | pir |
| N-total-28 | Total communication at 2^28 | Table: network costs | 9.9 MB | 9.894 MB | exact | pir |
| N-rest-28 | PIR exchanges and proofs together stay below 1.6 MB at 2^28 | §Evaluation, Communication Cost | ≤ 1.6 MB | 1.594 MB | exact | pir |
| D-insert-20 | Credential insertion at 2^20 | Table: database maintenance | 2.0 ms | 1.996 ms | timing | pir |
| D-insert-22 | Credential insertion at 2^22 | Table: database maintenance | 2.2 ms | 2.23 ms | timing | pir |
| D-insert-24 | Credential insertion at 2^24 | Table: database maintenance | 2.6 ms | 2.554 ms | timing | pir |
| D-insert-26 | Credential insertion at 2^26 | Table: database maintenance | 2.8 ms | 2.793 ms | timing | pir |
| D-insert-28 | Credential insertion at 2^28 | Table: database maintenance; abstract | 3.1 ms | 3.077 ms | timing | pir |
| D-remove-20 | Credential removal at 2^20 | Table: database maintenance | 3.3 ms | 3.32 ms | timing | pir |
| D-remove-22 | Credential removal at 2^22 | Table: database maintenance | 3.6 ms | 3.567 ms | timing | pir |
| D-remove-24 | Credential removal at 2^24 | Table: database maintenance | 3.8 ms | 3.789 ms | timing | pir |
| D-remove-26 | Credential removal at 2^26 | Table: database maintenance | 4.2 ms | 4.25 ms | timing | pir |
| D-remove-28 | Credential removal at 2^28 | Table: database maintenance | 13 ms | 13.44 ms | timing | pir |
| D-rescale-20 | Rescaling to 2^20 | Table: database maintenance | 2.8 s | 2.755 s | timing | pir |
| D-rescale-22 | Rescaling to 2^22 | Table: database maintenance | 12 s | 12.27 s | timing | pir |
| D-rescale-24 | Rescaling to 2^24 | Table: database maintenance | 59 s | 58.52 s | timing | pir |
| D-rescale-26 | Rescaling to 2^26 | Table: database maintenance | 390 s | no data yet | timing | pir |
| D-rescale-28 | Rescaling to 2^28 | Table: database maintenance | 1800 s | no data yet | timing | pir |
| Z-rebuild-19 | Zcash construction: one insertion at 2^19 | §Evaluation, Database Updates | 7.5 s | 7.5 s | timing | zcash |
| Z-rebuild-26 | Zcash construction: one insertion at 2^26 | §Evaluation, Database Updates | 3 min | 3 min | timing | zcash |
| P-acc-laptop-min | Accumulator proof, laptop, smallest tree | §Evaluation, Proof Generation | 127 ms | 127.2 ms | timing | device |
| P-acc-laptop-max | Accumulator proof, laptop, largest tree | §Evaluation, Proof Generation | 140 ms | 140.1 ms | timing | device |
| P-acc-phone-min | Accumulator proof, phone, smallest tree | §Evaluation, Proof Generation | 215 ms | 214.6 ms | timing | device |
| P-acc-phone-max | Accumulator proof, phone, largest tree | §Evaluation, Proof Generation | 295 ms | 295.5 ms | timing | device |
| P-sig-laptop | Signature proof, laptop, mean over tree heights ("approximately 350 ms") | §Evaluation, Proof Generation | 350 ± 3% ms | 353.3 ms | timing | device |
| P-sig-phone-min | Signature proof, phone, fastest height | §Evaluation, Proof Generation | 530 ms | 531.8 ms | timing | device |
| P-sig-phone-max | Signature proof, phone, slowest height | §Evaluation, Proof Generation | 640 ms | 635.4 ms | timing | device |
| P-phone-under-1s | Both proofs on the phone at 2^28 | §Evaluation, Proof Generation | ≤ 1000 ms | 919.9 ms | timing | device |
| P-setup-laptop | Proving-key derivation, laptop | §Evaluation, Proof Generation | 1.1 s | 1.092 s | timing | device |
| P-setup-phone | Proving-key derivation, phone | §Evaluation, Proof Generation | 1.5 s | 1.452 s | timing | device |
| P-verify | Verifying both proofs, slowest height | §Evaluation, Proof Generation | ≤ 45 ms | 42.7 ms | timing | vega |
| P-size | Both proofs together, largest | §Evaluation, Proof Generation; Table: zk | 154 KB | 154 KB | exact | vega |
| X-network | Network time at 2^28 on 80 Mbit/s with 3 round trips of 50 ms | §Evaluation, End-to-End Latency | 1.1 s | 1.139 s | exact | derived |
| X-under-16s | Interaction (10.6 s) + latency + network at 2^28 | §Evaluation, End-to-End Latency | ≤ 16 s | 15.91 s | timing | derived |
| X-vs-captcha | Faster than an hCaptcha (24.5 s) at 2^28 | §Evaluation, End-to-End Latency | 35 % | 35.07 % | timing | derived |
| X-cost-24 | Server cost per request at 2^24 ($18/h, one request at a time) | §Evaluation, End-to-End Latency | ≤ 1 cent | 0.7671 cent | timing | derived |
| X-cost-28 | Server cost per request at 2^28 | §Evaluation, End-to-End Latency | 2 cent | 2.084 cent | timing | derived |
| E-verified-unshaped-direct | All presence checks verify (unshaped link, direct) | End-to-end measurement | holds | yes | exact | e2e |
| E-verified-rebuttal-direct | All presence checks verify (rebuttal link, direct) | End-to-end measurement | holds | yes | exact | e2e |
| E-upload-direct | Parameter upload at 10 Mbit/s, 100 ms (direct) | End-to-end measurement; rebuttal | 5.5 ± 5% s | 5.513 s | timing | e2e |
| E-round1-direct | Keyword-PIR round at 10 Mbit/s, 100 ms (direct) | End-to-end measurement; rebuttal | 0.7 ± 10% s | 0.694 s | timing | e2e |
| E-round2-direct | Merkle-path PIR round at 10 Mbit/s, 100 ms (direct) | End-to-end measurement; rebuttal | 1.1 ± 10% s | 1.143 s | timing | e2e |
| E-verified-unshaped-relay | All presence checks verify (unshaped link, Oblivious HTTP relay) | End-to-end measurement | holds | yes | exact | e2e |
| E-verified-rebuttal-relay | All presence checks verify (rebuttal link, Oblivious HTTP relay) | End-to-end measurement | holds | yes | exact | e2e |
| E-upload-relay | Parameter upload at 10 Mbit/s, 100 ms (Oblivious HTTP relay) | End-to-end measurement; rebuttal | 5.5 ± 5% s | 5.579 s | timing | e2e |
| E-round1-relay | Keyword-PIR round at 10 Mbit/s, 100 ms (Oblivious HTTP relay) | End-to-end measurement; rebuttal | 0.7 ± 10% s | 0.693 s | timing | e2e |
| E-round2-relay | Merkle-path PIR round at 10 Mbit/s, 100 ms (Oblivious HTTP relay) | End-to-end measurement; rebuttal | 1.1 ± 10% s | 1.125 s | timing | e2e |
| E-relay-bytes | Oblivious HTTP adds to the bytes sent | End-to-end measurement; rebuttal | ≤ 1 % | 0.1025 % | exact | e2e |
| E-relay-latency | Oblivious HTTP adds to tap-to-verified, unshaped link, relay on the same machine | End-to-end measurement; rebuttal | ≤ 200 ms | 73 ms | timing | e2e |
| E-after-interaction | Left after a 10.6 s interaction at 10 Mbit/s, 100 ms, through the relay | End-to-end measurement | 3.5 ± 10% s | 3.524 s | timing | e2e |
