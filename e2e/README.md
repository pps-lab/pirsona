# End to end: the complete system and its benchmark

A complete presence check as a visitor's browser runs it: the widget signs a fresh challenge,
retrieves its public key and Merkle witness in two PIR rounds, proves in the browser, and the
server verifies the proof. This folder holds everything a presence check needs, and a runner that
repeats the end-to-end, constrained-link and Oblivious HTTP measurements: on one machine, or with
the system on a server and the browser on your laptop (`make server REMOTE=...`, as the artifact's
step 2 does) or your phone (`make phone REMOTE=...`, step 3).

| | |
|---|---|
| `server.js` | The app server (Node.js): sessions, challenges, registration, proof verification, the credential Merkle tree. Proofs are verified in a worker thread (`vega-verifier-worker.js`) by the native Vega verifier (`vega/node`, built by `npm run build:vega-native`); `VEGA_VERIFIER=wasm` uses the wasm build instead. |
| `credentials.js` | The registered credentials, in memory and saved to `credentials.json`. |
| `pir/` | The PIR service (Rust): keyword PIR, then TreePIR, on Spiral. See [The PIR service](#the-pir-service). |
| `pir-sync.js` | Pushes credential changes from the app server to the PIR service. |
| `widget/` | The browser client (TypeScript): the widget and the benchmark page. `widget/src/metrics.ts` records the time of every stage in the page; the benchmark reads its results from there. |
| `public/` | `bench-e2e.html` (the benchmark page), `widget.html` (the iframe it loads) and the two workers (prover, PIR client). |
| `ohttp.js`, `scripts/dev-ohttp-relay.js` | The Oblivious HTTP gateway (RFC 9458) and a local stand-in for the relay. |
| `scripts/run-local.js`, `scripts/bench.js`, `scripts/suite.js` | Start the system (on this machine, or on a server with `--public-host`); run the benchmark in headless Chrome, against that or a deployment elsewhere (`--url`); run every series on a phone. |
| `scripts/link-shaper.js` | The constrained link: a rate-limiting, delaying proxy in front of the services. |
| `vega` | Link to the `../vega` submodule (prover and verifier). |

The credential tree has height 20 (2^20 leaves) by default; `--height` runs the whole system at
22, 24, 26 or 28 with the parameters of the paper's benchmarks (PIR service, app server and prover
alike). The PIR service fills the tree: next to the registered credentials it adds generated ones
on every other leaf, so a check runs against 2^height credentials, as in the paper's measurements;
`--no-fill` keeps only the registered ones ([Credential population](#credential-population)).

The proof is split, as in the paper: the signature half starts as soon as the first PIR round has
returned the key, while the second round fetches the Merkle path, and the accumulator half
follows the path. The prover runs on 8 threads on a laptop and on 4 on a phone (the multithreaded
build; the pages are served cross-origin isolated for it), like the paper's measurements;
`--prover-threads` changes it.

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

This starts the PIR service, the app server and the relay on local ports (3400, 8480, 3401; the
browser reaches the PIR service under the app's own address, see
[Where the browser finds the PIR service](#where-the-browser-finds-the-pir-service)), opens the benchmark
page in headless Chrome, runs 10 presence checks and writes `results/laptop-chrome/h20-unshaped-direct.json`: a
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

To watch it, start the system and open the page yourself:

```bash
node scripts/run-local.js      # then http://localhost:3400/bench/e2e
```

### With your own passkey or security key

`localhost` is a secure context, so a real authenticator works without HTTPS. Start the
system at 2^20 (it fits a laptop) and open the page in Chrome or Safari:

```bash
make local                     # in the repository root (builds e2e/ the first time); then http://localhost:3400/bench/e2e
```

Under *Authenticator* pick *Passkey on this device* (Touch ID, Windows Hello, or a phone through
the browser's QR code) or *Security key (hardware)*, press *Register* and confirm, then *Start*.
Every run waits for you: tap *Use existing* in the widget and confirm with the same
authenticator. The run's time then includes your own interaction, which the software key leaves
out. The server asks for an attestation; an authenticator that gives none (synced passkeys such
as iCloud Keychain or Google Password Manager send format "none") is stored anyway on this
benchmark server, and the page says so: a server that requires hardware-backed keys would
refuse it (code `no_attestation`). The registered credentials are kept in `credentials.json`, so
the passkey still works after a restart; delete the file to start from an empty set. The registration's attestation format is kept in the results
(`config.realKey`).

### On a phone

Safari on a phone needs HTTPS for WebCrypto and passkeys. On a machine the phone can reach (for
2^26 and 2^28 a large instance: about 100 and 400 GB of memory), with ports 80 and 443 open and
[Caddy](https://caddyserver.com) installed, use a hostname that points at it; without DNS,
`<ip with dashes>.sslip.io` does (e.g. `203-0-113-7.sslip.io`):

```bash
node scripts/suite.js --external --device iphone17pro-safari --public-host 203-0-113-7.sslip.io
```

(`make phone HOST=203-0-113-7.sslip.io` from the repository root runs the same; from your own
checkout, `make phone REMOTE=ubuntu@<address>` sets the server up over SSH, starts this there,
prints the address for the phone and fetches the results back, `../scripts/remote_phone.sh`.) The suite starts
Caddy itself, which gets the certificates from Let's Encrypt; with `--no-caddy` you run
`caddy run --config Caddyfile.local` in a second terminal instead. The repository's
[README](../README.md#3-phone) has the whole procedure on a fresh server. Then open
`https://suite.203-0-113-7.sslip.io` on the phone and press **Start**. That is the only step on
the phone: the suite runs every series the figures use. First the proofs alone at every height
([below](#the-proofs-alone)), then presence checks at 2^20, 2^22, 2^24, 2^26 and 2^28 through
the Oblivious HTTP relay on the constrained link (`constrained`), and 2^28 also direct, 10 runs
each. For every series the server starts the system at that height (2^26 and 2^28 take a few
minutes), the suite page opens the benchmark page, which runs the checks and sends its results
back, and returns to the suite page. A 5 s pause between runs and a 30 s cooldown between series
keep the phone from heat throttling (`--pause-ms`, `--cooldown-s`). The page asks the phone to
keep its screen on; keep Safari in front and the phone on power, and set Auto-Lock to Never if
the screen still turns off. The results land in `results/iphone17pro-safari/h<height>-constrained-
<transport>.json` as each series ends; the suite page shows each series' median. Fewer heights:
`--heights 20,22` (`SERIES=--heights\ 20,22` with make); exact series: `--series 28:relay,28:direct`;
`--skip-existing` resumes after an interruption, and `--from 26` (or `--from 28:direct`,
`--from proofs`) starts further down the list. `node scripts/suite.js --help` lists the rest.
Without `--external` the suite runs the same series in this machine's headless Chrome.

One series by hand:

```bash
node scripts/bench.js --external --device iphone17pro-safari --height 28 \
  --profile constrained --transport relay --runs 10 --public-host 203-0-113-7.sslip.io
```

`bench.js --external` starts the system, writes `Caddyfile.local` (HTTPS for the host,
`pir.` and `relay.` subdomains, in front of the shaped link) and prints the page's address. Open
it on the phone: the runs start by themselves, and the page sends its results to the server,
where `bench.js` writes them to `results/iphone17pro-safari/h28-constrained-relay.json`. Name the
device with `--device` (model and browser). `--authenticator platform` uses the phone's own
passkey instead of the software key (register it on the page first; every run then waits for
your Face ID). The link profile shapes the server's side; the phone's own network adds its round
trip, so use a Wi-Fi network close to the server's region and keep it the same across series.

### Constrained link

```bash
node scripts/bench.js --runs 10 --profile constrained     # 10 Mbit/s up and down, 100 ms round trip
node scripts/bench.js --runs 10 --up 5 --down 20 --rtt 80
```

| Profile | Up / down (Mbit/s) | Round trip |
|---|---|---|
| `unshaped` (default) | none | none |
| `paper` | 80 / 80 | 50 ms |
| `fixed` | 50 / 50 | 50 ms |
| `mobile` | 13.5 / 13.5 | 50 ms |
| `constrained` | 10 / 10 | 100 ms |
| `slow` | 5 / 5 | 50 ms |

The link is a shaping proxy between the browser and the three services
(`scripts/link-shaper.js`): everything the browser sends shares one uplink and everything it
receives one downlink, each with a throughput cap, and half the round-trip time is added in each
direction. It needs no privileges and no second machine, and it works for any browser:

```bash
node scripts/run-local.js --profile constrained     # then http://localhost:3400/bench/e2e
```

Chrome's DevTools network throttling (Network panel, custom profile) against the unshaped system
is the other way to constrain the link when opening the page by hand. The runner does not use it: driven
through the DevTools protocol, Chrome 158 shapes downloads and small uploads correctly but stalls
on uploads of several hundred kilobytes, and a presence check uploads 6.75 MB of PIR parameters.
On this link the proxy reproduces the reported request times: 5.5 s for the parameter upload,
0.75 s and 1.15 s for the two PIR rounds.

### Oblivious HTTP

```bash
node scripts/bench.js --runs 10 --transport relay
node scripts/bench.js --runs 10 --transport relay --profile constrained
```

With `--transport relay` the widget encrypts every request to the gateway's key (HPKE, Binary
HTTP) and sends it to the relay, which forwards it to the gateway in the app server; the PIR
rounds go the same way. The result lists every relayed call with its bytes each way and the time
to send it, wait and receive the answer. Comparing with `--transport direct` on the same link
gives the overhead of the encapsulation and the extra hop.

The local relay runs on the same machine as the gateway. Between the two is a hop of its own:
20 ms of round trip and no throughput cap, for a relay run by another party close to the server
(`--relay-rtt MS` changes it, `--relay-rtt 0` removes it; a second `link-shaper.js` proxy on the
app's port plus 200). Every relayed request pays it once, on top of the browser's link to the
relay, and a relayed series records it as `relayHop`. To measure through a relay elsewhere, put
this machine's gateway (`/ohttp/gateway`) behind it and pass `--relay-url`; `run-local.js` prints
the secret the relay must send in `X-Relay-Secret`.

### Results

`bench.js` writes `results/<device>/h<height>-<profile>-<transport>.json`, by default with device
`laptop-chrome`. Each file has the summary (median per stage, per request: time, the server's own
time from Server-Timing, bytes), the configuration (`deployment`: this machine, or the server
given with `--url`), and every run with its stages, requests and the widget's timing rows.

### All four configurations, the figure and the numbers for the text

From the repository root, `make server REMOTE=ubuntu@<address> SKIP=pir,database,zcash` runs the
unshaped and `constrained` profiles both direct and through the relay at 2^20, with the system on
that server and headless Chrome on this machine: for each series the server starts
`scripts/run-local.js --profile <profile> --public-host <address>.sslip.io` behind Caddy, and
`scripts/bench.js --url https://<address>.sslip.io` drives Chrome here
([scripts/remote_server.sh](../scripts/remote_server.sh)). The link is shaped on the server, so the
real network between the two comes on top. `scripts/run_all.sh --only e2e,tables,figures` runs the
same series with everything on this machine instead. Either way, `scripts/e2e_to_csv.py` then
writes, in `scripts/plots/data/`:

| File | Content |
|---|---|
| `e2e-latency.csv` | One row per device, height, profile and transport: the median of every stage, the server's time and bytes per request |
| `e2e-constrained.csv` | The constrained link (10 Mbit/s, 100 ms) for one device and height, direct and relayed, as computation and data transfer (seconds): the data of `scripts/plots/figure-e2e-constrained.tex` |
| `e2e-numbers.tex` | One LaTeX macro per reported number (`\eeUnshapedRelayTotal`, …), for the text; the unshaped runs are reported this way and have no figure |
| `eval-numbers.tex` | The numbers the paper's text uses (`scripts/numbers_to_tex.py`, from the files above and the other plot data): the latency on the link from the phone's series, what the relay adds in bytes and time (`\evalOhttp…`), the cost per request; see `scripts/plots/README.md` |

**User interaction.** The benchmark's software passkey answers at once, so a measured run does
everything after the tap: it generates the Spiral parameters, uploads them, runs the two PIR
rounds, proves and submits. The parameters do not depend on the query, so the widget prepares
and uploads them while the user is busy with the authenticator. That overlap is added in
post-processing, not measured: for an interaction of 10.6 s (the mean WebAuthn ceremony in
Whalen et al., the paper's interaction time), the time left after the user confirms is

    tap-to-verified − min(10.6 s, time from the tap to the end of the parameter upload)

per run, then the median (`after_interaction_ms`; `--interaction-ms` changes the 10.6 s). To
measure the overlap instead, give the software passkey a delay with `--prompt-ms`.

Every result file records where it was measured in `environment`: date, commit, browser and
Node versions, operating system, CPU, cores and memory.

The link latency figure of the paper is drawn from the phone's series
`results/<device>/h<H>-constrained-relay.json` (`system-latency-link-phone.csv`), and the
direct-against-relay figure from its direct and relayed series at 2^28 (`make phone`).

Direct and relayed computation now agree (2^20, 10 Mbit/s and 100 ms, laptop: 1.87 against
1.84 s; parameter generation after the PIR client's download 0.23 s on both). The earlier gap
(parameter generation 1.03 against 0.80 s) was network time, not computation: all runs shared one
tab, so connections and the CORS preflight cache carried over between runs, and on the direct path
the widget's API calls took the open HTTP/1.1 connections at the tap, so the PIR code chunk waited
for a new connection (one more round trip) and the PIR wasm then shared the downlink with the
prover's. With a new browser context per run that is the same on both paths. What then remained,
the direct path about 0.5 s slower than the relay, was the PIR service's own origin: a CORS
preflight before each of its three requests, a second connection, and a reconnect for the proof
after the app server had closed its idle connection. The browser now reaches the PIR service
under the app's origin and the connection stays open (see
[Where the browser finds the PIR service](#where-the-browser-finds-the-pir-service)), and the two
paths agree: 9.22 s direct against 9.27 s through the relay at 2^20 on the constrained link
(2.19 against 2.26 s unshaped), the relay adding 0.05 s and 2.0 KB.

### The proofs alone

`/bench/proofs` times the Vega proofs on the device without the rest of the system: per tree
height it loads the widget's prover, derives its keys, makes one untimed proof pair and then
times `iterations` pairs (the signature proof and the accumulator proof). A software key signs
the assertion and the Merkle path is synthetic, so nothing needs to be registered. The runner:

```bash
node scripts/proofs.js                       # headless Chrome, 2^20 to 2^28, 10 proofs, 8 threads
node scripts/proofs.js --external --device iphone17pro-safari --public-host 203-0-113-7.sslip.io
```

writes `../results/<device>_vega_prove_results.json`, which `scripts/plots/gen_plot_data.py` reads
as the device `<device>-vega`. `--heights 20,24`, `--iterations N` and `--threads N` change the
defaults (with `--external` 4 threads, as on the phone). The phone suite runs it as its first
series (`--no-proofs` leaves it out).

### The Noir proofs in the browser

The appendix's Noir circuits (UltraHonk, bb.js) have a page of their own, [noir](./noir/), built
separately because of its size:

```bash
npm run build:noir             # once; fetches the proving keys' reference string
```

The running system then serves it at `/bench/noir/` (the benchmark page links to it). It proves
the signature circuit and the accumulator circuit on a synthetic credential and shows the times;
`?height=20&iterations=5` choose the tree height (20 to 28) and the number of proofs.
`node scripts/proofs.js --prover noir` runs it at every height in headless Chrome (`make laptop`)
or, with `--external`, on another device (the phone suite), and writes
`../results/<device>_noir_prove_results.json` for the Noir table of the appendix.

## Tests

```bash
npm run test:ohttp && npm run test:bhttp && npm run test:pir-sync && npm run test:vega
(cd .. && cargo test --release)          # the protocol crate
(cd pir && cargo test --release --workspace)
PIR_E2E=1 npm run test:pir      # both PIR rounds and a proof against the real service
```

## The PIR service

The retrieval protocol has one implementation, the crate in the repository root (`../src`): the
client, the database with insertion, removal and rescaling, and the query answering. The paper's
PIR and database numbers come from its in-process benchmarks (`../benches`). `pir/` holds what a
browser needs to talk to it: the same two rounds over HTTP, and the client compiled to
WebAssembly.

```
../src       pirsona   the protocol: client and, with the `server` feature (default), the database
pir/server/  pir-server    HTTP service: the public PIR rounds and an internal sync API for the app server
pir/wasm/    pop-pir-wasm  wasm-pack build of the client for the widget
```

Keyword PIR (a cuckoo table of credential id → leaf index and compressed key, 11 Spiral
sub-databases) is followed by TreePIR (one Spiral sub-database per tree level, ancestral
colouring), on crates.io `spiral-rs 0.2.0`. The Merkle hash is Vega's Poseidon over the P-256
base field, so the path the client retrieves is the one the proof uses; the cuckoo hash is
SipHash-1-3 over SHA-256 of the credential id. Every height has one Spiral parameter set for both
rounds, so a client's public parameters serve both, and a cuckoo shape of 11 tables, 100 eviction
attempts and no stash (`../src/config.rs`):

| height | n | nu_1 | nu_2 | item bytes | hashes / item | cuckoo table × bucket | fingerprint bits | entry bits |
|---|---|---|---|---|---|---|---|---|
| 20 | 1 | 7 | 4 | 2048 | 64 | 2^11 × 55 | 20 | 297 |
| 22 | 1 | 8 | 5 | 2048 | 64 | 2^13 × 54 | 20 | 299 |
| 24 | 1 | 9 | 6 | 2048 | 64 | 2^15 × 54 | 20 | 301 |
| 26 | 2 | 9 | 6 | 8192 | 256 | 2^15 × 213 | 24 | 307 |
| 28 | 2 | 10 | 7 | 8192 | 256 | 2^17 × 212 | 24 | 309 |

Heights 19, 21, 23, 25 and 27 have parameters too (a database is rescaled one level at a time);
10, 11 and 12 are small sets for the tests.

The service runs at one height (`PIR_HEIGHT`), which is also the depth of the tree in the proof
circuit, so it inserts and removes credentials but does not rescale; rescaling
(`PirDatabase::grow`) is measured by the `database` benchmark in the repository root.

### Protocol

Two rounds with binary bodies (`../src/wire.rs`), and one fresh client per presence check,
so that checks cannot be linked:

0. `POST /v1/pir/params` (204): a client id (32 random bytes) and the Spiral public parameters
   (6.75 MB at height 20). The widget sends them on the visitor's first touch of the checkbox, so
   the upload overlaps the passkey prompt.
1. `POST /v1/pir/lookup`: the client id and 11 keyword queries (and the parameters, if they did
   not go ahead; HTTP 410 if the service no longer has them) → 11 responses. The client keeps the
   entries whose fingerprint matches and picks the one whose key verifies the assertion signature.
2. `POST /v1/pir/path`: one TreePIR query per tree level → as many responses and the current
   root. The service keeps the parameters between the rounds and drops them after round 2.

`GET /v1/pir/info` returns `{ height, ready, root, leafCount, epoch, shape }`;
`shape` lists the parameters and the size of every message.

Message sizes in bytes:

| height | query | public params | response | round 1 up (params inline) / down | round 2 up (no params) / down |
|---|---|---|---|---|---|
| 20 | 16,416 | 6,750,240 | 7,680 | 6,930,913 / 84,575 | 328,449 / 153,761 |
| 22 | 16,416 | 7,798,816 | 7,680 | 7,979,489 / 84,575 | 361,289 / 169,129 |
| 24 | 16,416 | 7,929,888 | 7,680 | 8,110,561 / 84,575 | 394,129 / 184,497 |
| 26 | 16,416 | 8,126,496 | 20,480 | 8,307,169 / 225,375 | 426,969 / 532,665 |
| 28 | 16,416 | 8,257,568 | 20,480 | 8,438,241 / 225,375 | 459,809 / 573,633 |

The app server stays the source of truth for the credential set and pushes changes through the
service's internal API (`pir-sync.js`, bearer `PIR_ADMIN_TOKEN`): `PUT /internal/snapshot`,
`POST /internal/credentials`, `DELETE /internal/credentials/{leafIndex}`, `GET /internal/status`.
A snapshot is refused if the root the service rebuilds differs from the app server's.

### Memory

| height | Spiral (11 + h sub-databases) | tree nodes | colouring | keyword plaintext | cuckoo handles | total |
|---|---|---|---|---|---|---|
| 20 | 31 × 32 MiB = 0.97 GiB | 64 MiB | 8 MiB | 44 MiB | 5 MiB | ~1.1 GiB |
| 22 | 33 × 128 MiB = 4.1 GiB | 256 MiB | 32 MiB | 176 MiB | 19 MiB | ~4.6 GiB |
| 24 | 35 × 512 MiB = 17.5 GiB | 1 GiB | 128 MiB | 704 MiB | 74 MiB | ~19.4 GiB |
| 26 | 37 × 2 GiB = 74 GiB | 4 GiB | 512 MiB | 2.75 GiB | 293 MiB | ~82 GiB |
| 28 | 39 × 8 GiB = 312 GiB | 16 GiB | 2 GiB | 11 GiB | 1.14 GiB | ~342 GiB |

Building the database and answering queries add to this for a short time; the public parameters
are cached per client (6.75 to 8.3 MB each).

### Credential population

On its own the PIR service holds only the entries of the application's credential store and
reports one `root`, which must agree with the application's accumulator: tree height is
capacity, not the number of credentials.

`run-local.js` and `bench.js` run it with a full credential set, for the measurements, unless
`--no-fill` is given. They set `PIR_FILL=full` (or a leaf count) for the PIR service, which then
adds a generated P-256 credential on every leaf the application's credentials leave free, through
the ordinary database path (`pir/server/src/fill.rs`), and builds that database at start.
Registered credentials keep their leaves and replace the generated ones there. The service then
reports two roots: `credentialRoot`, over the application's credentials alone, which the
application compares with its accumulator, and `root`, of the served tree, which paths verify
against and proofs carry; the application accepts that one while the fill is on. `fill` in
`/v1/pir/info` is the number of leaves filled to, and a results file records it as `filledLeaves`
(0 with `--no-fill`).

### Where the browser finds the PIR service

The widget gets the PIR service's address from the app server (`PIR_URL`, in `/widget/:id/config`).
The local deployment (`scripts/run-local.js`, so `bench.js` and `suite.js` too) sets it to the
app's own address and `PIR_PROXY=1`: the app server then forwards `GET /v1/pir/info` and
`POST /v1/pir/params|lookup|path` to the service (`PIR_INTERNAL_URL`), streaming the bodies, as a
deployment's reverse proxy would route that path. A browser that calls the service on an origin
of its own instead (`PIR_URL=https://pir.example.org`, no `PIR_PROXY`; the service answers with
CORS headers) sends a CORS preflight before each of the three requests, because binary uploads
are not "simple" requests, and opens a second connection: a round trip each, about 0.4 s on the
100 ms link of the figures. The app server also keeps idle connections for 65 s (Node's default
is 5 s, shorter than the PIR rounds), so the proof is submitted on the connection that is open.
Requests through the Oblivious HTTP relay never used the service's own origin: the gateway calls
it at `PIR_INTERNAL_URL`.

### Running it alone

```bash
(cd pir && cargo build --release -p pir-server)
PIR_ADMIN_TOKEN=<16+ chars> PIR_HEIGHT=20 pir/target/release/pir-server
```

Environment: `PIR_HEIGHT` (20), `PIR_BIND` (`0.0.0.0:8080`), `PIR_ADMIN_TOKEN` (required),
`PIR_THREADS` and `PIR_MAX_CONCURRENT_QUERIES` (cores), `PIR_QUEUE_TIMEOUT_MS` (10000),
`PIR_PUBPARAMS_CACHE_MAX` (32), `PIR_PUBPARAMS_TTL_SECS` (600), `PIR_FILL` (unset), `RUST_LOG`. `pir/.cargo/config.toml` turns on AVX2 and FMA for x86-64
builds, which spiral-rs needs for its fast NTT. `../tests/heights.rs` (ignored by default)
times a build, an insertion, a removal and both rounds in process at one height, from the
repository root:
`PIR_BENCH_HEIGHT=20 PIR_BENCH_FILL=full cargo test --release --test heights -- --ignored --nocapture`.
