# User study: App Clip presence checks

`app-clip-runs.json` holds the end-to-end measurements of 23 presence checks that participants
completed on their own iPhones on 2026-11-11 (09:00 to 21:38 CET), through the App Clip client of
the deployed system. The credential tree had height 20. Each run starts at the participant's first
touch of the widget and ends when the server accepted the proof.

`slow-network-latency.mjs` computes, from those runs, what the same checks take on a constrained
link (10 Mbit/s up and down, 100 ms round trip), and writes the result back into the same file.

```bash
node results/user-study/slow-network-latency.mjs --check   # recompute and compare with the stored file
node results/user-study/slow-network-latency.mjs           # recompute and rewrite it
```

It needs Node 18 or later and no network access.

## What is in the file

| Field | Content |
|---|---|
| `runs` | The measured inputs, one entry per presence check (below). |
| `network` | The request times measured on the shaped link, with bytes each way and the server's own compute time where it was measured. |
| `formula`, `assumptions` | How a run's time on the shaped link is composed, and what was taken from elsewhere. |
| `perRun` | The modelled result for each run. |
| `summaryMs`, `transmissionMs`, `counts` | Mean, median, minimum and maximum over the runs, and the split of the request times into transmission and server compute. |
| `selection`, `window` | Which runs are included. The 5 first-use registrations in the window are excluded: they enroll a key and run no retrieval and no proof. Outliers (more than twice the median) are included and marked. |

All times are in milliseconds.

### `runs`

| Field | Meaning |
|---|---|
| `sessionId` | The check's session id: 16 random bytes, valid for five minutes at the time. It identifies no person or device. |
| `at` | Start of the run (UTC). |
| `device`, `os`, `build` | iPhone model identifier, iOS version and client build, as the client reported them. |
| `outlier` | Took more than twice the median of the runs. |
| `demoMs` | Measured: first touch of the widget to proof accepted, on the participant's own connection. |
| `uOpenMs` | First touch to the App Clip being open (includes iOS presenting and loading the App Clip). |
| `uTapMs` | App Clip open to the participant's tap on "verify". |
| `uFaceIdMs` | How long the Face ID prompt was open. |
| `keygenMs` | On-device generation of the PIR client keys and public parameters. |
| `proveMs` | On-device proof generation. |
| `serverVerifyMs` | The server's proof verification. |
| `demoParamsMs`, `demoParamsWaitMs` | Measured upload of the PIR public parameters on the participant's connection, and how long the first retrieval round still waited for it. |

### The model

The PIR public parameters are uploaded while the participant interacts; everything after Face ID
is sequential:

```
T = U_open + max(U_tap + start + U_faceid, info + K + params) + info + lookup + path + P + submit
```

`U_*` are a run's interaction times, `K` and `P` its key generation and proving times, and the
remaining terms are the request times in `network.requests`, measured in Chrome with DevTools
network throttling against the same deployment. `e2e/scripts/bench.js --profile rebuttal`
measures the same requests on the same link for the browser client (see
[e2e/README.md](../../e2e/README.md)).

The source of the iOS client is not part of this artifact.
