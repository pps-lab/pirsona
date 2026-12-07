#!/usr/bin/env python3
"""Turn the end-to-end results into the CSV files the paper's plots read.

Inputs:
  e2e/results/<profile>-<transport>.json     written by e2e/scripts/bench.js
  results/user-study/app-clip-runs.json      the user-study runs and their constrained-link model

Outputs (in scripts/plots/data/):
  e2e-latency.csv    one row per link profile and transport: the median of every stage (ms),
                     and the bytes a presence check sends and receives
  e2e-requests.csv   one row per profile, transport and request: median time and bytes
  user-study.csv     one row per user-study run: interaction, measured and constrained-link times (ms)

Usage (from the repository root):

    python3 scripts/e2e_to_csv.py
"""

from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# bench.js stage keys, in the order of a presence check.
STAGES = ["total", "tapToVerified", "passkey", "upload", "uploadWait", "round1", "round2", "pir", "proverWait", "prove", "submit"]


def write(path: Path, header: list[str], rows: list[list]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(header)
        w.writerows(rows)
    print(f"wrote {path.relative_to(ROOT)} ({len(rows)} rows)")


def e2e(results: Path, out: Path) -> None:
    latency, requests = [], []
    for file in sorted(results.glob("*.json")):
        d = json.loads(file.read_text())
        s, link = d["summary"], d.get("link") or {}
        latency.append(
            [d["profile"], d["transport"], link.get("up", ""), link.get("down", ""), link.get("rtt", ""), s["runs"], s["verified"]]
            + [s["medianMs"].get(k, "") for k in STAGES]
            + [s["medianBytes"]["requestsUp"], s["medianBytes"]["requestsDown"], s["medianBytes"]["pageDownloads"]]
        )
        for path, r in s["requests"].items():
            requests.append([d["profile"], d["transport"], path, r["perRun"], r["ms"], r["bytesUp"], r["bytesDown"]])
    if not latency:
        print(f"no results in {results.relative_to(ROOT)}: run e2e/scripts/bench.js first; skipping the end-to-end tables")
        return
    write(
        out / "e2e-latency.csv",
        ["profile", "transport", "up_mbit", "down_mbit", "rtt_ms", "runs", "verified"] + [f"{k}_ms" for k in STAGES] + ["bytes_up", "bytes_down", "bytes_page"],
        latency,
    )
    write(out / "e2e-requests.csv", ["profile", "transport", "request", "per_run", "ms", "bytes_up", "bytes_down"], requests)


def user_study(file: Path, out: Path) -> None:
    d = json.loads(file.read_text())
    model = {r["sessionId"]: r for r in d["perRun"]}
    rows = []
    for n, r in enumerate(sorted(d["runs"], key=lambda r: r["at"]), 1):
        m = model[r["sessionId"]]
        rows.append(
            [n, r["device"], r["os"], int(r["outlier"]), r["uOpenMs"], r["uTapMs"], r["uFaceIdMs"], m["userMs"], r["keygenMs"], r["proveMs"],
             r["serverVerifyMs"], r["demoMs"], m["slowNetworkMs"], m["overUserMs"], m["sequentialMs"]]
        )
    write(
        out / "user-study.csv",
        ["run", "device", "os", "outlier", "open_ms", "tap_ms", "faceid_ms", "interaction_ms", "keygen_ms", "prove_ms", "server_verify_ms",
         "measured_ms", "constrained_ms", "constrained_over_interaction_ms", "constrained_sequential_ms"],
        rows,
    )


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--e2e-results", type=Path, default=ROOT / "e2e" / "results")
    p.add_argument("--user-study", type=Path, default=ROOT / "results" / "user-study" / "app-clip-runs.json")
    p.add_argument("--out", type=Path, default=ROOT / "scripts" / "plots" / "data")
    a = p.parse_args()
    e2e(a.e2e_results, a.out)
    user_study(a.user_study, a.out)


if __name__ == "__main__":
    main()
