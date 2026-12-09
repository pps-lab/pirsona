#!/usr/bin/env python3
"""Turn the end-to-end results into the CSV files the paper's plots read.

Inputs:
  e2e/results/<profile>-<transport>.json     written by e2e/scripts/bench.js

Outputs (in scripts/plots/data/):
  e2e-latency.csv    one row per link profile and transport: the median of every stage (ms),
                     the bytes a presence check sends and receives, and the time left after
                     the user's interaction with the authenticator (see below)
  e2e-constrained.csv  the rows of the constrained link the paper's figure shows, in seconds
  e2e-numbers.tex    one LaTeX macro per reported number, for the text
  e2e-requests.csv   one row per profile, transport and request: median time and bytes

Interaction. The benchmark's software passkey answers at once, so the measured runs do the
whole check after the tap: generate the Spiral parameters, upload them, two PIR rounds, the
proof, verification. The parameters do not depend on the query, so a deployment prepares and
uploads them while the user is busy with the authenticator. That overlap is added here, not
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
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Mean time to complete a WebAuthn ceremony with an external authenticator in Whalen et al.
# (SOUPS 2022), the paper's \interactiontime.
INTERACTION_MS = 10600.0

# bench.js stage keys, in the order of a presence check.
STAGES = ["total", "tapToVerified", "passkey", "upload", "uploadWait", "round1", "round2", "pir", "proverWait", "prove", "submit"]


def write(path: Path, header: list[str], rows: list[list]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(header)
        w.writerows(rows)
    print(f"wrote {path.relative_to(ROOT)} ({len(rows)} rows)")


def median(xs: list[float]) -> float:
    xs = sorted(xs)
    n = len(xs)
    return xs[n // 2] if n % 2 else (xs[n // 2 - 1] + xs[n // 2]) / 2


def interaction_model(runs: list[dict], interaction_ms: float) -> dict[str, float]:
    """Medians over the verified runs of: the preparation that can overlap the interaction
    (tap to end of parameter upload), its two parts, and the time left after the interaction."""
    prepare, setup, after = [], [], []
    for r in runs:
        if not r.get("ok"):
            continue
        upload = next((s for s in r["spans"] if s["name"] == "upload"), None)
        if upload is None:
            continue
        p = upload["end"] - r["tapAt"]
        prepare.append(p)
        setup.append(upload["start"] - r["tapAt"])
        after.append(r["tapToVerifiedMs"] - min(interaction_ms, p))
    if not prepare:
        return {}
    return {"prepare": median(prepare), "setup": median(setup), "after": median(after)}


def transfers(summary: dict, link: dict) -> dict[str, float]:
    """Time on the link of each direction of the PIR requests and of the proof, in ms: its bytes
    over the link plus half a round trip (the model of the latency figure on the link, which
    matches the relay's measured transfers within a few percent). Direct runs record no server
    compute time per request, so the figure splits every round with this model."""
    requests = summary.get("requests", {})
    up, down, rtt = link.get("up"), link.get("down"), link.get("rtt")
    if not (up and down and rtt is not None):
        return {}

    def ms(nbytes: float, mbit: float) -> float:
        return nbytes * 8 / (mbit * 1e6) * 1000 + rtt / 2

    out = {}
    for name, route in (("round1", "/v1/pir/lookup"), ("round2", "/v1/pir/path")):
        r = requests.get(route)
        if r:
            out[f"{name}_query"] = ms(r["bytesUp"], up)
            out[f"{name}_response"] = ms(r["bytesDown"], down)
    r = requests.get("/widget/:id/verify/proof")
    if r:
        out["submit_transfer"] = ms(r["bytesUp"], up) + ms(r["bytesDown"], down)
    return out


def camel(*words: str) -> str:
    return "".join(w[:1].upper() + w[1:] for w in words)


def e2e(results: Path, out: Path, interaction_ms: float, figure_profile: str) -> None:
    latency, requests, figure, macros = [], [], [], []
    for file in sorted(results.glob("*.json")):
        d = json.loads(file.read_text())
        s, link = d["summary"], d.get("link") or {}
        m = interaction_model(d["runs"], interaction_ms)
        ms = s["medianMs"]
        latency.append(
            [d["profile"], d["transport"], link.get("up", ""), link.get("down", ""), link.get("rtt", ""), s["runs"], s["verified"]]
            + [ms.get(k, "") for k in STAGES]
            + [s["medianBytes"]["requestsUp"], s["medianBytes"]["requestsDown"], s["medianBytes"]["pageDownloads"]]
            + [round(m.get("setup", 0), 1), round(m.get("prepare", 0), 1), interaction_ms, round(m.get("after", 0), 1)]
        )
        # What is left of tap-to-verified once the named stages are taken out: session and
        # challenge requests, witness assembly, scheduling.
        named = m.get("prepare", 0) + ms["round1"] + ms["round2"] + ms["prove"] + ms["submit"]
        other = max(0.0, ms["tapToVerified"] - named)
        if d["profile"] == figure_profile:
            # Each round and the submission split into the time on the link and the rest
            # (computation on the client and the server, verification).
            x = transfers(s, link)
            split = [
                x.get("round1_query", 0), ms["round1"] - x.get("round1_query", 0) - x.get("round1_response", 0), x.get("round1_response", 0),
                x.get("round2_query", 0), ms["round2"] - x.get("round2_query", 0) - x.get("round2_response", 0), x.get("round2_response", 0),
                x.get("submit_transfer", 0), ms["submit"] - x.get("submit_transfer", 0),
            ]
            figure.append(
                [d["transport"], "Direct" if d["transport"] == "direct" else "Oblivious HTTP"]
                + [round(v / 1000, 3) for v in (m.get("setup", 0), ms["upload"], ms["round1"], ms["round2"], ms["prove"], ms["submit"], other,
                                                ms["tapToVerified"], m.get("after", 0))]
                + [round(v / 1000, 3) for v in split]
                # The whole check split into time on the link (parameter upload included) and the rest.
                + [round(v / 1000, 3) for v in (ms["upload"] + split[0] + split[2] + split[3] + split[5] + split[6],
                                                ms["tapToVerified"] - (ms["upload"] + split[0] + split[2] + split[3] + split[5] + split[6]))]
            )
        # TeX macro names hold letters only.
        name = "ee" + camel(*("".join(c for c in w if c.isalpha()) for w in (d["profile"], d["transport"])))
        for key, value in (
            ("Total", ms["tapToVerified"]), ("AfterInteraction", m.get("after", 0)), ("Setup", m.get("setup", 0)), ("Upload", ms["upload"]),
            ("RoundOne", ms["round1"]), ("RoundTwo", ms["round2"]), ("Prove", ms["prove"]), ("Submit", ms["submit"]),
        ):
            macros.append(f"\\newcommand{{\\{name}{key}}}{{{value / 1000:.2f}}}  % s")
        for key, value in (("MBUp", s["medianBytes"]["requestsUp"]), ("MBDown", s["medianBytes"]["requestsDown"])):
            macros.append(f"\\newcommand{{\\{name}{key}}}{{{value / 1e6:.2f}}}  % MB")
        for path, r in s["requests"].items():
            requests.append([d["profile"], d["transport"], path, r["perRun"], r["ms"], r["bytesUp"], r["bytesDown"]])
    if not latency:
        print(f"no results in {results.relative_to(ROOT)}: run e2e/scripts/bench.js first; skipping the end-to-end tables")
        return
    write(
        out / "e2e-latency.csv",
        ["profile", "transport", "up_mbit", "down_mbit", "rtt_ms", "runs", "verified"] + [f"{k}_ms" for k in STAGES] + ["bytes_up", "bytes_down", "bytes_page"]
        + ["setup_ms", "prepare_ms", "interaction_ms", "after_interaction_ms"],
        latency,
    )
    if figure:
        write(
            out / "e2e-constrained.csv",
            ["transport", "label", "setup", "upload", "round1", "round2", "prove", "submit", "other", "total", "after_interaction",
             "round1_query", "round1_compute", "round1_response", "round2_query", "round2_compute", "round2_response",
             "submit_transfer", "submit_verify", "transfer", "compute"],
            figure,
        )
    numbers = out / "e2e-numbers.tex"
    numbers.write_text(
        "% GENERATED by scripts/e2e_to_csv.py from e2e/results/*.json -- do not edit.\n"
        "% \\ee<Profile><Transport><Quantity>: medians over the verified runs, tree height 20.\n"
        "% Total is tap to verified with no interaction delay; AfterInteraction is what remains\n"
        f"% once the preparation overlaps an interaction of {interaction_ms / 1000:g} s.\n"
        f"\\newcommand{{\\eeInteraction}}{{{interaction_ms / 1000:g}}}  % s\n" + "\n".join(macros) + "\n"
    )
    print(f"wrote {numbers.relative_to(ROOT)} ({len(macros) + 1} macros)")
    write(out / "e2e-requests.csv", ["profile", "transport", "request", "per_run", "ms", "bytes_up", "bytes_down"], requests)


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--e2e-results", type=Path, default=ROOT / "e2e" / "results")
    p.add_argument("--out", type=Path, default=ROOT / "scripts" / "plots" / "data")
    p.add_argument("--interaction-ms", type=float, default=INTERACTION_MS,
                   help="authenticator interaction the preparation overlaps (default: %(default)s, Whalen et al.'s mean)")
    p.add_argument("--figure-profile", default="rebuttal", help="link profile of e2e-constrained.csv (default: %(default)s, 10 Mbit/s and 100 ms)")
    a = p.parse_args()
    e2e(a.e2e_results, a.out, a.interaction_ms, a.figure_profile)


if __name__ == "__main__":
    main()
