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

The credential tree has height 20 (2^20 leaves) by default, as in the deployment; `--height` runs
the whole deployment at 22, 24, 26 or 28 with the parameters of the paper's benchmarks (PIR
service, app server and prover alike, see `pir/README.md`). The PIR service fills the tree with
generated credentials up to 2^height leaves, so a check runs against a full credential set;
`--no-fill` keeps only the registered ones. Memory of the PIR service: about 2 GB at 2^20, 6 at
2^22, 20 at 2^24, 82 at 2^26 and 342 GiB at 2^28.

The proof is split, as in the paper: the signature half starts as soon as the first PIR round has
returned the key, while the second round fetches the Merkle path, and the accumulator half
follows the path. The prover runs on 4 threads (the multithreaded build; the pages are served
cross-origin isolated for it), like the paper's phone measurements; `--prover-threads` changes it.

## Build

Needs Rust with the `wasm32-unknown-unknown` target, `wasm-pack`, Node 22 or later, and Chrome or
Chromium for the runner. The multithreaded prover rebuilds Rust's standard library with atomics,
which needs a nightly toolchain:
`rustup toolchain install nightly-2026-10-01 --component rust-src --target wasm32-unknown-unknown`.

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
path by PIR, proves and submits. Every run is a first visit: bench.js opens it in a new browser
context (an empty HTTP cache and no open connections), so the page, the widget, the prover and the
PIR client are all downloaded again, the same way direct and through the relay. `--warm` runs all
checks in one tab instead, so only the first downloads them. A page opened by hand (or on a phone,
`--external`) cannot clear its cache: there the option *Re-download the prover and PIR wasm every
run* fetches the two wasm files past the cache (`cache: 'reload'`) while the rest stays cached and
the connections stay open between runs, which is close to a first visit but not the same.
`--prompt-ms` keeps the simulated passkey prompt open for that long, so that the parameter upload
overlaps it as it does for a person.

Parameter generation (tap to the start of the upload) therefore starts with downloading the PIR
client: the code chunk, its worker, the glue and the wasm (237 KB), alongside the prover's wasm
(1.5 MB). `scripts/e2e_to_csv.py` reports that part separately (`setup_load_ms`, segment
`net_pir_client`) and counts it as data transfer in `e2e-constrained.csv`; the rest is the key
generation.

To watch it, start the deployment and open the page yourself:

```bash
node scripts/run-local.js      # then http://localhost:3400/bench/e2e
```

### With your own passkey or security key, on this machine

`localhost` is a secure context, so a real authenticator works without HTTPS. Start the
deployment at 2^20 (it fits a laptop) and open the page in Chrome or Safari:

```bash
make local                     # in the repository root (builds e2e/ the first time); then http://localhost:3400/bench/e2e
```

Under *Authenticator* pick *Passkey on this device* (Touch ID, Windows Hello, or a phone through
the browser's QR code) or *Security key (hardware)*, press *Register* and confirm, then *Start*.
Every run waits for you: tap *Use existing* in the widget and confirm with the same
authenticator. The run's time then includes your own interaction, which the software key leaves
out. The server asks for an attestation; an authenticator that gives none (synced passkeys such
as iCloud Keychain or Google Password Manager send format "none") is stored anyway on this
benchmark server, and the page says so: a deployment that requires hardware-backed keys would
refuse it (code `no_attestation`). The registration's attestation format is kept in the results
(`config.realKey`).

### On a phone (HTTPS)

Safari on a phone needs HTTPS for WebCrypto and passkeys. On a machine the phone can reach (for
2^26 and 2^28 a large instance: about 100 and 400 GB of memory), with ports 80 and 443 open and
[Caddy](https://caddyserver.com) installed, use a hostname that points at it; without DNS,
`<ip with dashes>.sslip.io` does (e.g. `203-0-113-7.sslip.io`):

```bash
node scripts/suite.js --external --device iphone17pro-safari --public-host 203-0-113-7.sslip.io
caddy run --config Caddyfile.local          # in e2e/, in a second terminal
```

(`make phone HOST=203-0-113-7.sslip.io` from the repository root runs the first line.) Then open
`https://suite.203-0-113-7.sslip.io` on the phone and press **Start**. That is the only step on
the phone: the suite runs every series the figures use, 2^20, 2^22, 2^24, 2^26 and 2^28 through
the Oblivious HTTP relay on the constrained link (`rebuttal`), and 2^28 also direct, 10 runs
each. For every series the server starts the deployment at that height (2^26 and 2^28 take a few
minutes), the suite page opens the benchmark page, which runs the checks and sends its results
back, and returns to the suite page. A 5 s pause between runs and a 30 s cooldown between series
keep the phone from heat throttling (`--pause-ms`, `--cooldown-s`). The page asks the phone to
keep its screen on; keep Safari in front and the phone on power, and set Auto-Lock to Never if
the screen still turns off. The results land in `results/iphone17pro-safari/h<height>-rebuttal-
<transport>.json` as each series ends; the suite page shows each series' median. Fewer heights:
`--heights 20,22` (`SERIES=--heights\ 20,22` with make); exact series: `--series 28:relay,28:direct`;
`--skip-existing` resumes after an interruption. `node scripts/suite.js --help` lists the rest.
Without `--external` the suite runs the same series in this machine's headless Chrome.

One series by hand:

```bash
node scripts/bench.js --external --device iphone17pro-safari --height 28 \
  --profile rebuttal --transport relay --runs 10 --public-host 203-0-113-7.sslip.io
```

`bench.js --external` starts the deployment, writes `Caddyfile.local` (HTTPS for the host,
`pir.` and `relay.` subdomains, in front of the shaped link) and prints the page's address. Open
it on the phone: the runs start by themselves, and the page sends its results to the server,
where `bench.js` writes them to `results/iphone17pro-safari/h28-rebuttal-relay.json`. Name the
device with `--device` (model and browser). `--authenticator platform` uses the phone's own
passkey instead of the software key (register it on the page first; every run then waits for
your Face ID). The link profile shapes the server's side; the phone's own network adds its round
trip, so use a Wi-Fi network close to the server's region and keep it the same across series.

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

### Results

`bench.js` writes `results/<device>/h<height>-<profile>-<transport>.json`, by default with device
`laptop-chrome`. Each file has the summary (median per stage, per request: time, the server's own
time from Server-Timing, bytes), the configuration, and every run with its stages, requests and
metric rows. `results/<profile>-<transport>.json` are earlier series at 2^20 on the laptop, with
the whole proof after both PIR rounds; a series in the new layout supersedes them.

### All four configurations, the figure and the numbers for the text

From the repository root, `scripts/run_all.sh --only e2e,tables,figures` builds, runs the
unshaped and `rebuttal` profiles both direct and through the relay, and post-processes the
results with `scripts/e2e_to_csv.py`. That writes, in `scripts/plots/data/`:

| File | Content |
|---|---|
| `e2e-latency.csv` | One row per device, height, profile and transport: the median of every stage, the server's time and bytes per request |
| `e2e-segments.csv` | The same rows as the segments the latency figures stack: parameter generation and upload, each PIR round as query transfer / server / response transfer, the two proof halves, proof transfer and verification (seconds) |
| `e2e-requests.csv` | One row per series and request: median time, server time and bytes |
| `e2e-constrained.csv` | The constrained link (10 Mbit/s, 100 ms) for one device and height, direct and relayed, as computation and data transfer (seconds): the data of `scripts/plots/figure-e2e-constrained.tex` |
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

**TODO: measure the phone series at every height, and the link series interleaved.** The
deployment now runs at heights 20 to 28 with the split proof, and a measured series
`results/iphone17pro-safari/h<H>-rebuttal-relay.json` replaces the model in the link latency
figure at its height (`system-latency-link.csv`, column `source`). Still to do: the phone series
at 20, 22 and 24 (a laptop-sized server), 26 and 28 (a large instance, about 100 and 400 GB of
memory), each on the phone over HTTPS as above; and the direct and relayed series at 2^28 with
the runs alternating between the two.

Direct and relayed computation now agree (2^20, 10 Mbit/s and 100 ms, laptop: 1.87 against
1.84 s; parameter generation after the PIR client's download 0.23 s on both). The earlier gap
(parameter generation 1.03 against 0.80 s) was network time, not computation: all runs shared one
tab, so connections and the CORS preflight cache carried over between runs, and on the direct path
the widget's API calls took the open HTTP/1.1 connections at the tap, so the PIR code chunk waited
for a new connection (one more round trip) and the PIR wasm then shared the downlink with the
prover's. With a new browser context per run that is the same on both paths. What remains is real
for a first visit and counts as data transfer: the direct path is about 0.5 s slower because every
PIR endpoint on the PIR service's origin needs its own CORS preflight (one round trip each for the
parameters and both rounds; the relay has a single URL, preflighted with `/config` before the
tap), and the proof submission opens a new connection after the upload.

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
