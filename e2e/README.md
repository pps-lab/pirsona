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

### All four configurations, and the CSV files

`../scripts/run_all.sh --only e2e,tables` (from the repository root: `scripts/run_all.sh`) builds,
runs the unshaped and `rebuttal` profiles both direct and through the relay, and then runs
`scripts/e2e_to_csv.py`, which turns `results/*.json` and the user-study runs into
`scripts/plots/data/e2e-latency.csv`, `e2e-requests.csv` and `user-study.csv`.

## Raw metrics

Besides the page's own results, every client and the server record their stages in the app's
database (`local.db`). `http://localhost:3400/metrics/local/export.ndjson` returns the rows and
`…/demo.json?since=<ISO>&until=<ISO>` the verified runs of a time window, the two inputs of
`../results/user-study/slow-network-latency.mjs`. `node metrics-summary.js rows.ndjson` prints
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
