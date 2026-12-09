# End-to-end deployment and benchmark

A complete presence check as a visitor's browser runs it: the widget signs a fresh challenge,
retrieves its public key and Merkle witness in two PIR rounds, proves in the browser, and the
server verifies the proof. This folder holds the deployment the end-to-end, constrained-link and
Oblivious HTTP measurements were taken with, cut down to what a presence check needs, and a
runner that repeats those measurements on one machine.

| | |
|---|---|
| `server.js` | The app server: sessions, challenges, proof verification, the credential Merkle tree. |
| `pir/` | The PIR service (Rust): keyword PIR, then TreePIR, on Spiral. `pir/README.md` describes the protocol and how it differs from the research prototype in `../src`. |
| `widget/` | The browser client (TypeScript): the widget and the benchmark page. |
| `public/` | `bench-e2e.html` (the benchmark page), `widget.html` (the iframe it loads) and the two workers. |
| `ohttp.js`, `scripts/dev-ohttp-relay.js` | The Oblivious HTTP gateway (RFC 9458) and a local stand-in for the relay. |
| `metrics*.js` | Latency instrumentation: each client and the server record every stage of a check. |
| `scripts/run-local.js`, `scripts/bench.js` | Start everything locally; run the benchmark in headless Chrome. |
| `scripts/link-shaper.js` | The constrained link: a rate-limiting, delaying proxy in front of the services. |
| `vega` | Link to the `../vega` submodule (prover and verifier). |

The credential tree has height 20 (2^20 leaves), as in the deployment. The larger trees of the
paper's scaling figures are measured by the benchmarks in the repository root.

## Build

Needs Rust with the `wasm32-unknown-unknown` target, `wasm-pack`, Node 22 or later, and Chrome or
Chromium for the runner.

```bash
cd e2e
npm install
npm run build        # Vega and PIR wasm, the PIR server, the widget (about 5 minutes)
```

## Run

```bash
node scripts/bench.js --runs 10
```

This starts the PIR service, the app server and the relay on local ports (3400, 8480, 3401), opens the benchmark
page in headless Chrome, runs 10 presence checks and writes `results/unshaped-direct.json`: a
summary (median per stage) followed by every run with its stages, requests and downloads.

Each run creates a session, loads a fresh widget, signs with a software P-256 key in place of the
passkey prompt (a real WebAuthn assertion, without a person at the sensor), retrieves the key and
path by PIR, proves and submits. By default the prover and PIR wasm are downloaded again on every
run, like a first visit (`--warm` keeps them cached). `--prompt-ms` keeps the simulated passkey
prompt open for that long, so that the parameter upload overlaps it as it does for a person.

To watch it, start the deployment and open the page yourself:

```bash
node scripts/run-local.js      # then http://localhost:3400/bench/e2e
```

### Constrained link

```bash
node scripts/bench.js --runs 10 --profile rebuttal     # 10 Mbit/s up and down, 100 ms round trip
node scripts/bench.js --runs 10 --up 5 --down 20 --rtt 80
```

| Profile | Up / down (Mbit/s) | Round trip |
|---|---|---|
| `unshaped` (default) | none | none |
| `paper` | 80 / 80 | 50 ms |
| `fixed` | 50 / 50 | 50 ms |
| `mobile` | 13.5 / 13.5 | 50 ms |
| `rebuttal` | 10 / 10 | 100 ms |
| `slow` | 5 / 5 | 50 ms |

The link is a shaping proxy between the browser and the three services
(`scripts/link-shaper.js`): everything the browser sends shares one uplink and everything it
receives one downlink, each with a throughput cap, and half the round-trip time is added in each
direction. It needs no privileges and no second machine, and it works for any browser:

```bash
node scripts/run-local.js --profile rebuttal     # then http://localhost:3400/bench/e2e
```

The measurements reported for the 10 Mbit/s link were taken with Chrome's DevTools network
throttling (Network panel, custom profile) against the unshaped deployment, which is the other
way to constrain the link when opening the page by hand. The runner does not use it: driven
through the DevTools protocol, Chrome 158 shapes downloads and small uploads correctly but stalls
on uploads of several hundred kilobytes, and a presence check uploads 6.75 MB of PIR parameters.
On this link the proxy reproduces the reported request times: 5.5 s for the parameter upload,
0.75 s and 1.15 s for the two PIR rounds.

### Oblivious HTTP

```bash
node scripts/bench.js --runs 10 --transport relay
node scripts/bench.js --runs 10 --transport relay --profile rebuttal
```

With `--transport relay` the widget encrypts every request to the gateway's key (HPKE, Binary
HTTP) and sends it to the relay, which forwards it to the gateway in the app server; the PIR
rounds go the same way. The result lists every relayed call with its bytes each way and the time
to send it, wait and receive the answer. Comparing with `--transport direct` on the same link
gives the overhead of the encapsulation and the extra hop.

The local relay runs on the same machine, so it adds the encapsulation and one more connection
but no network distance. To measure through a relay elsewhere, put this machine's gateway
(`/ohttp/gateway`) behind it and pass `--relay-url`; `run-local.js` prints the secret the relay
must send in `X-Relay-Secret`.

### All four configurations, the figure and the numbers for the text

From the repository root, `scripts/run_all.sh --only e2e,tables,figures` builds, runs the
unshaped and `rebuttal` profiles both direct and through the relay, and post-processes the
results with `scripts/e2e_to_csv.py`. That writes, in `scripts/plots/data/`:

| File | Content |
|---|---|
| `e2e-latency.csv` | One row per profile and transport: the median of every stage, bytes sent and received |
| `e2e-requests.csv` | One row per profile, transport and request: median time and bytes |
| `e2e-constrained.csv` | The constrained link (10 Mbit/s, 100 ms), in seconds: the data of `scripts/plots/figure-e2e-constrained.tex` |
| `e2e-numbers.tex` | One LaTeX macro per reported number (`\eeUnshapedRelayTotal`, …), for the text; the unshaped runs are reported this way and have no figure |

**User interaction.** The benchmark's software passkey answers at once, so a measured run does
everything after the tap: it generates the Spiral parameters, uploads them, runs the two PIR
rounds, proves and submits. The parameters do not depend on the query, so a deployment prepares
and uploads them while the user is busy with the authenticator. That overlap is added in
post-processing, not measured: for an interaction of 10.6 s (the mean WebAuthn ceremony in
Whalen et al., the paper's interaction time), the time left after the user confirms is

    tap-to-verified − min(10.6 s, time from the tap to the end of the parameter upload)

per run, then the median (`after_interaction_ms`; `--interaction-ms` changes the 10.6 s). To
measure the overlap instead, give the software passkey a delay with `--prompt-ms`.

Every result file records where it was measured in `environment`: date, commit, browser and
Node versions, operating system, CPU, cores and memory.

**TODO: rerun the constrained-link series interleaved, and at 2^28.** In the stored runs
(`results/rebuttal-{direct,relay}.json`) the direct series has 0.45 s more computation than the
relay series: parameter generation (tap to upload start) takes 1.06 s against 0.75 s, and the proof
submission 0.58 s against 0.47 s, consistently over all runs, while the PIR rounds and the proof agree
within 20 ms. Both stages do the same work on either path, and parameter generation happens before
anything is sent, so the relay cannot explain it; the two series most likely ran with the machine
in a different state. Rerun both with the runs alternating between direct and relay (or several
short series of each, alternating) and regenerate `e2e-constrained.csv`.
Run them at 2^28 credentials as well as 2^20: the paper's link latency figure is at 2^28,
and this comparison so far only exists for the deployment's tree of height 20. That needs the
services built for a height-28 tree and a machine with the memory of the benchmark box.

## Raw metrics

Besides the page's own results, every client and the server record their stages in the app's
database (`local.db`). `http://localhost:3400/metrics/local/export.ndjson` returns the rows and
`…/demo.json?since=<ISO>&until=<ISO>` the verified runs of a time window. `node metrics-summary.js rows.ndjson` prints
percentile tables per client, stage and route.

## Tests

```bash
npm run test:ohttp && npm run test:bhttp && npm run test:metrics && npm run test:metrics-timeline
(cd pir && cargo test --workspace --features pop-pir/server)
PIR_E2E=1 npm run test:pir      # both PIR rounds and a proof against the real service
```

## What is not here

The deployment also served a phone handoff, an iOS App Clip client and Android hardware
attestation. Those clients and their server routes are not part of this artifact; the widget
still contains the code paths that offer them, which the benchmark never takes.
