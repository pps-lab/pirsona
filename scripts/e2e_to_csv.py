#!/usr/bin/env python3
"""Turn the end-to-end results into the CSV files the paper's plots read.

Inputs, written by e2e/scripts/bench.js:
  e2e/results/<device>/h<height>-<profile>-<transport>.json
      one series of presence checks on one device (e.g. laptop-chrome, iphone17pro-safari), at
      one tree height (20 ... 28), over one link profile (unshaped, constrained = 10 Mbit/s and
      100 ms), sent directly or through the Oblivious HTTP relay

Outputs (in scripts/plots/data/):
  e2e-latency.csv    one row per device, height, profile and transport: the median of every
                     stage (ms), the server's share of each request, bytes per request, and
                     the time left after the user's interaction with the authenticator
  e2e-segments.csv   the same rows split into the segments the latency figures stack, in
                     seconds: parameter generation and upload, each PIR round as query
                     transfer / server / response transfer, the two proof halves, the proof
                     transfer and verification; net_pir_client is the part of parameter
                     generation spent downloading the PIR client (see below)
  e2e-constrained.csv  the constrained-link rows of one device and height (the largest
                     measured, --figure-height to pick), direct and relayed, as computation
                     and data transfer: the data of figure-e2e-constrained.tex
  e2e-requests.csv   one row per series and request: median time, server time and bytes
  e2e-numbers.tex    one LaTeX macro per reported number, for the text

Time on the link. A request's time on the link is its round trip minus the server's own time
(Server-Timing): that is the query going out, the answer coming back, and the client's small
share (building the query, decoding). It is divided between the two directions in proportion
to their modelled transfer times (bytes over the link plus half a round trip each), so the
figure can draw the query before the server's work and the answer after it. Series without
the server's time (the earlier direct runs) take both directions from that model instead.

Loading the PIR client. Parameter generation runs from the tap to the start of the upload. On a
first visit it begins by downloading the PIR client (code chunk, worker, glue and wasm, alongside
the prover's wasm), which on a slow link takes longer than the key generation itself. That part,
from the tap until the PIR wasm has arrived (the worker's pir_wasm_load and the wasm's resource
timing), is net_pir_client and setup_load_ms, and e2e-constrained.csv counts it as data transfer.

A slower link than the shaped one. The shaper runs on the server, after the device's own
connection; a series whose requests take clearly longer on the link than the shaped link predicts
gets a warning (link_check): the device's network added to it.

Interaction. The benchmark's software passkey answers at once, so the measured runs do the
whole check after the tap. The parameters do not depend on the query, so a deployment prepares
and uploads them while the user is busy with the authenticator. That overlap is added here, not
measured: with an interaction of INTERACTION_MS, the time that remains after the user confirms
is  tapToVerified - min(INTERACTION_MS, time from the tap to the end of the upload),  taken per
run before the median. --interaction-ms changes the interaction time.

Usage (from the repository root):

    python3 scripts/e2e_to_csv.py
"""

from __future__ import annotations

import argparse
import csv
import json
import re
import statistics
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Mean time to complete a WebAuthn ceremony with an external authenticator in Whalen et al.
# (SOUPS 2022), the paper's \interactiontime.
INTERACTION_MS = 10600.0

# bench.js stage keys, in the order of a presence check ("prove" is the accumulator half of a
# split proof, or the whole proof in the earlier combined series).
STAGES = ["total", "tapToVerified", "passkey", "upload", "uploadWait", "round1", "round2", "pir",
          "proverWait", "proveSignature", "prove", "submit"]

ROUTES = {"params": "/v1/pir/params", "lookup": "/v1/pir/lookup", "path": "/v1/pir/path", "proof": "/widget/:id/verify/proof"}

NEW_LAYOUT = re.compile(r"h(\d+)-(.+)-(direct|relay)\.json$")
SEG_COLS = ["pubparams", "upload", "net_kpir_query", "kpir", "net_kpir_response", "net_treepir_query", "treepir",
            "net_treepir_response", "sig_proof", "acc_proof", "net_proof", "verify", "net_pir_client"]


def shown(path: Path) -> str:
    return str(path.relative_to(ROOT)) if path.is_relative_to(ROOT) else str(path)


def write(path: Path, header: list[str], rows: list[list]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(header)
        w.writerows(rows)
    print(f"wrote {shown(path)} ({len(rows)} rows)")


def median(xs: list[float]) -> float:
    xs = sorted(xs)
    n = len(xs)
    return xs[n // 2] if n % 2 else (xs[n // 2 - 1] + xs[n // 2]) / 2


def pir_client_arrived(run: dict) -> float | None:
    """When the PIR client's wasm had downloaded (ms on the run's clock), from the worker's
    pir_wasm_load (bench-e2e.ts lists it under resources: its start and the download's duration)."""
    wasm = next((d for d in run.get("resources", []) if d.get("type") == "worker" and d["path"].endswith("/pop_pir_bg.wasm")), None)
    return wasm["start"] + wasm["duration"] if wasm else None


def interaction_model(runs: list[dict], interaction_ms: float) -> dict[str, float]:
    """Medians over the verified runs of: the preparation that can overlap the interaction
    (tap to end of parameter upload), its first part (tap to upload start: parameter generation),
    the part of that which loads the PIR client (tap until its wasm has downloaded: the code
    chunk, the worker, its glue and the wasm, all over the link on a first visit), and the time
    left after the interaction."""
    prepare, setup, load, after = [], [], [], []
    for r in runs:
        if not r.get("ok"):
            continue
        upload = next((s for s in r["spans"] if s["name"] == "upload"), None)
        if upload is None:
            continue
        p = upload["end"] - r["tapAt"]
        prepare.append(p)
        s = upload["start"] - r["tapAt"]
        setup.append(s)
        arrived = pir_client_arrived(r)
        load.append(min(s, max(0.0, arrived - r["tapAt"])) if arrived is not None else 0.0)
        after.append(r["tapToVerifiedMs"] - min(interaction_ms, p))
    if not prepare:
        return {}
    return {"prepare": median(prepare), "setup": median(setup), "load": median(load), "after": median(after)}


def load(results: Path) -> list[dict]:
    """Every series, as {device, height, profile, transport, form, data}."""
    series = []
    for file in sorted(results.glob("*/h*-*.json")):
        m = NEW_LAYOUT.search(file.name)
        if not m:
            continue
        d = json.loads(file.read_text())
        series.append({"device": d.get("device") or file.parent.name, "height": int(d.get("height") or m.group(1)),
                       "profile": d.get("profile") or m.group(2), "transport": d.get("transport") or m.group(3),
                       "form": "split" if "proveSignature" in d["summary"]["medianMs"] else "combined", "data": d})
    return series


def total_sd(runs: list[dict]) -> float:
    """Sample standard deviation (ms) of tap to verified over the verified runs; 0 for fewer than two."""
    totals = [r["tapToVerifiedMs"] for r in runs if r.get("ok") and isinstance(r.get("tapToVerifiedMs"), (int, float))]
    return statistics.stdev(totals) if len(totals) > 1 else 0.0


def segments(s: dict, m: dict) -> dict[str, float] | None:
    """The stacked segments of one series, in ms (see the module docstring)."""
    d = s["data"]
    ms, req, link = d["summary"]["medianMs"], d["summary"].get("requests", {}), d.get("link") or {}
    up, down, rtt = link.get("up"), link.get("down"), link.get("rtt")

    def model(nbytes: float, mbit: float | None) -> float:
        if not mbit or rtt is None:
            return 0.0
        return nbytes * 8 / (mbit * 1e6) * 1000 + rtt / 2

    def split(route: str, total: float) -> tuple[float, float, float]:
        """(query transfer, server, response transfer) of a request taking `total` ms."""
        r = req.get(route) or {}
        q, a = model(r.get("bytesUp", 0), up), model(r.get("bytesDown", 0), down)
        server = r.get("serverMs")
        if server is None:
            if not (q + a):
                return 0.0, total, 0.0
            return q, max(0.0, total - q - a), a
        wire = max(0.0, total - server)
        share = q / (q + a) if q + a else 0.5
        return wire * share, server, wire * (1 - share)

    if "round1" not in ms or "round2" not in ms:
        return None
    kq, k, kr = split(ROUTES["lookup"], ms["round1"])
    tq, t, tr = split(ROUTES["path"], ms["round2"])
    pq, verify, pr = split(ROUTES["proof"], ms.get("submit", 0))
    return {
        # Tap to the start of the upload: loading the PIR client, then generating the parameters.
        # The latency figures draw it as one segment; net_pir_client is its loading part.
        "pubparams": m.get("setup", 0), "upload": ms.get("upload", 0),
        "net_kpir_query": kq, "kpir": k, "net_kpir_response": kr,
        "net_treepir_query": tq, "treepir": t, "net_treepir_response": tr,
        # Split series: the signature half runs alongside round 2, the accumulator half after it.
        # Combined series: one proof after round 2, drawn as the accumulator part.
        "sig_proof": ms.get("proveSignature", 0), "acc_proof": ms.get("prove", 0),
        "net_proof": pq + pr, "verify": verify,
        "net_pir_client": m.get("load", 0),
    }


# A series' requests may take this much longer on the link than the shaped link predicts before
# the plot data warns that the device's own connection added to it.
SLOW_LINK_TOLERANCE = 0.20


def link_check(s: dict) -> str | None:
    """A warning if the requests of a shaped series took clearly longer on the link than the
    shaped link alone explains, else None.

    The shaper runs on the server, in series with the device's own connection: the link a series
    measures has the shaper's round trip plus the device's own, and the lower of the two
    throughputs. Per request with the server's time (the two PIR rounds and the proof), the time
    on the link (round trip minus the server's time) is compared with the shaped link's (bytes
    each way at its throughput, plus one round trip). On the same machine as the server the two
    agree within a few percent; a device behind a slow or distant connection exceeds it. A relayed
    series also crosses the hop between the relay and the gateway (relayHop, a round trip per
    request), which the shaped link's prediction includes."""
    d = s["data"]
    link, req = d.get("link") or {}, d["summary"].get("requests", {})
    up, down, rtt = link.get("up"), link.get("down"), link.get("rtt")
    relay_rtt = (d.get("relayHop") or {}).get("rtt", 0) if s["transport"] == "relay" else 0
    if not (up and down and rtt is not None):
        return None
    measured = modelled = 0.0
    excess = []
    for route in ("lookup", "path", "proof"):
        r = req.get(ROUTES[route]) or {}
        if r.get("serverMs") is None or r.get("ms") is None:
            continue
        wire = r["ms"] - r["serverMs"]
        model = r.get("bytesUp", 0) * 8 / (up * 1e3) + r.get("bytesDown", 0) * 8 / (down * 1e3) + rtt + relay_rtt
        measured, modelled = measured + wire, modelled + model
        excess.append(wire - model)
    if not modelled or measured <= modelled * (1 + SLOW_LINK_TOLERANCE):
        return None
    return (f"warning: {s['device']} 2^{s['height']} {s['profile']} {s['transport']}: its requests took "
            f"{measured / modelled - 1:.0%} longer on the link than the shaped {up:g} Mbit/s, {rtt:g} ms link "
            f"predicts ({round(measured)} against {round(modelled)} ms; +{round(median(excess))} ms per request, median). "
            f"The device's own connection to the server added to the shaped link, so this series measures a "
            f"slower link than {up:g} Mbit/s and {rtt:g} ms (a slow or distant network, or a phone on mobile data).")


def camel(*words: str) -> str:
    return "".join(w[:1].upper() + w[1:] for w in words)


def tex_name(*words: str) -> str:
    """A macro name (letters only): digits are spelled out."""
    digits = dict(zip("0123456789", ["Zero", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"]))
    return "ee" + camel(*("".join(digits.get(c, c) for c in w if c.isalnum()) for w in words))


def e2e(results: Path, out: Path, interaction_ms: float, figure_profile: str, figure_device: str, figure_height: int | None) -> None:
    series = load(results)
    if not series:
        print(f"no results in {shown(results)}: run e2e/scripts/bench.js first; skipping the end-to-end tables")
        return
    if not any(s["device"] == figure_device for s in series):
        # Another phone's series, never the laptop's: without one, no e2e-constrained.csv.
        phones = sorted({s["device"] for s in series if s["device"] != "laptop-chrome"})
        figure_device = phones[0] if phones else figure_device
    latency, seg_rows, requests, macros, figure = [], [], [], [], []
    for s in sorted(series, key=lambda s: (s["device"], s["height"], s["profile"], s["transport"])):
        d = s["data"]
        summ, link = d["summary"], d.get("link") or {}
        ms, req = summ["medianMs"], summ.get("requests", {})
        m = interaction_model(d["runs"], interaction_ms)
        warning = link_check(s)
        if warning:
            print(warning)
        key = [s["device"], s["height"], s["profile"], s["transport"]]
        per_route = []
        for route in ROUTES.values():
            r = req.get(route) or {}
            per_route += [r.get("serverMs", ""), r.get("bytesUp", ""), r.get("bytesDown", "")]
        latency.append(
            key + [s["form"], link.get("up", ""), link.get("down", ""), link.get("rtt", ""), summ["runs"], summ["verified"]]
            + [ms.get(k, "") for k in STAGES]
            + [summ["medianBytes"]["requestsUp"], summ["medianBytes"]["requestsDown"], summ["medianBytes"]["pageDownloads"]]
            + per_route
            + [round(m.get("setup", 0), 1), round(m.get("load", 0), 1), round(m.get("prepare", 0), 1), interaction_ms, round(m.get("after", 0), 1)]
        )
        seg = segments(s, m)
        if seg:
            sd = total_sd(d["runs"])
            seg_rows.append(key + [s["form"]] + [round(seg[c] / 1000, 4) for c in SEG_COLS] + [round(ms["tapToVerified"] / 1000, 4), round(sd / 1000, 4)])
            if s["device"] == figure_device and s["profile"] == figure_profile:
                # The PIR client's download (inside parameter generation) is data transfer as well.
                transfer = sum(seg[c] for c in ("net_pir_client", "upload", "net_kpir_query", "net_kpir_response", "net_treepir_query", "net_treepir_response", "net_proof"))
                figure.append((s["height"], s["transport"], [round(ms["tapToVerified"] / 1000, 3), round(sd / 1000, 3), round(transfer / 1000, 3),
                                                            round((ms["tapToVerified"] - transfer) / 1000, 3), round(m.get("after", 0) / 1000, 3)]))
        for path, r in req.items():
            requests.append(key + [path, r["perRun"], r["ms"], r.get("serverMs", ""), r["bytesUp"], r["bytesDown"]])
        # The laptop at height 20 keeps the earlier names (no device or height).
        words = [s["profile"], s["transport"]] if (s["device"], s["height"]) == ("laptop-chrome", 20) \
            else [s["device"], f"h{s['height']}", s["profile"], s["transport"]]
        name = tex_name(*words)
        for k, value in (
            ("Total", ms["tapToVerified"]), ("AfterInteraction", m.get("after", 0)), ("Setup", m.get("setup", 0)), ("Upload", ms.get("upload", 0)),
            ("RoundOne", ms.get("round1", 0)), ("RoundTwo", ms.get("round2", 0)), ("Prove", ms.get("prove", 0)), ("Submit", ms.get("submit", 0)),
        ):
            macros.append(f"\\newcommand{{\\{name}{k}}}{{{value / 1000:.2f}}}  % s")
        for k, value in (("MBUp", summ["medianBytes"]["requestsUp"]), ("MBDown", summ["medianBytes"]["requestsDown"])):
            macros.append(f"\\newcommand{{\\{name}{k}}}{{{value / 1e6:.2f}}}  % MB")
    key_cols = ["device", "height", "profile", "transport"]
    write(
        out / "e2e-latency.csv",
        key_cols + ["form", "up_mbit", "down_mbit", "rtt_ms", "runs", "verified"] + [f"{k}_ms" for k in STAGES] + ["bytes_up", "bytes_down", "bytes_page"]
        + [f"{name}_{col}" for name in ROUTES for col in ("server_ms", "bytes_up", "bytes_down")]
        + ["setup_ms", "setup_load_ms", "prepare_ms", "interaction_ms", "after_interaction_ms"],
        latency,
    )
    write(out / "e2e-segments.csv", key_cols + ["form"] + SEG_COLS + ["total", "total_sd"], seg_rows)
    write(out / "e2e-requests.csv", key_cols + ["request", "per_run", "ms", "server_ms", "bytes_up", "bytes_down"], requests)
    both = sorted({h for h, _, _ in figure if sum(1 for g, _, _ in figure if g == h) == 2})
    height = figure_height if figure_height is not None else (both[-1] if both else None)
    if height not in both:
        # The figure compares the two transports at one height; the phone suite measures both at 2^28.
        print(f"no e2e-constrained.csv: {figure_device} has no direct and relayed series on the {figure_profile} link"
              + (f" at 2^{height}" if height is not None else " at a common height") + " (make phone runs both at 2^28)")
    else:
        rows = [[t, "Direct" if t == "direct" else "Oblivious HTTP", h] + v for h, t, v in figure if h == height]
        if rows:
            print(f"e2e-constrained.csv: {figure_device}, height {height}, {figure_profile}")
            write(out / "e2e-constrained.csv", ["transport", "label", "height", "total", "total_sd", "transfer", "compute", "after_interaction"],
                  sorted(rows, key=lambda r: r[0]))
    numbers = out / "e2e-numbers.tex"
    numbers.write_text(
        "% GENERATED by scripts/e2e_to_csv.py from e2e/results -- do not edit.\n"
        "% \\ee<Profile><Transport><Quantity>: the laptop at height 20; \\ee<Device><Height><Profile>\n"
        "% <Transport><Quantity> for the other series. Medians over the verified runs. Total is tap to\n"
        "% verified with no interaction delay; AfterInteraction is what remains once the preparation\n"
        f"% overlaps an interaction of {interaction_ms / 1000:g} s.\n"
        f"\\newcommand{{\\eeInteraction}}{{{interaction_ms / 1000:g}}}  % s\n" + "\n".join(macros) + "\n"
    )
    print(f"wrote {shown(numbers)} ({len(macros) + 1} macros)")


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--e2e-results", type=Path, default=ROOT / "e2e" / "results")
    p.add_argument("--out", type=Path, default=ROOT / "scripts" / "plots" / "data")
    p.add_argument("--interaction-ms", type=float, default=INTERACTION_MS,
                   help="authenticator interaction the preparation overlaps (default: %(default)s, Whalen et al.'s mean)")
    p.add_argument("--figure-profile", default="constrained", help="link profile of e2e-constrained.csv (default: %(default)s, 10 Mbit/s and 100 ms)")
    p.add_argument("--figure-device", default="iphone17pro-safari",
                   help="phone of e2e-constrained.csv (default: %(default)s; another phone if it has no series, never the laptop)")
    p.add_argument("--figure-height", type=int, default=None,
                   help="height of e2e-constrained.csv (default: the largest with both transports; the paper's is 28)")
    a = p.parse_args()
    e2e(a.e2e_results, a.out, a.interaction_ms, a.figure_profile, a.figure_device, a.figure_height)


if __name__ == "__main__":
    main()
